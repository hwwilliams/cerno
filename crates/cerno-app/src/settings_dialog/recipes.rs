//! The Recipes section of the Settings dialog: the saved film recipes, and the current photo's
//! settings to save as another (D-58).

use cerno_core::{Recipe, RecipeSettings};
use eframe::egui;

use super::Open;
use crate::look;

/// The button that saves the current photo's settings as a recipe.
const SAVE: &str = "Save this photo's recipe";

/// What the field for the new recipe's name is called.
const NEW_NAME: &str = "Name for the current photo's recipe";

/// What the section knows of the current photo.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct CurrentPhoto {
    pub name: String,
    pub recipe: PhotoRecipe,
}

/// The recipe settings of the current photo.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum PhotoRecipe {
    /// Its details are still to come.
    Loading,
    /// It was taken with another camera, or its settings can't be read.
    None,
    Read(Box<RecipeSettings>),
}

/// A recipe as the dialog shows it, with its name as typed.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Row {
    /// Stays with the row when one above it goes, so that its field keeps its state and whether it
    /// was typed in.
    key: u64,
    recipe: Recipe,
}

/// The name field in the row with `key`.
fn field_id(key: u64) -> egui::Id {
    egui::Id::unique("recipe").with(key)
}

/// Whether a recipe has no name, which Settings asks for before a save.
pub(super) fn has_problem(recipes: &[Recipe]) -> bool {
    !recipes.iter().all(Recipe::has_name)
}

/// What to say of `photo` when it matches one of `recipes`, or None when it matches none.
fn match_text(photo: &RecipeSettings, recipes: &[Recipe]) -> Option<String> {
    let mut matches = recipes.iter().filter(|recipe| recipe.settings == *photo);
    let first = matches.clone().next()?;
    // The one whose name the photo shows.
    let shown = matches.find(|recipe| recipe.has_name()).unwrap_or(first);
    Some(match shown.name.trim() {
        "" => "This matches a recipe that has no name yet.".to_owned(),
        name => format!("This matches {name}."),
    })
}

impl Open {
    /// Rows for `recipes`, in place of those the dialog has.
    pub(super) fn show_recipes(&mut self, recipes: &[Recipe]) {
        self.recipe_rows = recipes.iter().map(|r| self.recipe_row(r.clone())).collect();
    }

    fn recipe_row(&mut self, recipe: Recipe) -> Row {
        self.next_row += 1;
        Row {
            key: self.next_row,
            recipe,
        }
    }

    /// The recipes as the rows have them. A name typed is saved without the spaces around it.
    pub(super) fn recipes(&self) -> Vec<Recipe> {
        let recipe = |row: &Row| {
            let mut recipe = row.recipe.clone();
            self.trim_if_typed(field_id(row.key), &mut recipe.name);
            recipe
        };
        self.recipe_rows.iter().map(recipe).collect()
    }

    pub(super) fn recipes_section(
        &mut self,
        ui: &mut egui::Ui,
        can_save: bool,
        photo: Option<&CurrentPhoto>,
    ) {
        if !can_save {
            ui.disable();
        }
        ui.label(look::bold_text("Film recipes"));
        ui.weak(
            "The camera saves a recipe's settings in each photo, but not its name. A photo whose \
             settings match a recipe here can show that name in the overlay. Viewing has the \
             switch for it.",
        );
        ui.add_space(8.0);
        self.recipe_list(ui);

        ui.add_space(16.0);
        ui.label(look::bold_text("Current photo"));
        let Some(CurrentPhoto { name, recipe }) = photo else {
            ui.weak("No photo selected.");
            return;
        };
        match recipe {
            PhotoRecipe::Loading => {
                ui.weak(format!("Reading the settings of {name}…"));
            }
            PhotoRecipe::None => {
                ui.weak(format!(
                    "{name} has no recipe settings that Cerno can read."
                ));
            }
            PhotoRecipe::Read(settings) => {
                let matched = match_text(settings, &self.recipes());
                let matched_text = matched.as_ref().map(|text| format!(" {text}"));
                let matched_text = matched_text.unwrap_or_default();
                ui.weak(format!("{name}: {settings}.{matched_text}"));
                if matched.is_none() {
                    ui.add_space(8.0);
                    self.new_recipe(ui, settings);
                }
            }
        }
    }

    /// The saved recipes, each with its name, a button to remove it, and its settings.
    fn recipe_list(&mut self, ui: &mut egui::Ui) {
        if self.recipe_rows.is_empty() {
            ui.weak("No recipes saved yet.");
        }
        let mut removed = None;
        for (i, row) in self.recipe_rows.iter_mut().enumerate() {
            let n = i + 1;
            if i > 0 {
                ui.add_space(8.0);
            }
            // The row's button keeps its id, and so the keyboard focus, when a row above it goes.
            let scope =
                egui::UiBuilder::new().scope_id(egui::Id::unique("recipe row").with(row.key));
            ui.scope_builder(scope, |ui| {
                ui.horizontal(|ui| {
                    let width = beside(ui, "Remove");
                    let name = format!("Recipe {n} name");
                    let id = field_id(row.key);
                    let text = &mut row.recipe.name;
                    super::list_field(ui, &mut self.typed, id, text, "Recipe name", width, name);
                    let button = ui.button("Remove");
                    look::name_for_readers(&button, format!("Remove recipe {n}"));
                    if button.clicked() {
                        removed = Some(i);
                    }
                });
                ui.weak(row.recipe.settings.to_string());
                if !row.recipe.has_name() {
                    look::Warning::new(ui, "Give the recipe a name.", ui.available_width())
                        .show(ui);
                }
            });
        }
        if let Some(i) = removed {
            self.recipe_rows.remove(i);
        }
    }

    /// The field for a name, and the button that lists the current photo's `settings` under it.
    fn new_recipe(&mut self, ui: &mut egui::Ui, settings: &RecipeSettings) {
        let id = egui::Id::unique("new recipe");
        let save = ui.horizontal(|ui| {
            let width = beside(ui, SAVE);
            let field = egui::TextEdit::singleline(&mut self.new_recipe)
                .id(id)
                .hint_text("Recipe name")
                .desired_width(width);
            let field = look::text_box(ui, field);
            look::name_for_readers(&field, NEW_NAME.to_owned());
            let entered = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            ui.button(SAVE).clicked() || entered
        });
        if !save.inner {
            return;
        }
        let name = self.new_recipe.trim();
        if name.is_empty() {
            ui.memory_mut(|memory| memory.request_focus(id));
            return;
        }
        let recipe = Recipe {
            name: name.to_owned(),
            settings: settings.clone(),
        };
        self.new_recipe.clear();
        let row = self.recipe_row(recipe);
        // The field and the button go, since the photo matches a recipe now.
        ui.memory_mut(|memory| memory.request_focus(field_id(row.key)));
        self.recipe_rows.push(row);
    }
}

/// The width of a field with a button for `text` after it.
fn beside(ui: &egui::Ui, text: &str) -> f32 {
    let button = look::button_width(ui, text) + ui.spacing().item_spacing.x;
    (ui.available_width() - button).max(0.0)
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::Path;

    use cerno_core::Settings;
    use egui_kittest::Harness;
    use egui_kittest::kittest::Queryable;

    use super::super::tests::{click, click_save, is_off, open_at, type_in, value};
    use super::super::{Section, SettingsDialog};
    use super::*;

    const TWO: &str = "[[recipes]]\nname = \"Street\" # Ana's\nfilm_simulation = \"Acros\"\n\n\
                       [[recipes]]\nname = \"Hills\"\nfilm_simulation = \"Velvia\"\ncolor = 2\n";

    fn saved(file: &Path) -> Vec<(String, String)> {
        let recipes = Settings::load(file).unwrap().recipes.into_iter();
        recipes
            .map(|recipe| (recipe.name, recipe.settings.to_string()))
            .collect()
    }

    fn pairs(expected: &[(&str, &str)]) -> Vec<(String, String)> {
        let owned = |(name, settings): &(&str, &str)| (name.to_string(), settings.to_string());
        expected.iter().map(owned).collect()
    }

    /// The settings of the recipe at `i` in `TWO`.
    fn settings(i: usize) -> RecipeSettings {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("settings.toml");
        fs::write(&file, TWO).unwrap();
        Settings::load(&file).unwrap().recipes.remove(i).settings
    }

    /// Makes DSCF0001 the current photo.
    fn show_photo(harness: &mut Harness<'_, SettingsDialog>, recipe: PhotoRecipe) {
        harness.state_mut().photo = Some(CurrentPhoto {
            name: "DSCF0001".to_owned(),
            recipe,
        });
        harness.run();
    }

    fn velvia() -> PhotoRecipe {
        PhotoRecipe::Read(settings(1).into())
    }

    #[test]
    fn the_current_photos_recipe_is_saved_under_a_typed_name() {
        for enter in [false, true] {
            let (_tmp, file, mut harness) = open_at(Section::Recipes, "");
            harness.get_by_label("No recipes saved yet.");
            show_photo(&mut harness, velvia());
            harness.get_by_label("DSCF0001: Velvia · Color +2.");
            type_in(&mut harness, NEW_NAME, " Hills ");
            if enter {
                harness.key_press(egui::Key::Enter);
                harness.run();
            } else {
                click(&mut harness, SAVE);
            }
            // The photo matches it now, so there's nothing more to save.
            harness.get_by_label("DSCF0001: Velvia · Color +2. This matches Hills.");
            assert!(harness.query_by_label(SAVE).is_none());
            assert!(harness.query_by_label(NEW_NAME).is_none());
            assert_eq!(value(&harness, "Recipe 1 name"), "Hills");
            assert!(harness.get_by_label("Recipe 1 name").is_focused());
            assert_eq!(saved(&file), [], "nothing is saved before Save");
            click_save(&mut harness);
            assert_eq!(saved(&file), pairs(&[("Hills", "Velvia · Color +2")]));
        }
    }

    #[test]
    fn a_new_recipe_needs_a_name() {
        let (_tmp, _file, mut harness) = open_at(Section::Recipes, "");
        show_photo(&mut harness, velvia());
        type_in(&mut harness, NEW_NAME, "  ");
        click(&mut harness, SAVE);
        assert!(harness.get_by_label(NEW_NAME).is_focused());
        assert!(harness.query_by_label("Recipe 1 name").is_none());
    }

    #[test]
    fn recipes_are_renamed_and_removed() {
        let (_tmp, file, mut harness) = open_at(Section::Recipes, TWO);
        harness.get_by_label("Velvia · Color +2");
        type_in(&mut harness, "Recipe 1 name", " City ");
        click(&mut harness, "Remove recipe 2");
        click_save(&mut harness);
        assert_eq!(saved(&file), pairs(&[("City", "Acros")]));
        let text = fs::read_to_string(&file).unwrap();
        assert!(text.contains("name = \"City\" # Ana's"), "{text}");
    }

    #[test]
    fn a_name_typed_stays_with_its_recipe_when_one_above_goes() {
        let (_tmp, file, mut harness) = open_at(Section::Recipes, TWO);
        type_in(&mut harness, "Recipe 2 name", " Alps ");
        click(&mut harness, "Remove recipe 1");
        assert_eq!(value(&harness, "Recipe 1 name"), " Alps ");
        click_save(&mut harness);
        assert_eq!(saved(&file), pairs(&[("Alps", "Velvia · Color +2")]));
    }

    #[test]
    fn a_photo_that_matches_offers_its_recipe_again_once_that_is_removed() {
        let (_tmp, _file, mut harness) = open_at(Section::Recipes, TWO);
        show_photo(&mut harness, velvia());
        harness.get_by_label_contains("This matches Hills.");
        assert!(harness.query_by_label(SAVE).is_none());
        type_in(&mut harness, "Recipe 2 name", "");
        harness.get_by_label_contains("This matches a recipe that has no name yet.");
        assert!(harness.query_by_label(SAVE).is_none());
        click(&mut harness, "Remove recipe 2");
        assert!(harness.query_by_label_contains("This matches").is_none());
        harness.get_by_label(SAVE);
    }

    #[test]
    fn a_recipe_without_a_name_says_so_and_turns_save_off() {
        let (_tmp, _file, mut harness) = open_at(Section::Recipes, TWO);
        type_in(&mut harness, "Recipe 1 name", " ");
        harness.get_by_label_contains("Give the recipe a name.");
        harness.get_by_label("Recipes, to be corrected");
        assert!(is_off(&harness, "Save"));
        type_in(&mut harness, "Recipe 1 name", "City");
        assert!(!is_off(&harness, "Save"));
    }

    #[test]
    fn a_photo_without_recipe_settings_has_nothing_to_save() {
        let (_tmp, _file, mut harness) = open_at(Section::Recipes, "");
        harness.get_by_label("No photo selected.");
        for (recipe, text) in [
            (PhotoRecipe::Loading, "Reading the settings of DSCF0001…"),
            (
                PhotoRecipe::None,
                "DSCF0001 has no recipe settings that Cerno can read.",
            ),
        ] {
            show_photo(&mut harness, recipe);
            harness.get_by_label(text);
            assert!(harness.query_by_label(SAVE).is_none());
        }
    }
}
