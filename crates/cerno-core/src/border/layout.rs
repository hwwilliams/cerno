//! Places the text of a border in lines and columns, as each of its layouts has them (D-59, D-63).
//! Every length is in units of which the photo's long side has 1000, so the text is the same part of the
//! photo at every size.

use super::BorderLayout;
use super::letters::{ASCENT, DESCENT, Run, Style, Weight, width};
use super::words::BorderWords;

/// The text's sizes. The camera's name and the exposure are full size, and the rest is smaller and
/// lighter (D-64).
const FULL_SIZE: f64 = 22.0;
const SMALL_SIZE: f64 = 0.85 * FULL_SIZE;

const FULL: Style = Style {
    size: FULL_SIZE,
    weight: Weight::Medium,
    opacity: 1.0,
};
const FULL_BOLD: Style = Style {
    weight: Weight::Bold,
    ..FULL
};
const SMALL: Style = Style {
    size: SMALL_SIZE,
    weight: Weight::Medium,
    opacity: 0.68,
};
const RECIPE_NAME: Style = Style {
    weight: Weight::SemiBold,
    ..SMALL
};
const LABEL: Style = Style {
    opacity: 0.6,
    ..SMALL
};
const VALUE: Style = Style {
    weight: Weight::SemiBold,
    opacity: 1.0,
    ..SMALL
};

/// The room on each side of the dot between two pieces, as a part of their size.
const DOT_ROOM: f64 = 0.9;

/// The room above the date and the file name, which stand apart from the lines above them.
const FOOT_ROOM: f64 = 0.5 * SMALL_SIZE;

/// The columns of the recipe settings: a label, its value, and both again. They fit the longest text
/// that each can hold, so the settings keep their places from photo to photo.
const GRID_COLUMNS: [f64; 4] = [
    7.6 * SMALL_SIZE,
    4.0 * SMALL_SIZE,
    5.4 * SMALL_SIZE,
    8.0 * SMALL_SIZE,
];
const GRID_GAP: f64 = 0.9 * SMALL_SIZE;
const GRID_WIDTH: f64 =
    GRID_COLUMNS[0] + GRID_COLUMNS[1] + GRID_COLUMNS[2] + GRID_COLUMNS[3] + 3.0 * GRID_GAP;
/// The room above the settings.
const GRID_ROOM: f64 = 0.45 * SMALL_SIZE;

/// The least room that lines are made for. On a photo with less, the text is made smaller.
const LEAST_WIDTH: f64 = 300.0;

/// The room between two columns, and the most that a long name makes one of them ask for.
const COLUMN_GAP: f64 = 1.5 * FULL_SIZE;
const MOST_COLUMN: f64 = 460.0;

/// The pieces of a whole exposure: the focal length, the aperture, the shutter speed and the ISO.
const MOST_EXPOSURE: usize = 4;

/// The room between the bottom bar's two sides, and between its rule and the text after it.
const BAR_GAP: f64 = 1.2 * FULL_SIZE;
const RULE_GAP: f64 = 1.1 * FULL_SIZE;
const RULE_WIDTH: f64 = 1.0;

/// How much wider than its room a line can come out when it's exactly as wide, since sums are rounded.
const HAIR: f64 = 1e-6;

/// Where a line goes in the room it has: how much of what's left over is before it.
const LEFT: f64 = 0.0;
const CENTRE: f64 = 0.5;
const RIGHT: f64 = 1.0;

/// The text of a border. It's made at the top left of the room it has, and then moved to its place.
#[derive(Debug, Clone, Default, PartialEq)]
pub(super) struct Caption {
    pub runs: Vec<Run>,
    /// The bottom bar's thin line: its left, top, width and height.
    pub rule: Option<[f64; 4]>,
    pub top: f64,
    pub height: f64,
}

/// Places `words` in lines no wider than `wide`. None when there's nothing to show.
pub(super) fn caption(words: &BorderWords, layout: BorderLayout, wide: f64) -> Option<Caption> {
    let caption = match layout {
        BorderLayout::Tiers => tiers(words, false, wide),
        BorderLayout::RecipeCard => tiers(words, true, wide),
        BorderLayout::TwoColumns => columns(words, wide),
        BorderLayout::BottomBar => bar(words, wide),
    };
    (!caption.runs.is_empty()).then_some(caption)
}

/// Everything in centred lines, with the date and the file name in the corners below. As a card, the
/// recipe settings are in a grid.
fn tiers(words: &BorderWords, card: bool, wide: f64) -> Caption {
    let grid = card && !words.settings.is_empty();
    let room = wide.max(if grid { GRID_WIDTH } else { LEAST_WIDTH });
    let mut caption = Caption::default();
    caption.add(&pack(camera(words), room), room, CENTRE);
    caption.add(&pack(pieces(&words.exposure, FULL), room), room, CENTRE);
    caption.add(&pack(recipe(words), room), room, CENTRE);
    if grid {
        caption.add_grid(words, (room - GRID_WIDTH) / 2.0);
    } else {
        let settings = (words.settings.iter())
            .filter_map(|(label, value)| Some(format!("{label} {}", value.as_ref()?)))
            .map(|setting| Piece::new(setting, SMALL));
        caption.add(&pack(settings.collect(), room), room, CENTRE);
    }

    let (date, file_name) = (small(&words.date), small(&words.file_name));
    let both = !date.is_empty() && !file_name.is_empty();
    if !date.is_empty() || !file_name.is_empty() {
        caption.height += FOOT_ROOM;
    }
    let on_one_line = both && line_width(&date) + FULL_SIZE + line_width(&file_name) <= room;
    let top = caption.height;
    caption.add(&pack(date, room), room, LEFT);
    if on_one_line {
        caption.height = top;
    }
    caption.add(&pack(file_name, room), room, RIGHT);
    caption.scaled(wide / room)
}

/// The recipe on the right, and everything else on the left. The left column is as wide as its longest
/// line. When the recipe doesn't fit beside it, the exposure wraps two pieces to a line. When that isn't
/// enough, the text is made smaller.
fn columns(words: &BorderWords, wide: f64) -> Caption {
    let (camera, exposure, recipe) = (camera(words), pieces(&words.exposure, FULL), recipe(words));
    let tail = [small(&words.date), small(&words.file_name)].concat();
    let grid = !words.settings.is_empty();

    let widest = |lines: &[&[Piece]]| {
        let widths = lines.iter().map(|line| line_width(line));
        widths.fold(0.0, f64::max)
    };
    let (first, second) = exposure.split_at(exposure.len().min(2));
    let mut narrow = vec![camera.as_slice(), first, second];
    narrow.extend(tail.chunks(1));
    let narrow = widest(&narrow).min(MOST_COLUMN);
    let right = widest(&[&recipe])
        .min(MOST_COLUMN)
        .max(if grid { GRID_WIDTH } else { 0.0 });
    let gap = if narrow > 0.0 && right > 0.0 {
        COLUMN_GAP
    } else {
        0.0
    };
    let (longest, free) = (widest(&[&camera, &exposure, &tail]), wide - gap - right);
    let left = if longest > free && free < wide / 2.0 {
        narrow
    } else {
        longest.min(free).max(narrow)
    };
    let room = wide.max(left + gap + right);
    let right = room - left - gap;

    let mut first = Caption::default();
    first.add(&pack(camera, left), left, LEFT);
    let on_one_line = line_width(&exposure) <= left + HAIR;
    for line in exposure.chunks(if on_one_line { MOST_EXPOSURE } else { 2 }) {
        first.add(&pack(line.to_vec(), left), left, LEFT);
    }
    first.add(&pack(tail, left), left, LEFT);
    let mut second = Caption::default();
    second.add(&pack(recipe, right), right, RIGHT);
    if grid {
        second.add_grid(words, right - GRID_WIDTH);
    }
    let mut caption = Caption {
        height: first.height.max(second.height),
        ..Caption::default()
    };
    caption.put(first, 0.0);
    caption.put(second, left + gap);
    caption.scaled(wide / room)
}

/// One bar that's always as high: the camera over the date and the file name on the left, and the
/// exposure over the recipe's name and the film simulation on the right. The text is made smaller until
/// it fits. The recipe settings are left out.
fn bar(words: &BorderWords, wide: f64) -> Caption {
    let tail = [small(&words.date), small(&words.file_name)].concat();
    let side = |lines: [Vec<Piece>; 2]| {
        let wide = line_width(&lines[0]).max(line_width(&lines[1]));
        let mut side = Caption::default();
        for line in lines.into_iter().filter(|line| !line.is_empty()) {
            side.add(&[line], wide, LEFT);
        }
        (side, wide)
    };
    let (left, left_width) = side([camera(words), tail]);
    let (mut right, right_width) = side([pieces(&words.exposure, FULL_BOLD), recipe(words)]);
    let height = left.height.max(right.height);

    let between = BAR_GAP + RULE_WIDTH + RULE_GAP;
    let both = !left.runs.is_empty() && !right.runs.is_empty();
    let needed = left_width + right_width + if both { between } else { 0.0 };
    let room = wide.max(needed);
    let mut caption = Caption {
        height,
        ..Caption::default()
    };
    if both {
        right.rule = Some([-RULE_GAP - RULE_WIDTH, 0.0, RULE_WIDTH, right.height]);
    }
    caption.put(left, 0.0);
    caption.put(right, if both { room - right_width } else { 0.0 });

    // The bar stays as high, with the smaller text in its middle.
    let mut smaller = caption.scaled(wide / room);
    let above = (height - smaller.height) / 2.0;
    smaller.move_by(0.0, above);
    smaller.height = height;
    smaller
}

/// A text that stays on one line where it can, with how wide it is.
#[derive(Debug, Clone)]
struct Piece {
    text: String,
    style: Style,
    width: f64,
}

impl Piece {
    fn new(text: impl Into<String>, style: Style) -> Piece {
        let text = text.into();
        let width = width(&text, style);
        Piece { text, style, width }
    }
}

fn pieces<'a>(texts: impl IntoIterator<Item = &'a String>, style: Style) -> Vec<Piece> {
    (texts.into_iter())
        .map(|text| Piece::new(text.as_str(), style))
        .collect()
}

fn small(text: &Option<String>) -> Vec<Piece> {
    pieces(text, SMALL)
}

fn camera(words: &BorderWords) -> Vec<Piece> {
    pieces(&words.camera, FULL_BOLD)
}

/// The recipe's name and the film simulation.
fn recipe(words: &BorderWords) -> Vec<Piece> {
    [pieces(&words.recipe_name, RECIPE_NAME), small(&words.film)].concat()
}

/// The style of the dot between two pieces of a line, in the line's own size.
fn dot_style(line: &[Piece]) -> Style {
    Style {
        weight: Weight::Medium,
        ..line.first().map_or(SMALL, |piece| piece.style)
    }
}

/// How wide `line` is, with a dot between its pieces.
fn line_width(line: &[Piece]) -> f64 {
    let pieces: f64 = line.iter().map(|piece| piece.width).sum();
    pieces + line.len().saturating_sub(1) as f64 * dot_width(line)
}

fn dot_width(line: &[Piece]) -> f64 {
    if line.len() < 2 {
        return 0.0;
    }
    let dot = dot_style(line);
    width("·", dot) + 2.0 * DOT_ROOM * dot.size
}

fn line_height(size: f64) -> f64 {
    size * if size < FULL_SIZE { 1.5 } else { 1.55 }
}

/// Puts `pieces` in as few lines as they need to be no wider than `wide`. A piece that's too wide for a
/// line of its own is broken.
fn pack(pieces: Vec<Piece>, wide: f64) -> Vec<Vec<Piece>> {
    let gap = dot_width(&pieces);
    let mut lines: Vec<Vec<Piece>> = Vec::new();
    let mut used = 0.0;
    for piece in pieces {
        match lines.last_mut() {
            Some(line) if used + gap + piece.width <= wide + HAIR => {
                used += gap + piece.width;
                line.push(piece);
            }
            _ => {
                let parts = broken(piece, wide);
                used = parts.last().map_or(0.0, |part| part.width);
                lines.extend(parts.into_iter().map(|part| vec![part]));
            }
        }
    }
    lines
}

/// `piece` in parts no wider than `wide`. They end between words, or inside a word that's too wide for a
/// line of its own.
fn broken(mut piece: Piece, wide: f64) -> Vec<Piece> {
    let mut parts = Vec::new();
    while piece.width > wide + HAIR {
        let ends: Vec<usize> = (piece.text.char_indices())
            .map(|(at, _)| at)
            .skip(1)
            .collect();
        let fits = |&end: &usize| width(&piece.text[..end], piece.style) <= wide;
        let fitting = ends.partition_point(fits).max(1);
        let Some(&end) = ends.get(fitting - 1) else {
            // One character, which is all there is.
            break;
        };
        let space = if piece.text[end..].starts_with(' ') {
            Some(end)
        } else {
            piece.text[..end].rfind(' ')
        };
        let (part, rest) = piece.text.split_at(space.unwrap_or(end));
        let rest = Piece::new(rest.trim_start(), piece.style);
        parts.push(Piece::new(part, piece.style));
        piece = rest;
    }
    parts.push(piece);
    parts
}

impl Caption {
    /// Adds `lines` below what's there, each of them at its place in the room `wide`.
    fn add(&mut self, lines: &[Vec<Piece>], wide: f64, place: f64) {
        for line in lines {
            let mut left = (wide - line_width(line)) * place;
            let dot = dot_style(line);
            let gap = dot_width(line);
            for (i, piece) in line.iter().enumerate() {
                if i > 0 {
                    self.write("·", dot, left + DOT_ROOM * dot.size);
                    left += gap;
                }
                self.write(&piece.text, piece.style, left);
                left += piece.width;
            }
            self.height += line_height(dot.size);
        }
    }

    /// Adds the recipe settings below what's there: two of them to a row, and the last, which is the
    /// white balance, with the rest of its row. One that the camera doesn't have leaves its place empty.
    fn add_grid(&mut self, words: &BorderWords, left: f64) {
        self.height += GRID_ROOM;
        for row in words.settings.chunks(2) {
            let mut at = left;
            for ((label, value), columns) in row.iter().zip(GRID_COLUMNS.chunks(2)) {
                if let Some(value) = value {
                    self.write(label, LABEL, at);
                    self.write(value, VALUE, at + columns[0] + GRID_GAP);
                }
                at += columns[0] + columns[1] + 2.0 * GRID_GAP;
            }
            self.height += line_height(SMALL_SIZE);
        }
    }

    /// Writes `text` at `left` on the line that starts at the caption's height.
    fn write(&mut self, text: &str, style: Style, left: f64) {
        let size = style.size;
        let above = (line_height(size) - (ASCENT + DESCENT) * size) / 2.0;
        self.runs.push(Run {
            text: text.to_owned(),
            style,
            left,
            baseline: self.height + above + ASCENT * size,
        });
    }

    /// Puts `other` at `left`, in the middle of this one's height.
    fn put(&mut self, mut other: Caption, left: f64) {
        other.move_by(left, (self.height - other.height) / 2.0);
        self.runs.append(&mut other.runs);
        self.rule = self.rule.or(other.rule);
    }

    pub(super) fn move_by(&mut self, right: f64, down: f64) {
        for run in &mut self.runs {
            run.left += right;
            run.baseline += down;
        }
        self.top += down;
        if let Some([left, top, ..]) = &mut self.rule {
            *left += right;
            *top += down;
        }
    }

    /// The same caption with every length `scale` times as long.
    fn scaled(mut self, scale: f64) -> Caption {
        for run in &mut self.runs {
            run.style.size *= scale;
            run.left *= scale;
            run.baseline *= scale;
        }
        for length in self.rule.iter_mut().flatten() {
            *length *= scale;
        }
        self.height *= scale;
        self
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    /// The design's text, with the words as Cerno writes them.
    pub fn sample_words() -> BorderWords {
        let settings = [
            ("DR", "Auto"),
            ("Highlight", "−1"),
            ("Shadow", "0"),
            ("Color", "+4"),
            ("Sharpness", "0"),
            ("Clarity", "0"),
            ("NR", "+4"),
            ("Grain", "Off"),
            ("Color chrome", "Strong"),
            ("FX blue", "Strong"),
            ("WB", "Auto R+1 B−2"),
        ];
        BorderWords {
            camera: Some("FUJIFILM X100VI".into()),
            exposure: ["23 mm", "f/5.6", "1/250 s", "ISO 400"]
                .map(String::from)
                .into(),
            recipe_name: Some("LECIA X".into()),
            film: Some("Classic Chrome".into()),
            settings: settings
                .map(|(label, value)| (label, Some(value.into())))
                .into(),
            date: Some("2026-12-20".into()),
            file_name: Some("2026-12-20_0001".into()),
        }
    }

    /// Words with names of several lines, and settings as wide as the camera has them.
    fn long_words() -> BorderWords {
        let mut words = sample_words();
        words.camera = Some("A camera with a very long name ".repeat(4).trim().into());
        words.recipe_name = Some("é".repeat(90));
        words.film = Some("Black & white, with a red filter".into());
        words.file_name = Some("W".repeat(90));
        words.settings[0] = ("D-Range Priority", Some("Strong".into()));
        words.settings[7].1 = Some("Strong, large".into());
        words.settings[10].1 = Some("Auto Ambience Priority R−9 B−9".into());
        words
    }

    fn letters(text: &str) -> impl Iterator<Item = char> {
        text.chars().filter(|c| !c.is_whitespace() && *c != '·')
    }

    /// Checks that all of `words` is there, inside the room that it has, with no text on another.
    fn check(words: &BorderWords, layout: BorderLayout, wide: f64) {
        let case = format!("{layout:?} in {wide}");
        let caption = caption(words, layout, wide).expect("a caption");
        let mut boxes = Vec::new();
        for run in &caption.runs {
            let size = run.style.size;
            let (right, bottom) = (
                run.left + width(&run.text, run.style),
                run.baseline + DESCENT * size,
            );
            let hair = wide * 1e-6;
            assert!(run.left >= -hair && right <= wide + hair, "{case}: {run:?}");
            let top = run.baseline - ASCENT * size;
            assert!(
                top >= -hair && bottom <= caption.height + hair,
                "{case}: {run:?}"
            );
            boxes.push(([run.left, right], [top, bottom], &run.text));
        }
        for (i, (across, down, text)) in boxes.iter().enumerate() {
            for (other_across, other_down, other) in &boxes[..i] {
                let apart = |a: &[f64; 2], b: &[f64; 2]| {
                    let hair = wide * 1e-6;
                    a[1] <= b[0] + hair || b[1] <= a[0] + hair
                };
                assert!(
                    apart(across, other_across) || apart(down, other_down),
                    "{case}: {text:?} is on {other:?}"
                );
            }
        }

        let mut shown: Vec<char> = (caption.runs.iter())
            .flat_map(|run| letters(&run.text))
            .collect();
        let settings = (words.settings.iter())
            .filter(|_| layout != BorderLayout::BottomBar)
            .filter_map(|(label, value)| Some(format!("{label}{}", value.as_ref()?)));
        let mut all: Vec<char> = [&words.camera, &words.recipe_name, &words.film]
            .into_iter()
            .chain([&words.date, &words.file_name])
            .flatten()
            .chain(&words.exposure)
            .cloned()
            .chain(settings)
            .flat_map(|text| letters(&text).collect::<Vec<_>>())
            .collect();
        shown.sort_unstable();
        all.sort_unstable();
        assert_eq!(shown, all, "{case}");
    }

    #[test]
    fn no_text_is_cut_off_or_on_another() {
        let some = |change: fn(&mut BorderWords, BorderWords)| {
            let mut words = BorderWords::default();
            change(&mut words, long_words());
            words
        };
        let settings = some(|words, long| words.settings = long.settings);
        let words = [
            sample_words(),
            long_words(),
            some(|words, long| words.camera = long.camera),
            some(|words, long| words.recipe_name = long.recipe_name),
            some(|words, long| words.file_name = long.file_name),
            settings.clone(),
            some(|words, long| (words.date, words.film) = (long.date, long.film)),
        ];
        for words in &words {
            for layout in BorderLayout::ALL {
                // The bar has no settings.
                if layout == BorderLayout::BottomBar && *words == settings {
                    assert_eq!(caption(words, layout, 948.0), None);
                    continue;
                }
                for wide in [948.0, 281.0, 0.08] {
                    check(words, layout, wide);
                }
            }
        }
        for layout in BorderLayout::ALL {
            assert_eq!(caption(&BorderWords::default(), layout, 948.0), None);
        }
    }

    #[test]
    fn only_the_bottom_bar_stays_as_high_when_a_name_is_long() {
        let mut words = sample_words();
        words.recipe_name = Some("A recipe with a long name ".repeat(6));
        for layout in BorderLayout::ALL {
            let height = |words| caption(words, layout, 615.0).unwrap().height;
            let (short, long) = (height(&sample_words()), height(&words));
            if layout == BorderLayout::BottomBar {
                assert_eq!(short, long);
            } else {
                assert!(short + SMALL_SIZE < long, "{layout:?}");
            }
        }
    }

    #[test]
    fn two_columns_wrap_only_what_has_no_room() {
        let lines = |words: &BorderWords, wide| -> Vec<Vec<String>> {
            let caption = caption(words, BorderLayout::TwoColumns, wide).unwrap();
            let mut lines: Vec<(f64, Vec<String>)> = Vec::new();
            for run in caption.runs.into_iter().filter(|run| run.text != "·") {
                match lines.last_mut() {
                    Some((at, line)) if *at == run.baseline => line.push(run.text),
                    _ => lines.push((run.baseline, vec![run.text])),
                }
            }
            lines.into_iter().map(|(_, line)| line).collect()
        };
        // A portrait photo without a recipe: the left column has the whole width.
        let mut words = BorderWords {
            settings: Vec::new(),
            recipe_name: None,
            film: None,
            ..sample_words()
        };
        assert_eq!(lines(&words, 615.0)[1].len(), 4);
        // A name that needs more than the most a column asks for, and still has room.
        words.file_name = Some("A long file name ".repeat(4).trim().into());
        words.date = None;
        assert_eq!(lines(&words, 948.0).len(), 3);
        // Without the exposure, nothing takes its line.
        words.exposure.clear();
        let height = caption(&words, BorderLayout::TwoColumns, 948.0)
            .unwrap()
            .height;
        assert_eq!(height, line_height(FULL_SIZE) + line_height(SMALL_SIZE));
        // With the recipe beside it, two pieces to a line, however wide the name makes the column.
        words = sample_words();
        words.camera = Some("FUJIFILM X100VI with a long name".into());
        let lines = lines(&words, 615.0);
        assert_eq!((lines[1].len(), lines[2].len()), (2, 2), "{lines:?}");
    }

    #[test]
    fn a_long_name_breaks_between_words_where_it_can() {
        let texts = |text: &str, wide| -> Vec<String> {
            let parts = broken(Piece::new(text, FULL), wide);
            parts.into_iter().map(|part| part.text).collect()
        };
        let wide = width("one two", FULL);
        assert_eq!(texts("one two", wide), ["one two"]);
        assert_eq!(texts("one two two", wide), ["one two", "two"]);
        assert_eq!(texts("one twos", wide), ["one", "twos"]);
        let long = texts("éééééééééééé one", wide);
        assert!(long.len() > 2 && long.last().unwrap().ends_with("one"));
        assert_eq!(long.concat().replace(' ', ""), "ééééééééééééone");
        // One character can't be broken.
        assert_eq!(texts("éa", 0.1), ["é", "a"]);
    }

    #[test]
    fn a_setting_keeps_its_place_when_another_is_missing() {
        let places = |words: &BorderWords| -> Vec<_> {
            let caption = caption(words, BorderLayout::RecipeCard, 948.0).unwrap();
            let places = caption
                .runs
                .iter()
                .map(|run| (run.text.clone(), run.left.to_bits(), run.baseline.to_bits()));
            places.collect()
        };
        let mut words = sample_words();
        let mut all = places(&words);
        words.settings[5].1 = None;
        all.retain(|(text, ..)| text != "Clarity");
        let without = places(&words);
        assert_eq!(all.len(), without.len() + 1);
        assert!(without.iter().all(|place| all.contains(place)));
    }
}
