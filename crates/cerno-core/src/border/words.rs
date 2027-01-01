//! Writes the shot details that a border holds, as the border shows them.

use super::letters::clean;
use super::{Border, BorderLayout, BorderText};
use crate::capture::has_damaged_exif;
use crate::details::{ShotDetails, details_with, shot_details};
use crate::pairing::Photo;
use crate::recipe::Recipe;
use crate::settings::{Settings, ShutterUnit};

/// What the text in borders takes from Settings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WordChoices {
    /// The unit of the shutter speed (D-178).
    pub shutter_unit: ShutterUnit,
    /// The film recipes, which give the names (D-58).
    pub recipes: Vec<Recipe>,
}

impl WordChoices {
    /// The choices made in Settings.
    pub fn from_settings(settings: &Settings) -> WordChoices {
        WordChoices {
            shutter_unit: settings.shutter_unit,
            recipes: settings.recipes.clone(),
        }
    }
}

/// The text of a photo's border. A detail that the border leaves out is empty here, and so is one that
/// the photo doesn't have.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct BorderWords {
    pub(super) camera: Option<String>,
    /// The focal length, the aperture, the shutter speed and the ISO, as far as they're known.
    pub(super) exposure: Vec<String>,
    pub(super) recipe_name: Option<String>,
    pub(super) film: Option<String>,
    /// Each recipe setting's label and value, in the order of `RecipeSettings::slots`. Empty when the
    /// photo has none of them.
    pub(super) settings: Vec<(&'static str, Option<String>)>,
    pub(super) date: Option<String>,
    pub(super) file_name: Option<String>,
}

impl BorderWords {
    /// The details of `photo` that `text` picks, read from its files. Those that can't be read are left
    /// out.
    pub fn of(photo: &Photo, text: BorderText, choices: &WordChoices) -> BorderWords {
        let details = shot_details(photo).unwrap_or_default();
        BorderWords::new(text, &details, &photo.base().to_string_lossy(), choices)
    }

    /// The text of `border` around `photo`, and whether it lacks a detail that it shows, since a file
    /// couldn't be read.
    pub(crate) fn of_border(
        photo: &Photo,
        border: &Border,
        choices: &WordChoices,
    ) -> (BorderWords, bool) {
        let mut unread = false;
        let details = details_with(photo, |_, read| {
            let details = read();
            unread |= details.is_err();
            details
        })
        .unwrap_or_default();
        // One file can give the camera's name while the file with the other details can't be read.
        let beside_camera = ShotDetails {
            camera: None,
            ..details.clone()
        };
        let text = border.text;
        let shows_other = text.exposure
            || text.film
            || text.date
            || (text.recipe_settings && border.layout != BorderLayout::BottomBar)
            || (text.recipe_name && !choices.recipes.is_empty());
        let lacks = beside_camera == ShotDetails::default()
            && (shows_other || (text.camera && details.camera.is_none()))
            && (unread || has_damaged_exif(photo));
        let file_name = photo.base().to_string_lossy();
        let words = BorderWords::new(text, &details, &file_name, choices);
        (words, lacks)
    }

    /// The details that `text` picks. `file_name` has no extension.
    pub fn new(
        text: BorderText,
        details: &ShotDetails,
        file_name: &str,
        choices: &WordChoices,
    ) -> BorderWords {
        let words = |on: bool, words: Option<&str>| words.filter(|_| on).and_then(clean);
        let recipe = (details.recipe.as_ref())
            .and_then(|settings| Recipe::matching(choices.recipes.iter(), settings));
        let exposure = [
            details.focal_length_text(),
            details.aperture_text(),
            details.shutter_text(choices.shutter_unit),
            details.iso_text(),
        ];
        let settings = (details.recipe.as_ref())
            .filter(|_| text.recipe_settings)
            .map(|settings| settings.slots().to_vec())
            .filter(|slots| slots.iter().any(|(_, value)| value.is_some()));
        let date = details.taken.map(|at| at.strftime("%Y-%m-%d").to_string());
        BorderWords {
            camera: words(text.camera, details.camera.as_deref()),
            exposure: (exposure.into_iter().flatten())
                .filter(|_| text.exposure)
                .collect(),
            recipe_name: words(text.recipe_name, recipe.map(|recipe| recipe.name.as_str())),
            film: words(text.film, details.film_simulation.as_deref()),
            settings: settings.unwrap_or_default(),
            date: words(text.date, date.as_deref()),
            file_name: words(text.file_name, Some(file_name)),
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::preview::tests::{jpeg_with, photo, segment, solid_jpeg};
    use crate::recipe::RecipeSettings;
    use crate::recipe::tests::{acros, notes};
    use exif::{Tag, Value};
    use std::fs;

    /// The choices with a recipe that a photo with the usual maker notes matches.
    pub(crate) fn choices(shutter_unit: ShutterUnit) -> WordChoices {
        WordChoices {
            shutter_unit,
            recipes: vec![Recipe {
                name: "LECIA X".into(),
                settings: RecipeSettings::from_notes(&notes(&[], &[])).unwrap(),
            }],
        }
    }

    fn words(text: BorderText, details: &ShotDetails) -> BorderWords {
        BorderWords::new(text, details, "DSCF0042", &choices(ShutterUnit::Sec))
    }

    fn details() -> ShotDetails {
        ShotDetails {
            shutter: Some(1.0 / 250.0),
            aperture: Some(5.6),
            iso: Some(400),
            focal_length: Some(23.0),
            camera: Some("FUJIFILM X100VI".into()),
            film_simulation: Some("Classic Chrome".into()),
            recipe: RecipeSettings::from_notes(&notes(&[], &[])),
            taken: "2026-12-20T18:04:09".parse().ok(),
            ..ShotDetails::default()
        }
    }

    #[test]
    fn a_border_says_what_it_is_set_to() {
        let all = words(BorderText::ALL, &details());
        assert_eq!(all.camera.as_deref(), Some("FUJIFILM X100VI"));
        assert_eq!(all.exposure, ["23 mm", "f/5.6", "1/250 sec", "ISO 400"]);
        assert_eq!(all.recipe_name.as_deref(), Some("LECIA X"));
        assert_eq!(all.film.as_deref(), Some("Classic Chrome"));
        assert_eq!(all.settings.len(), 11);
        assert_eq!(all.date.as_deref(), Some("2026-12-20"));
        assert_eq!(all.file_name.as_deref(), Some("DSCF0042"));

        assert_eq!(
            words(BorderText::default(), &details()),
            BorderWords::default()
        );
        let only = BorderText {
            film: true,
            ..BorderText::default()
        };
        let film = BorderWords {
            film: all.film,
            ..BorderWords::default()
        };
        assert_eq!(words(only, &details()), film);
    }

    #[test]
    fn a_border_leaves_the_toning_out() {
        let toned = |warm, green| ShotDetails {
            recipe: acros(1, warm, green),
            ..details()
        };
        assert_ne!(toned(3, -18), toned(0, 0));
        let words = |details| words(BorderText::ALL, &details);
        assert_eq!(words(toned(3, -18)), words(toned(0, 0)));
        let labels = words(toned(3, -18))
            .settings
            .into_iter()
            .map(|(label, _)| label);
        assert!(!labels.collect::<Vec<_>>().contains(&"Toning"));
    }

    #[test]
    fn what_a_photo_lacks_is_left_out() {
        let bare = BorderWords::new(
            BorderText::ALL,
            &ShotDetails::default(),
            "a\nb",
            &choices(ShutterUnit::S),
        );
        let name = BorderWords {
            file_name: Some("a b".into()),
            ..BorderWords::default()
        };
        assert_eq!(bare, name);
        let some = ShotDetails {
            iso: Some(80),
            camera: Some(" \0".into()),
            ..ShotDetails::default()
        };
        let some = words(BorderText::ALL, &some);
        assert_eq!((some.camera, some.exposure), (None, vec!["ISO 80".into()]));
    }

    /// Whether a border with this layout and text lacks a detail of `photo`.
    fn lacks(photo: &Photo, layout: BorderLayout, text: BorderText) -> bool {
        let border = Border {
            layout,
            text,
            ..Border::default()
        };
        BorderWords::of_border(photo, &border, &choices(ShutterUnit::S)).1
    }

    #[test]
    fn a_border_lacks_what_an_exif_block_that_wont_read_may_hold() {
        let tmp = tempfile::tempdir().unwrap();
        let picture = solid_jpeg(8, 8, [0; 3]);
        let mut file = picture[..2].to_vec();
        segment(&mut file, 0xE1, b"Exif\0\0II*\0\xFF\xFF\xFF\x7F");
        file.extend(&picture[2..]);
        let damaged = photo(tmp.path(), &[("a.jpg", file)]);
        assert!(lacks(&damaged, BorderLayout::Tiers, BorderText::ALL));
        let file_name = BorderText {
            file_name: true,
            ..BorderText::default()
        };
        assert!(!lacks(&damaged, BorderLayout::Tiers, file_name));
    }

    #[test]
    fn a_border_lacks_only_what_it_shows_and_a_file_that_cant_be_read_may_hold() {
        use BorderLayout::{BottomBar, Tiers};
        let tmp = tempfile::tempdir().unwrap();
        let camera_of = |bytes: &[u8]| {
            let model = Value::Ascii(vec![b"X-T5".to_vec()]);
            jpeg_with(bytes, &[(Tag::Model, model)])
        };
        let jpeg = solid_jpeg(8, 8, [0; 3]);
        // The JPEG has no details, or only the camera. The RAF can't be read.
        let bare = photo(tmp.path(), &[("a.jpg", jpeg.clone()), ("a.raf", vec![])]);
        let named = photo(
            tmp.path(),
            &[("b.jpg", camera_of(&jpeg)), ("b.raf", vec![])],
        );
        let readable = photo(tmp.path(), &[("c.jpg", jpeg)]);
        for raf in [&bare, &named].map(|photo| photo.raf().unwrap()) {
            // A folder under its name opens, and fails when it's read.
            fs::remove_file(raf).unwrap();
            fs::create_dir(raf).unwrap();
        }

        let none = BorderText::default();
        let camera = BorderText {
            camera: true,
            ..none
        };
        let file_name = BorderText {
            file_name: true,
            ..none
        };
        let settings = BorderText {
            recipe_settings: true,
            ..none
        };
        assert!(lacks(&bare, Tiers, camera));
        assert!(lacks(&bare, Tiers, BorderText::ALL));
        // Each detail on its own.
        let exposure = BorderText {
            exposure: true,
            ..none
        };
        let film = BorderText { film: true, ..none };
        let date = BorderText { date: true, ..none };
        let recipe_name = BorderText {
            recipe_name: true,
            ..none
        };
        for text in [exposure, film, date, recipe_name, settings] {
            assert!(lacks(&bare, Tiers, text), "{text:?}");
        }
        assert!(!lacks(&bare, BottomBar, settings));
        // Without recipes, no border shows a recipe's name.
        let unnamed = Border {
            text: recipe_name,
            ..Border::default()
        };
        let no_recipes = WordChoices {
            recipes: Vec::new(),
            ..choices(ShutterUnit::S)
        };
        assert!(!BorderWords::of_border(&bare, &unnamed, &no_recipes).1);
        assert!(!lacks(&bare, Tiers, file_name));
        assert!(!lacks(&bare, Tiers, none));
        assert!(!lacks(&named, Tiers, camera));
        assert!(lacks(&named, Tiers, BorderText::ALL));
        assert!(!lacks(&readable, Tiers, BorderText::ALL));
    }
}
