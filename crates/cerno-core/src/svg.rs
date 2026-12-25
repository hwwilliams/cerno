//! Draws an SVG (D-180). A small file can take minutes to draw, and the library that draws it can't
//! be stopped partway. So Cerno starts itself again as a helper that draws one file, with limits on
//! its time and memory (D-182).

use std::ffi::{OsStr, OsString};
use std::fs::File;
use std::io::{self, Read, Write};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::OnceLock;
use std::sync::mpsc::{RecvTimeoutError, channel};
use std::time::Duration;

use resvg::tiny_skia::{Color, Pixmap, Transform};
use resvg::usvg::fontdb::{Database, Family, Query};
use resvg::usvg::{FontdbResolver, ImageHrefResolver, Options, Resolvers, Tree};

use crate::picture::{Size, invalid, pixel_count};
use crate::thumb::Rgb;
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

/// The most memory the helper may take, in bytes. Several thumbnails are made at the same time, so each
/// gets less. macOS doesn't hold a program to such a limit.
fn most_memory(whom: For) -> u64 {
    match whom {
        For::Picture => 2 << 30,
        For::Thumbnail => 1 << 30,
    }
}

/// The program to start as the helper. Unset in tests and other programs, which draw the SVG
/// themselves.
static PROGRAM: OnceLock<OsString> = OnceLock::new();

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
    let answer = to_bytes(draw(io::stdin().lock(), wanted));
    match io::stdout().lock().write_all(&answer) {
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

/// The SVG at `path`, drawn at the `wanted` size on white. An SVG that takes too long or too much memory
/// is an error.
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
        .arg(to_text(wanted))
        .arg(memory.to_string())
        .stdin(svg)
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| io::Error::other(format!("can't start Cerno's helper to draw it: {e}")))?;
    let mut output = helper.stdout.take().expect("its output is a pipe");
    let (sender, receiver) = channel();
    // Ends when the helper does, which closes the pipe.
    std::thread::spawn(move || {
        let mut answer = Vec::new();
        let read = output.read_to_end(&mut answer).map(|_| answer);
        let _ = sender.send(read);
    });
    let answer = receiver.recv_timeout(MOST_WAIT);
    if matches!(answer, Err(RecvTimeoutError::Timeout)) {
        let _ = helper.kill();
    }
    let done = helper.wait()?;
    match answer {
        Ok(answer) if done.success() => from_bytes(&answer?).map_err(invalid),
        // It ended by itself, and not at a limit.
        Ok(_) if done.code().is_some() => Err(invalid("the SVG can't be drawn".into())),
        _ => Err(invalid(
            "the SVG takes too long or too much memory to draw".into(),
        )),
    }
}

/// Draws the SVG in this process, for as long as it takes.
fn draw(svg: impl Read, wanted: Size) -> Result<Drawn, Error> {
    let mut text = String::new();
    svg.take(MOST_BYTES).read_to_string(&mut text)?;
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
    let sized = |long: f32| {
        let side = |side: f32| ((side / own * long).round() as u32).max(1);
        (side(width), side(height))
    };
    let full = sized(own.clamp(LEAST_LONG, MOST_LONG));
    let (w, h) = sized(wanted.long(full) as f32);
    pixel_count(w as usize, h as usize)?;
    let mut drawn = Pixmap::new(w, h).ok_or("the picture is too big to show")?;
    drawn.fill(Color::WHITE);
    let scale = Transform::from_scale(w as f32 / width, h as f32 / height);
    resvg::render(&tree, scale, &mut drawn.as_mut());
    // On white, so nothing is see-through.
    let (pixels, _) = drawn.data().as_chunks::<4>();
    let rgb = Rgb {
        width: w,
        height: h,
        pixels: pixels.iter().flat_map(|&[r, g, b, _]| [r, g, b]).collect(),
    };
    Ok(Drawn { rgb, full })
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
fn to_text(wanted: Size) -> String {
    let [width, height] = wanted.within;
    format!("{width},{height},{}", wanted.scale)
}

fn from_text(text: &OsStr) -> Option<Size> {
    let mut parts = text.to_str()?.split(',');
    let within = [parts.next()?.parse().ok()?, parts.next()?.parse().ok()?];
    let scale = parts.next()?.parse().ok()?;
    Some(Size { within, scale })
}

/// What the helper writes: a 1, four sizes and the pixels. Or a 0 and what went wrong.
fn to_bytes(drawn: Result<Drawn, Error>) -> Vec<u8> {
    match drawn {
        Ok(Drawn { rgb, full }) => {
            let sizes = [rgb.width, rgb.height, full.0, full.1].map(u32::to_le_bytes);
            [&[1], sizes.as_flattened(), &rgb.pixels].concat()
        }
        Err(e) => [&[0], e.to_string().as_bytes()].concat(),
    }
}

fn from_bytes(answer: &[u8]) -> Result<Drawn, Error> {
    let cut_off = "the helper's answer is cut off";
    let (&drew, rest) = answer.split_first().ok_or(cut_off)?;
    if drew == 0 {
        return Err(String::from_utf8_lossy(rest).into());
    }
    let (sizes, pixels) = rest.split_at_checked(16).ok_or(cut_off)?;
    let size = |at: usize| u32::from_le_bytes([0, 1, 2, 3].map(|i| sizes[at * 4 + i]));
    let (width, height) = (size(0), size(1));
    if pixels.len() != pixel_count(width as usize, height as usize)? * 3 {
        return Err(cut_off.into());
    }
    let rgb = Rgb {
        width,
        height,
        pixels: pixels.to_vec(),
    };
    Ok(Drawn {
        rgb,
        full: (size(2), size(3)),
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
        let bytes = to_bytes(Ok(picture()));
        assert_eq!(from_bytes(&bytes).unwrap(), picture());
        for end in 0..bytes.len() {
            assert!(from_bytes(&bytes[..end]).is_err(), "{end}");
        }
        let error = from_bytes(&to_bytes(Err("why".into()))).unwrap_err();
        assert_eq!(error.to_string(), "why");
        let size = Size {
            within: [u32::MAX, 7],
            scale: 0.3,
        };
        assert_eq!(from_text(to_text(size).as_ref()), Some(size));
        assert_eq!(from_text("5".as_ref()), None);
    }

    #[test]
    fn only_a_start_that_asks_for_it_is_a_helper() {
        assert!(run_helper([]).is_none());
        assert!(run_helper(["/s/a.svg".into()]).is_none());
        assert!(run_helper(["--new-window".into(), HELPER.into()]).is_none());
    }
}
