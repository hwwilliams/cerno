//! A photo's border at export (D-56). The `xmp` module reads and writes it.

mod frame;
mod layout;
mod letters;
mod words;

pub use frame::{BorderFrame, DrawnText, Placed};
pub use words::{BorderWords, WordChoices};
#[cfg(test)]
pub(crate) use {frame::tests::bounds, words::tests::choices};

use crate::crop::STEPS;

/// A border's colour, width, shape and shot details (D-57, D-59, D-63).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Border {
    pub colour: [u8; 3],
    width: f64,
    pub shape: BorderShape,
    pub layout: BorderLayout,
    pub text: BorderText,
}

impl Border {
    /// A border with this width, as a part of the photo's long side. The width is clamped to
    /// 0 to 0.12 and rounded to six decimals so it reads back the same. None for a non-finite width.
    pub fn new(
        colour: [u8; 3],
        width: f64,
        shape: BorderShape,
        layout: BorderLayout,
        text: BorderText,
    ) -> Option<Border> {
        if !width.is_finite() {
            return None;
        }
        // Adding zero turns a negative zero into a positive one.
        let width = (width.clamp(0.0, 0.12) * STEPS).round() / STEPS + 0.0;
        Some(Border {
            colour,
            width,
            shape,
            layout,
            text,
        })
    }

    /// The width as a part of the photo's long side.
    pub fn width(&self) -> f64 {
        self.width
    }

    /// The values of the sidecar's fields: the colour, the width, the shape, the layout and the text.
    pub(crate) fn values(&self) -> [String; 5] {
        [
            colour_text(self.colour),
            self.width.to_string(),
            self.shape.name().to_owned(),
            self.layout.name().to_owned(),
            self.text.to_words(),
        ]
    }

    /// The border with these `values`. None when one of them can't be read.
    pub(crate) fn from_values([colour, width, shape, layout, text]: [&str; 5]) -> Option<Border> {
        Border::new(
            colour_from_text(colour)?,
            width.parse().ok()?,
            BorderShape::from_name(shape)?,
            BorderLayout::from_name(layout)?,
            BorderText::from_words(text)?,
        )
    }

    /// The border on one line, for `from_line` to read. It has the sidecar's words.
    pub fn to_line(&self) -> String {
        self.values().join(" ")
    }

    /// The border that `to_line` wrote. None when the line can't be read.
    pub fn from_line(line: &str) -> Option<Border> {
        let mut parts = line.splitn(5, ' ');
        let mut next = || parts.next();
        Border::from_values([next()?, next()?, next()?, next()?, next()?])
    }
}

/// A colour as `#` and six hexadecimal digits.
pub fn colour_text([red, green, blue]: [u8; 3]) -> String {
    format!("#{red:02x}{green:02x}{blue:02x}")
}

/// The colour that `colour_text` wrote. None when `text` isn't one.
pub fn colour_from_text(text: &str) -> Option<[u8; 3]> {
    let hex = text.strip_prefix('#')?;
    if hex.len() != 6 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let [_, red, green, blue] = u32::from_str_radix(hex, 16).ok()?.to_be_bytes();
    Some([red, green, blue])
}

impl Default for Border {
    fn default() -> Self {
        Border {
            colour: [255; 3],
            width: 0.04,
            shape: BorderShape::Even,
            layout: BorderLayout::Tiers,
            text: BorderText {
                camera: true,
                exposure: true,
                recipe_name: true,
                film: true,
                ..BorderText::default()
            },
        }
    }
}

/// The shape of the photo and border together.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BorderShape {
    Even,
    Square,
    FourByFive,
    ThreeByFour,
}

impl BorderShape {
    pub const ALL: [BorderShape; 4] = [
        BorderShape::Even,
        BorderShape::Square,
        BorderShape::FourByFive,
        BorderShape::ThreeByFour,
    ];

    /// The width-to-height ratio to pad to. An even border has no fixed ratio.
    pub fn ratio(self) -> Option<(u32, u32)> {
        match self {
            Self::Even => None,
            Self::Square => Some((1, 1)),
            Self::FourByFive => Some((4, 5)),
            Self::ThreeByFour => Some((3, 4)),
        }
    }

    /// Its name in the sidecar.
    pub(crate) fn name(self) -> &'static str {
        match self {
            BorderShape::Even => "even",
            BorderShape::Square => "1:1",
            BorderShape::FourByFive => "4:5",
            BorderShape::ThreeByFour => "3:4",
        }
    }

    pub(crate) fn from_name(name: &str) -> Option<BorderShape> {
        (BorderShape::ALL.into_iter()).find(|one| one.name() == name)
    }
}

/// How the shot details are arranged in the border.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BorderLayout {
    Tiers,
    TwoColumns,
    RecipeCard,
    BottomBar,
}

impl BorderLayout {
    pub const ALL: [BorderLayout; 4] = [
        BorderLayout::Tiers,
        BorderLayout::TwoColumns,
        BorderLayout::RecipeCard,
        BorderLayout::BottomBar,
    ];

    /// Its name in the sidecar.
    pub(crate) fn name(self) -> &'static str {
        match self {
            BorderLayout::Tiers => "tiers",
            BorderLayout::TwoColumns => "columns",
            BorderLayout::RecipeCard => "card",
            BorderLayout::BottomBar => "bar",
        }
    }

    pub(crate) fn from_name(name: &str) -> Option<BorderLayout> {
        (BorderLayout::ALL.into_iter()).find(|one| one.name() == name)
    }
}

/// Which shot details the border shows.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct BorderText {
    pub camera: bool,
    pub exposure: bool,
    pub recipe_name: bool,
    pub film: bool,
    pub recipe_settings: bool,
    pub date: bool,
    pub file_name: bool,
}

impl BorderText {
    /// Every detail that a border can show.
    pub const ALL: BorderText = BorderText {
        camera: true,
        exposure: true,
        recipe_name: true,
        film: true,
        recipe_settings: true,
        date: true,
        file_name: true,
    };

    /// The sidecar's words, in the order they go in it, and the field each sets.
    fn words(&mut self) -> [(&'static str, &mut bool); 7] {
        [
            ("camera", &mut self.camera),
            ("exposure", &mut self.exposure),
            ("recipe", &mut self.recipe_name),
            ("film", &mut self.film),
            ("settings", &mut self.recipe_settings),
            ("date", &mut self.date),
            ("file", &mut self.file_name),
        ]
    }

    pub(crate) fn to_words(mut self) -> String {
        self.words()
            .into_iter()
            .filter_map(|(word, on)| (*on).then_some(word))
            .collect::<Vec<_>>()
            .join(" ")
    }

    pub(crate) fn from_words(words: &str) -> Option<Self> {
        let mut text = Self::default();
        let mut fields = text.words();
        for word in words.split_ascii_whitespace() {
            let (_, on) = fields.iter_mut().find(|(name, _)| *name == word)?;
            **on = true;
        }
        Some(text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_width_is_clamped_rounded_and_never_negative_zero() {
        let width = |w| {
            Border::new(
                [0; 3],
                w,
                BorderShape::Even,
                BorderLayout::Tiers,
                BorderText::default(),
            )
            .map(|border| border.width())
        };
        assert_eq!(width(-1.0), Some(0.0));
        assert!(!width(-0.0).unwrap().is_sign_negative());
        assert_eq!(width(0.043_210_5), Some(0.043_211));
        assert_eq!(width(1.0), Some(0.12));
        for invalid in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            assert_eq!(width(invalid), None);
        }
    }

    #[test]
    fn a_line_holds_every_border_and_a_damaged_one_gives_none() {
        for text in [BorderText::default(), BorderText::ALL] {
            for (shape, layout) in BorderShape::ALL.into_iter().zip(BorderLayout::ALL) {
                let border = Border::new([0x0a, 0xff, 0x30], 0.035, shape, layout, text).unwrap();
                assert_eq!(Border::from_line(&border.to_line()), Some(border));
            }
        }
        let line = Border::default().to_line();
        assert_eq!(line, "#ffffff 0.04 even tiers camera exposure recipe film");
        for damaged in [
            "",
            "#ffffff 0.04 even tiers",
            "#fffff 0.04 even tiers camera",
            "#ffffff wide even tiers camera",
            "#ffffff NaN even tiers camera",
            "#ffffff 0.04 round tiers camera",
            "#ffffff 0.04 even tiers lens",
        ] {
            assert_eq!(Border::from_line(damaged), None, "{damaged}");
        }
    }

    #[test]
    fn each_shape_has_its_own_ratio() {
        assert_eq!(BorderShape::Even.ratio(), None);
        assert_eq!(BorderShape::Square.ratio(), Some((1, 1)));
        assert_eq!(BorderShape::FourByFive.ratio(), Some((4, 5)));
        assert_eq!(BorderShape::ThreeByFour.ratio(), Some((3, 4)));
    }
}
