//! Writes the shot details that a border holds, as the border shows them.

use super::BorderText;
use super::letters::clean;
use crate::details::{ShotDetails, shot_details};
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
        let recipe = (details.recipe.as_ref())
            .and_then(|settings| Recipe::matching(choices.recipes.iter(), settings));
        // `clean` leaves out a name that's empty.
        let recipe_name = recipe.map(|recipe| recipe.name.as_str());
        let file_name = photo.base().to_string_lossy();
        BorderWords::new(
            text,
            &details,
            recipe_name,
            &file_name,
            choices.shutter_unit,
        )
    }

    /// The details that `text` picks. `recipe_name` is the name of the film recipe that the photo
    /// matches, and `file_name` has no extension. The shutter speed is written in `unit` (D-178).
    pub fn new(
        text: BorderText,
        details: &ShotDetails,
        recipe_name: Option<&str>,
        file_name: &str,
        unit: ShutterUnit,
    ) -> BorderWords {
        let words = |on: bool, words: Option<&str>| words.filter(|_| on).and_then(clean);
        let exposure = [
            details.focal_length_text(),
            details.aperture_text(),
            details.shutter_text(unit),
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
            recipe_name: words(text.recipe_name, recipe_name),
            film: words(text.film, details.film_simulation.as_deref()),
            settings: settings.unwrap_or_default(),
            date: words(text.date, date.as_deref()),
            file_name: words(text.file_name, Some(file_name)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::recipe::RecipeSettings;
    use crate::recipe::tests::notes;

    const ALL: BorderText = BorderText {
        camera: true,
        exposure: true,
        recipe_name: true,
        film: true,
        recipe_settings: true,
        date: true,
        file_name: true,
    };

    fn words(text: BorderText, details: &ShotDetails) -> BorderWords {
        BorderWords::new(text, details, Some("LECIA X"), "DSCF0042", ShutterUnit::Sec)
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
        let all = words(ALL, &details());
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
    fn what_a_photo_lacks_is_left_out() {
        let bare = BorderWords::new(ALL, &ShotDetails::default(), None, "a\nb", ShutterUnit::S);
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
        let some = words(ALL, &some);
        assert_eq!((some.camera, some.exposure), (None, vec!["ISO 80".into()]));
    }
}
