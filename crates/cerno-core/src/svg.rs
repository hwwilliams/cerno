//! Draws an SVG (D-180). A small file can take minutes to draw, and the library that draws it can't
//! be stopped partway. So Cerno starts itself again as a helper that draws one file, with limits on
//! its time and memory (D-182).

use std::ffi::{OsStr, OsString};
use std::fs::File;
use std::io::{self, Read, Write};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{RecvTimeoutError, channel};
use std::time::{Duration, Instant};

use resvg::tiny_skia::{Color, Pixmap, Transform};
use resvg::usvg::fontdb::{Database, Family, Query};
use resvg::usvg::{FontdbResolver, ImageHrefResolver, Options, Resolvers, Tree};

use crate::flat::without_alpha;
use crate::picture::{Size, invalid, pixel_count};
use crate::thumb::{Rgb, fit};
use crate::view_only::For;

type Error = Box<dyn std::error::Error + Send + Sync>;

/// The least and the most an SVG's long side has at 100%, in pixels. It's sharp at any size, so a small
/// one, such as an icon, counts as big enough to fill the view (user, 2026-12-25).
const LEAST_LONG: f32 = 4096.0;
const MOST_LONG: f32 = 8192.0;

/// The biggest file that's read.
const MOST_BYTES: u64 = 64 << 20;

/// The helper's first argument. The size to draw and the most memory it may take come after it. The
/// helper reads the SVG from its input and writes the picture to its output.
const HELPER: &str = "--draw-svg";

/// How long the helper may keep a core busy. The system ends it then.
const MOST_SECONDS: u64 = 5;

/// How long Cerno waits for the helper, which may have to wait for a core or a slow disk.
const MOST_WAIT: Duration = Duration::from_secs(20);

/// The most memory the helper may take, in bytes. Up to four pictures load at the same time, and each
/// core makes a thumbnail, so those get less. macOS doesn't hold a program to such a limit.
fn most_memory(whom: For) -> u64 {
    match whom {
        For::Picture => 1 << 30,
        For::Thumbnail(_) => 512 << 20,
    }
}

/// The program to start as the helper. Unset in tests and other programs, which draw the SVG
/// themselves.
static PROGRAM: OnceLock<OsString> = OnceLock::new();

/// Set once Cerno closes.
static CLOSING: AtomicBool = AtomicBool::new(false);

/// How often a wait for the helper looks at whether Cerno closes.
const LOOK: Duration = Duration::from_millis(50);

/// A drawn SVG, and its width and height at 100%.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Drawn {
    pub rgb: Rgb,
    pub full: (u32, u32),
}

/// Makes Cerno draw SVGs in a helper, which is `program` started again.
pub fn use_helper(program: impl Into<OsString>) {
    // Set already means that a helper is in use.
    let _ = PROGRAM.set(program.into());
}

/// Ends the helpers for good, as Cerno closes, so that a slow SVG doesn't keep it open.
pub fn stop_helpers() {
    CLOSING.store(true, Ordering::Relaxed);
}

/// Does the helper's work when `args`, without the program's name, ask for it. Gives the code to quit
/// with, or None when this start isn't a helper.
pub fn run_helper(args: impl IntoIterator<Item = OsString>) -> Option<i32> {
    let mut args = args.into_iter();
    if args.next()? != HELPER {
        return None;
    }
    let wanted = args.next().and_then(|wanted| from_text(&wanted));
    let memory = args.next().and_then(|memory| memory.to_str()?.parse().ok());
    let (Some(wanted), Some(memory)) = (wanted, memory) else {
        return Some(1);
    };
    limit(memory);
    let drawn = draw(io::stdin().lock(), wanted);
    match write_answer(io::stdout().lock(), drawn) {
        Ok(()) => Some(0),
        Err(_) => Some(1),
    }
}

/// Holds this process to the helper's time and to `memory` bytes, for good.
fn limit(memory: u64) {
    use rustix::process::{Resource, Rlimit, setrlimit};
    let most = |n| Rlimit {
        current: Some(n),
        maximum: Some(n),
    };
    // Cerno stops waiting for a helper that has no limits.
    let _ = setrlimit(Resource::Cpu, most(MOST_SECONDS));
    let _ = setrlimit(Resource::As, most(memory));
    // One that runs out of memory crashes. At 1 byte, Linux neither writes a core file nor starts the
    // system's crash reporter, which 0 would.
    let _ = setrlimit(Resource::Core, most(1));
}

/// The SVG at `path`, drawn at the `wanted` size on white. One that takes too long or too much memory is
/// an error.
pub(crate) fn picture(path: &Path, wanted: Size, whom: For) -> io::Result<Drawn> {
    let file = File::open(path)?;
    if file.metadata()?.len() > MOST_BYTES {
        return Err(invalid("the file is too big to show".into()));
    }
    match PROGRAM.get() {
        Some(program) => ask_helper(program, file, wanted, most_memory(whom)),
        None => draw(file, wanted).map_err(invalid),
    }
}

fn ask_helper(program: &OsStr, svg: File, wanted: Size, memory: u64) -> io::Result<Drawn> {
    let mut helper = Command::new(program)
        .arg(HELPER)
        .arg(size_to_text(wanted))
        .arg(memory.to_string())
        .stdin(svg)
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| io::Error::other(format!("can't start Cerno's helper to draw it: {e}")))?;
    let mut output = helper.stdout.take().expect("its output is a pipe");
    let (sender, receiver) = channel();
    // Ends when the helper does, which closes the pipe.
    std::thread::spawn(move || sender.send(read_answer(&mut output)));
    let start = Instant::now();
    let answer = loop {
        let answer = receiver.recv_timeout(LOOK);
        let waiting = matches!(answer, Err(RecvTimeoutError::Timeout));
        if !waiting || start.elapsed() > MOST_WAIT || CLOSING.load(Ordering::Relaxed) {
            break answer;
        }
    };
    if answer.is_err() {
        let _ = helper.kill();
    }
    let done = helper.wait()?;
    match answer {
        Ok(answer) if done.success() => answer.map_err(invalid),
        // It ended by itself, and not at a limit.
        Ok(_) if done.code().is_some() => Err(invalid("the SVG can't be drawn".into())),
        _ => Err(invalid(
            "the SVG takes too long or too much memory to draw".into(),
        )),
    }
}

/// Draws the SVG in this process, for as long as it takes.
fn draw(svg: impl Read, wanted: Size) -> Result<Drawn, Error> {
    let mut bytes = Vec::new();
    svg.take(MOST_BYTES).read_to_end(&mut bytes)?;
    let text = to_text(bytes);
    // Looks for the fonts once there's text to draw.
    let fonts = FontdbResolver::new(fonts);
    let resolvers = Resolvers {
        // A link to another file shows nothing. A picture inside the SVG itself shows.
        image_href: ImageHrefResolver {
            resolve_string: Box::new(|_, _, _| None),
            ..ImageHrefResolver::default()
        },
        font: &fonts,
    };
    let tree = Tree::from_str(&text, &Options::default(), &resolvers)?;
    let (width, height) = (tree.size().width(), tree.size().height());
    let own = width.max(height);
    // At least 1 px on the short side.
    let full = [width, height].map(|side| side / own * own.clamp(LEAST_LONG, MOST_LONG));
    let full = full.map(|side| (side.round() as u32).max(1));
    let full = (full[0], full[1]);
    let (w, h) = fit(full.0, full.1, wanted.long(full));
    pixel_count(w as usize, h as usize)?;
    let mut drawn = Pixmap::new(w, h).ok_or("the picture is too big to show")?;
    drawn.fill(Color::WHITE);
    let scale = Transform::from_scale(w as f32 / width, h as f32 / height);
    resvg::render(&tree, scale, &mut drawn.as_mut());
    let mut pixels = drawn.take();
    without_alpha(&mut pixels);
    let rgb = Rgb {
        width: w,
        height: h,
        pixels,
    };
    Ok(Drawn { rgb, full })
}

/// The text in an SVG's `bytes`. Older programs also wrote Latin-1, and UTF-16, which starts with a
/// mark.
fn to_text(bytes: Vec<u8>) -> String {
    let utf_16 = |from: fn([u8; 2]) -> u16| {
        let (units, _) = bytes[2..].as_chunks();
        String::from_utf16_lossy(&units.iter().map(|&unit| from(unit)).collect::<Vec<_>>())
    };
    match bytes[..] {
        [0xFF, 0xFE, ..] => utf_16(u16::from_le_bytes),
        [0xFE, 0xFF, ..] => utf_16(u16::from_be_bytes),
        // Each byte of Latin-1 is the character with that number.
        _ => String::from_utf8(bytes)
            .unwrap_or_else(|e| e.as_bytes().iter().map(|&byte| char::from(byte)).collect()),
    }
}

/// The computer's fonts. Text whose own font isn't here is drawn in one of the general families. Each
/// of those stands for one font by name, such as Times New Roman, which many computers don't have. The
/// text would then be missing, so such a family gets a font that is here.
fn fonts() -> Database {
    let mut fonts = Database::new();
    fonts.load_system_fonts();
    type Set = fn(&mut Database, String);
    let families: [(Family<'_>, Set, &[&str]); 5] = [
        (Family::Serif, Database::set_serif_family, &SERIF),
        (Family::SansSerif, Database::set_sans_serif_family, &SANS),
        (Family::Monospace, Database::set_monospace_family, &MONO),
        (Family::Cursive, Database::set_cursive_family, &SANS),
        (Family::Fantasy, Database::set_fantasy_family, &SANS),
    ];
    for (family, set, names) in families {
        if has(&fonts, family) {
            continue;
        }
        let known = (names.iter().copied()).find(|name| has(&fonts, Family::Name(name)));
        let any = || Some(&fonts.faces().next()?.families.first()?.0);
        if let Some(name) = known.map(String::from).or_else(|| any().cloned()) {
            set(&mut fonts, name);
        }
    }
    fonts
}

/// The fonts that Linux systems come with, for each kind of family.
const SERIF: [&str; 4] = [
    "Noto Serif",
    "Liberation Serif",
    "DejaVu Serif",
    "FreeSerif",
];
const SANS: [&str; 6] = [
    "Noto Sans",
    "Liberation Sans",
    "DejaVu Sans",
    "Adwaita Sans",
    "Ubuntu",
    "FreeSans",
];
const MONO: [&str; 5] = [
    "Noto Sans Mono",
    "Liberation Mono",
    "DejaVu Sans Mono",
    "Adwaita Mono",
    "FreeMono",
];

fn has(fonts: &Database, family: Family<'_>) -> bool {
    let query = Query {
        families: &[family],
        ..Query::default()
    };
    fonts.query(&query).is_some()
}

/// The `wanted` size as an argument for the helper.
fn size_to_text(wanted: Size) -> String {
    let [width, height] = wanted.within;
    format!("{width},{height},{}", wanted.scale)
}

fn from_text(text: &OsStr) -> Option<Size> {
    let mut parts = text.to_str()?.split(',');
    let within = [parts.next()?.parse().ok()?, parts.next()?.parse().ok()?];
    let scale = parts.next()?.parse().ok()?;
    Some(Size { within, scale })
}

/// Writes the helper's answer: a 1, four sizes and the pixels. Or a 0 and what went wrong.
fn write_answer(mut to: impl Write, drawn: Result<Drawn, Error>) -> io::Result<()> {
    match drawn {
        Ok(Drawn { rgb, full }) => {
            let sizes = [rgb.width, rgb.height, full.0, full.1].map(u32::to_le_bytes);
            to.write_all(&[1])?;
            to.write_all(sizes.as_flattened())?;
            to.write_all(&rgb.pixels)?;
        }
        Err(e) => {
            to.write_all(&[0])?;
            to.write_all(e.to_string().as_bytes())?;
        }
    }
    to.flush()
}

fn read_answer(mut from: impl Read) -> Result<Drawn, Error> {
    let mut drew = [0];
    from.read_exact(&mut drew)?;
    if drew == [0] {
        let mut why = String::new();
        from.read_to_string(&mut why)?;
        return Err(why.into());
    }
    let mut sizes = [[0; 4]; 4];
    from.read_exact(sizes.as_flattened_mut())?;
    let [width, height, full_width, full_height] = sizes.map(u32::from_le_bytes);
    let mut pixels = vec![0; pixel_count(width as usize, height as usize)? * 3];
    from.read_exact(&mut pixels)?;
    let rgb = Rgb {
        width,
        height,
        pixels,
    };
    Ok(Drawn {
        rgb,
        full: (full_width, full_height),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use cerno_test_files::svg;

    const RED: [u8; 3] = [255, 0, 0];
    const WHITE: [u8; 3] = [255; 3];

    fn drawn(text: &str, wanted: Size) -> io::Result<Drawn> {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("a.svg");
        std::fs::write(&path, text).unwrap();
        std::fs::write(tmp.path().join("red.png"), cerno_test_files::png(9, 9, RED)).unwrap();
        picture(&path, wanted, For::Picture)
    }

    fn pixel(rgb: &Rgb, x: u32, y: u32) -> [u8; 3] {
        let at = (y * rgb.width + x) as usize * 3;
        rgb.pixels[at..at + 3].try_into().unwrap()
    }

    #[test]
    fn a_small_svg_fills_the_view_and_stays_sharp() {
        // An icon whose left half is red. The rest is see-through.
        let icon = svg(24, 12, r#"<path fill="red" d="M0 0H12V12H0Z"/>"#);
        for long in [100, 1000, 3000] {
            let Drawn { rgb, full } = drawn(&icon, Size::long_side(long)).unwrap();
            assert_eq!((rgb.width, rgb.height), (long, long / 2));
            assert_eq!(full, (4096, 2048));
            // No pixel between the two is a blend, as an enlarged picture's would be.
            assert_eq!(pixel(&rgb, long / 2 - 1, long / 4), RED);
            assert_eq!(pixel(&rgb, long / 2, long / 4), WHITE);
        }
    }

    #[test]
    fn an_svg_has_a_size_at_100_percent_that_can_be_drawn() {
        let full = |width, height| {
            let text = svg(width, height, "");
            drawn(&text, Size::long_side(64)).unwrap().full
        };
        assert_eq!(full(5000, 2500), (5000, 2500));
        assert_eq!(full(100_000, 100_000), (8192, 8192));
        assert_eq!(full(1, 100_000), (1, 8192));
    }

    #[test]
    fn a_picture_inside_the_svg_shows_and_one_in_another_file_doesnt() {
        // A red PNG of one pixel.
        let inside = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAIAAACQd1PeAAAADElEQVR4nGP4z8AAAAMBAQDJ/pLvAAAAAElFTkSuQmCC";
        for (link, expected) in [(inside, RED), ("red.png", WHITE), ("/etc/passwd", WHITE)] {
            let image = format!(r#"<image width="9" height="9" href="{link}"/>"#);
            let Drawn { rgb, .. } = drawn(&svg(9, 9, &image), Size::long_side(9)).unwrap();
            assert_eq!(pixel(&rgb, 4, 4), expected, "{link}");
        }
    }

    #[test]
    fn text_shows_even_when_its_font_isnt_on_the_computer() {
        for family in [
            "No Such Font",
            "serif",
            "sans-serif",
            "monospace",
            "cursive",
            "fantasy",
        ] {
            let text = format!(r#"<text y="20" font-size="20" font-family="{family}">Hi</text>"#);
            let Drawn { rgb, .. } = drawn(&svg(24, 24, &text), Size::long_side(96)).unwrap();
            assert!(rgb.pixels.iter().any(|&level| level < 50), "{family}");
        }
    }

    #[test]
    fn an_svg_from_an_older_program_shows() {
        let text = svg(
            9,
            9,
            r#"<title>Été</title><path fill="red" d="M0 0H9V9H0Z"/>"#,
        );
        let units = |to: fn(u16) -> [u8; 2]| -> Vec<u8> {
            let marked = std::iter::once(0xFEFF).chain(text.encode_utf16());
            marked.flat_map(to).collect()
        };
        let latin_1 = text.chars().map(|c| u8::try_from(c).unwrap()).collect();
        for bytes in [latin_1, units(u16::to_le_bytes), units(u16::to_be_bytes)] {
            assert_eq!(to_text(bytes.clone()), text);
            let Drawn { rgb, .. } = draw(&bytes[..], Size::long_side(9)).unwrap();
            assert_eq!(pixel(&rgb, 4, 4), RED);
        }
    }

    #[test]
    fn a_damaged_svg_or_one_with_no_end_of_parts_is_an_error() {
        let size = Size::long_side(64);
        for text in [
            "",
            "not an SVG",
            "<svg",
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="0" height="0"/>"#,
        ] {
            assert!(drawn(text, size).is_err(), "{text:?}");
        }
        // Each group holds the one before it ten times.
        let groups: String = (1..10)
            .map(|i| {
                let uses = format!(r##"<use href="#a{}"/>"##, i - 1).repeat(10);
                format!(r#"<g id="a{i}">{uses}</g>"#)
            })
            .collect();
        let text = svg(
            9,
            9,
            &format!(r##"<rect id="a0"/>{groups}<use href="#a9"/>"##),
        );
        assert!(drawn(&text, size).is_err());
    }

    #[test]
    fn the_helpers_answer_reads_back_the_same() {
        let picture = || Drawn {
            rgb: Rgb {
                width: 2,
                height: 1,
                pixels: [RED, WHITE].concat(),
            },
            full: (4096, 2048),
        };
        let written = |drawn| {
            let mut bytes = Vec::new();
            write_answer(&mut bytes, drawn).unwrap();
            bytes
        };
        let bytes = written(Ok(picture()));
        assert_eq!(read_answer(&bytes[..]).unwrap(), picture());
        for end in 0..bytes.len() {
            assert!(read_answer(&bytes[..end]).is_err(), "{end}");
        }
        let error = read_answer(&written(Err("why".into()))[..]).unwrap_err();
        assert_eq!(error.to_string(), "why");
        let size = Size {
            within: [u32::MAX, 7],
            scale: 0.3,
        };
        assert_eq!(from_text(size_to_text(size).as_ref()), Some(size));
        assert_eq!(from_text("5".as_ref()), None);
    }

    #[test]
    fn only_a_start_that_asks_for_it_is_a_helper() {
        assert!(run_helper([]).is_none());
        assert!(run_helper(["/s/a.svg".into()]).is_none());
        assert!(run_helper(["--new-window".into(), HELPER.into()]).is_none());
    }
}
