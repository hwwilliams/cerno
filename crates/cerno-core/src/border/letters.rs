//! Measures and draws the text in a border. It's set in Instrument Sans, a typeface of its own (D-110).
//! resvg does the work, which draws the letters as shapes. So they come out the same at every size, and
//! no wider or narrower than they were measured.

use std::collections::HashMap;
use std::fmt::Write;
use std::sync::{LazyLock, Mutex, PoisonError};

use resvg::tiny_skia::{Color, Pixmap, Transform};
use resvg::usvg::fontdb::Database;
use resvg::usvg::{
    Font, FontData, FontKey, FontResolver, FontdbResolver, ImageHrefResolver, Node, Options,
    Resolvers, Tree,
};

use crate::thumb::Rgb;
use crate::xmp::can_hold;

/// How far the typeface reaches above and below the line that letters stand on, as parts of its size.
/// The font files give both.
pub(super) const ASCENT: f64 = 0.97;
pub(super) const DESCENT: f64 = 0.25;

/// The room after each letter, as a part of the text's size.
const LETTER_SPACING: f64 = 0.02;

const RULE_OPACITY: f64 = 0.35;

/// The size that text is measured at.
const MEASURED: f64 = 100.0;

/// The most characters of one text that a border shows. A file name has no more on most disks, so only
/// a camera's name or a recipe's can be cut. EXIF that's damaged can hold a name of any length.
const MOST_CHARS: usize = 255;

/// How bold a text is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Weight {
    Medium,
    SemiBold,
    Bold,
}

impl Weight {
    /// The number that fonts have for it.
    fn number(self) -> u16 {
        match self {
            Weight::Medium => 500,
            Weight::SemiBold => 600,
            Weight::Bold => 700,
        }
    }
}

/// How a text looks.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Style {
    pub size: f64,
    pub weight: Weight,
    /// From 0, which can't be seen, to 1.
    pub opacity: f64,
}

/// A text at its place. Like every length here, the place is in the layout's units.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Run {
    pub text: String,
    pub style: Style,
    pub left: f64,
    /// Where the line that the letters stand on is.
    pub baseline: f64,
}

/// `text` as a border can show it: on one line, without characters that can't be drawn, and with no
/// more than `MOST_CHARS`. None when that leaves nothing.
pub(super) fn clean(text: &str) -> Option<String> {
    let shown: String = (text.chars())
        .map(|c| {
            if c.is_control() || !can_hold(c.encode_utf8(&mut [0; 4])) {
                ' '
            } else {
                c
            }
        })
        .collect();
    let mut line = shown.split_whitespace().collect::<Vec<_>>().join(" ");
    if let Some((cut, _)) = line.char_indices().nth(MOST_CHARS) {
        line.truncate(cut);
        line.pop();
        line.push('…');
    }
    (!line.is_empty()).then_some(line)
}

/// How wide `text` is in this style.
pub(super) fn width(text: &str, style: Style) -> f64 {
    let run = Run {
        text: text.to_owned(),
        style: Style {
            size: MEASURED,
            ..style
        },
        left: 0.0,
        baseline: 0.0,
    };
    let Some(tree) = tree(&svg(&[run], None, [0; 3])) else {
        return 0.0;
    };
    let widths = tree.root().children().iter().map(|node| match node {
        Node::Text(text) => f64::from(text.bounding_box().width()),
        _ => 0.0,
    });
    widths.sum::<f64>() * style.size / MEASURED
}

/// Draws `runs` and the thin line `rule` in the colour `ink` onto `picture`, which has the one colour
/// `paper` where they go. `rule` has a left, a top, a width and a height.
/// The part that's drawn has its left, top, width and height at `part`, in pixels. A point of the
/// layout is `scale` times as far from `origin`, which is in pixels too.
pub(super) fn draw(
    picture: &mut Rgb,
    runs: &[Run],
    rule: Option<[f64; 4]>,
    [ink, paper]: [[u8; 3]; 2],
    [left, top, width, height]: [u32; 4],
    origin: [f64; 2],
    scale: f64,
) {
    let (Some(tree), Some(mut drawn)) = (tree(&svg(runs, rule, ink)), Pixmap::new(width, height))
    else {
        return;
    };
    let [red, green, blue] = paper;
    drawn.fill(Color::from_rgba8(red, green, blue, 255));
    let to = Transform::from_row(
        scale as f32,
        0.0,
        0.0,
        scale as f32,
        (origin[0] - f64::from(left)) as f32,
        (origin[1] - f64::from(top)) as f32,
    );
    resvg::render(&tree, to, &mut drawn.as_mut());
    let row = picture.width as usize;
    let (picture, _) = picture.pixels.as_chunks_mut::<3>();
    let (drawn, _) = drawn.data().as_chunks::<4>();
    for (y, from) in drawn.chunks_exact(width as usize).enumerate() {
        let start = (top as usize + y) * row + left as usize;
        for (to, [red, green, blue, _]) in picture[start..].iter_mut().zip(from) {
            // Nothing in it is see-through, since the paper isn't.
            *to = [*red, *green, *blue];
        }
    }
}

/// The SVG that holds `runs` and `rule` in this colour. Without optical sizing, a font's letters are as
/// wide for their size when they're drawn as when they're measured.
fn svg(runs: &[Run], rule: Option<[f64; 4]>, [red, green, blue]: [u8; 3]) -> String {
    let mut svg = format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"1000\" height=\"1000\" \
         font-family=\"Instrument Sans\" font-optical-sizing=\"none\" \
         fill=\"rgb({red},{green},{blue})\">"
    );
    for Run {
        text,
        style,
        left,
        baseline,
    } in runs
    {
        let _ = write!(
            svg,
            "<text x=\"{left}\" y=\"{baseline}\" font-size=\"{}\" font-weight=\"{}\" \
             letter-spacing=\"{}\" fill-opacity=\"{}\">{}</text>",
            style.size,
            style.weight.number(),
            style.size * LETTER_SPACING,
            style.opacity,
            quick_xml::escape::escape(text),
        );
    }
    if let Some([left, top, width, height]) = rule {
        let _ = write!(
            svg,
            "<rect x=\"{left}\" y=\"{top}\" width=\"{width}\" height=\"{height}\" \
             fill-opacity=\"{RULE_OPACITY}\"/>"
        );
    }
    svg + "</svg>"
}

/// None when the SVG can't be read, which `clean` text never causes.
fn tree(svg: &str) -> Option<Tree> {
    let resolvers = Resolvers {
        image_href: ImageHrefResolver::default(),
        font: &*FACES,
    };
    Tree::from_str(svg, &Options::default(), &resolvers).ok()
}

/// The faces of Instrument Sans. Their licence is `OFL.txt` beside the files.
const OWN: [&[u8]; 3] = [
    include_bytes!("../../../../assets/fonts/instrument-sans/InstrumentSans-Medium.ttf"),
    include_bytes!("../../../../assets/fonts/instrument-sans/InstrumentSans-SemiBold.ttf"),
    include_bytes!("../../../../assets/fonts/instrument-sans/InstrumentSans-Bold.ttf"),
];

static FACES: LazyLock<Faces> = LazyLock::new(|| Faces {
    own: FontdbResolver::new(own_faces),
    all: FontdbResolver::new(|| {
        let mut faces = own_faces();
        faces.load_system_fonts();
        faces
    }),
    found: Mutex::default(),
    last: Mutex::default(),
});

fn own_faces() -> Database {
    let mut faces = Database::new();
    for face in OWN {
        faces.load_font_data(face.to_vec());
    }
    faces
}

/// The typeface, and the computer's fonts for the letters it lacks, such as those of a recipe with a
/// Japanese name. Those fonts take a moment to find, so they're looked for once a letter needs one.
struct Faces {
    own: FontdbResolver,
    /// The typeface's faces first, so they have the same keys as in `own`.
    all: FontdbResolver,
    /// The face found for each letter, or None when no font has it. Finding one opens every font of the
    /// computer, and each measuring asks again.
    found: Mutex<Found>,
    /// The computer's font that was read last. A font with Japanese letters can take up many megabytes,
    /// and each measuring asks for it again.
    last: Mutex<Option<(FontKey, FontData)>>,
}

/// The faces found, by the letter and the faces that don't have it.
type Found = HashMap<(char, Vec<FontKey>), Option<FontKey>>;

impl FontResolver for Faces {
    fn select_font(&self, font: &Font) -> Option<FontKey> {
        self.own.select_font(font)
    }

    fn select_fallback(&self, c: char, font: &Font, used: &[FontKey]) -> Option<FontKey> {
        let mut found = self.found.lock().unwrap_or_else(PoisonError::into_inner);
        *(found.entry((c, used.to_vec())))
            .or_insert_with(|| self.all.select_fallback(c, font, used))
    }

    fn load(&self, key: FontKey) -> Option<FontData> {
        if key.0 < OWN.len() as u64 {
            return self.own.load(key);
        }
        let mut last = self.last.lock().unwrap_or_else(PoisonError::into_inner);
        if last.as_ref().is_none_or(|(there, _)| *there != key) {
            *last = Some((key, self.all.load(key)?));
        }
        last.as_ref().map(|(_, font)| font.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FULL: Style = Style {
        size: 22.0,
        weight: Weight::Medium,
        opacity: 1.0,
    };

    #[test]
    fn text_is_as_wide_as_the_mockup_shows_it() {
        let style = |size, weight| Style {
            size,
            weight,
            opacity: 1.0,
        };
        // Measured in the mockup, in Chrome at 1200 px wide.
        for (text, size, weight, wide) in [
            ("FUJIFILM X100VI", 22.0, Weight::Bold, 178.0),
            ("ISO 400", 22.0, Weight::Medium, 85.0),
            ("LECIA X", 18.7, Weight::SemiBold, 75.0),
            ("Classic Chrome", 18.7, Weight::Medium, 144.0),
            ("2026-12-20_0001", 18.7, Weight::Medium, 154.0),
        ] {
            let width = width(text, style(size, weight));
            assert!((width / wide - 1.0).abs() < 0.03, "{text}: {width}");
        }
        assert_eq!(width("", FULL), 0.0);
        let twice = Style { size: 44.0, ..FULL };
        assert!((width("Ay", twice) - 2.0 * width("Ay", FULL)).abs() < 1e-3);
    }

    #[test]
    fn text_that_came_from_a_file_is_made_fit_to_draw() {
        let clean = |text: &str| super::clean(text);
        assert_eq!(clean(" a\tb\n\u{0}c  d\u{ffff} ").unwrap(), "a b c d");
        assert_eq!(clean("\u{7}\n"), None);
        assert_eq!(clean("<b>&amp;").unwrap(), "<b>&amp;");
        let long = "é".repeat(MOST_CHARS);
        assert_eq!(clean(&long).as_ref(), Some(&long));
        let cut = clean(&format!("{long}é")).unwrap();
        assert_eq!(cut.chars().count(), MOST_CHARS);
        assert!(cut.ends_with("é…"));
        // Every sign that XML gives a meaning is a letter like any other here.
        assert!(width("<b>&amp;\"'", FULL) > width("<b>", FULL) + width("&", FULL));
    }

    #[test]
    fn text_is_drawn_at_its_place_and_nowhere_else() {
        let paper = [255, 255, 255];
        let mut picture = Rgb {
            width: 300,
            height: 120,
            pixels: [9, 9, 9].repeat(300 * 120),
        };
        let part = [20, 30, 260, 60];
        for y in part[1]..part[1] + part[3] {
            let at = (y as usize * 300 + 20) * 3;
            picture.pixels[at..at + 260 * 3].fill(255);
        }
        let run = Run {
            text: "HH".into(),
            style: FULL,
            left: 10.0,
            baseline: 20.0,
        };
        let ink = [200, 0, 0];
        let colours = [ink, paper];
        draw(&mut picture, &[run], None, colours, part, [40.0, 30.0], 2.0);
        let inked: Vec<_> = (picture.pixels.as_chunks::<3>().0.iter().enumerate())
            .filter(|(_, px)| **px == ink)
            .map(|(i, _)| (i % 300, i / 300))
            .collect();
        let side = |of: fn(&(usize, usize)) -> usize| {
            let all = inked.iter().map(of);
            (all.clone().min().unwrap(), all.max().unwrap())
        };
        let (left, right) = side(|(x, _)| *x);
        let wide = 2.0 * width("HH", FULL);
        assert!((60..66).contains(&left), "{left}");
        assert!((right as f64) < 60.0 + wide && right as f64 > 50.0 + wide);
        // They stand on the line at 20, and capitals are 0.7 of the size high.
        let (top, bottom) = side(|(_, y)| *y);
        assert_eq!(bottom, 30 + 40 - 1);
        assert!((38..41).contains(&top), "{top}");
        assert_eq!(picture.pixels[..3], [9; 3]);
    }

    #[test]
    fn a_font_of_the_computer_is_read_once() {
        let first = FontKey(OWN.len() as u64);
        // A computer without fonts has nothing to check.
        if let (Some(font), Some(again)) = (FACES.load(first), FACES.load(first)) {
            assert!(std::sync::Arc::ptr_eq(&font.data, &again.data));
        }
    }
}
