//! Film recipes (D-58): the settings a Fujifilm camera made a photo's picture with, how Cerno writes
//! them, and which of them count when two photos are compared (D-69).
//!
//! The maker notes hold the settings and never the recipe's name. The numbers they hold are from
//! exiftool's tables.

use std::fmt;

use toml_edit::{DocumentMut, Item, TableLike, Value};

use crate::details::{SATURATION, black_and_white, film_names, film_simulation};
use crate::develop::{D_RANGE_PRIORITY, DEVELOPMENT_DYNAMIC_RANGE, priority_strength};
use crate::maker_notes::{Unreadable, has_every_entry, numbers};
use crate::settings::{Listed, get, set};

/// The Fujifilm maker notes' tags for the settings of a recipe. The film simulation and the color
/// setting have theirs in `details`, and some for the dynamic range are in `develop`.
const SHARPNESS: u16 = 0x1001;
const WHITE_BALANCE: u16 = 0x1002;
const COLOR_TEMPERATURE: u16 = 0x1005;
const WHITE_BALANCE_SHIFT: u16 = 0x100a;
const NOISE_REDUCTION: u16 = 0x100e;
const CLARITY: u16 = 0x100f;
const SHADOW: u16 = 0x1040;
const HIGHLIGHT: u16 = 0x1041;
const GRAIN: u16 = 0x1047;
const COLOR_CHROME: u16 = 0x1048;
/// `BWAdjustment` and `BWMagentaGreen`, as exiftool calls them.
const TONING_WARM: u16 = 0x1049;
const TONING_GREEN: u16 = 0x104b;
const GRAIN_SIZE: u16 = 0x104c;
const FX_BLUE: u16 = 0x104e;
const DYNAMIC_RANGE: u16 = 0x1402;

/// A recipe saved in Settings: a name for its settings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Recipe {
    pub name: String,
    pub settings: RecipeSettings,
}

impl Recipe {
    /// The one of `recipes` that a photo with these settings matches: the first that has a name and the
    /// same settings (D-58), or else the first without a name. A setting that only one of the two has
    /// makes them differ.
    pub fn matching<'a>(
        recipes: impl Iterator<Item = &'a Recipe>,
        settings: &RecipeSettings,
    ) -> Option<&'a Recipe> {
        recipes
            .filter(|recipe| recipe.settings == *settings)
            // The first of those that come out the same.
            .min_by_key(|recipe| !recipe.has_name())
    }

    /// Whether it has a name to show. One that was written by hand may have none.
    pub fn has_name(&self) -> bool {
        !self.name.trim().is_empty()
    }
}

impl Listed for Recipe {
    fn read(table: &dyn TableLike, path: &str) -> Result<Recipe, String> {
        let name = get(table, &format!("{path}.name"), "text", Item::as_str)?;
        Ok(Recipe {
            name: name.unwrap_or_default().to_owned(),
            settings: RecipeSettings::from_table(table, path)?,
        })
    }

    fn write(&self, table: &mut dyn TableLike) {
        set(table, "name", self.name.as_str());
        self.settings.write(table);
    }

    fn name(&self) -> &str {
        &self.name
    }

    fn has_values_of(&self, other: &Recipe) -> bool {
        self.settings == other.settings
    }
}

/// The settings of a film recipe. Two photos have the same recipe when these are equal.
///
/// A setting is None when the camera doesn't have it, as an older one has no clarity.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecipeSettings {
    /// The film simulation, by the name `ShotDetails::film_simulation` gives it. None only when it's
    /// missing from settings written by hand, which then match no photo.
    film: Option<&'static str>,
    dynamic_range: Option<DynamicRange>,
    highlight: Option<Steps>,
    shadow: Option<Steps>,
    /// None with a black and white film simulation.
    color: Option<Steps>,
    sharpness: Option<Steps>,
    clarity: Option<Steps>,
    noise_reduction: Option<Steps>,
    grain: Option<Choice>,
    color_chrome: Option<Choice>,
    fx_blue: Option<Choice>,
    white_balance: Option<WhiteBalance>,
    /// How far the white balance is shifted towards red and blue.
    white_balance_shift: Option<[Steps; 2]>,
    /// How far a black and white photo is toned towards warm and green. Below 0, it's towards cool and
    /// magenta. None with a film simulation that the camera doesn't tone. One that it does tone always
    /// has both, and each is 0 when the photo or the saved recipe doesn't say.
    toning: Option<[Steps; 2]>,
}

/// A value the camera lists by name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Choice {
    /// Its name in the settings file.
    key: &'static str,
    /// Its name as the camera shows it.
    text: &'static str,
}

const fn choice(key: &'static str, text: &'static str) -> Choice {
    Choice { key, text }
}

/// The camera has either a dynamic range or D-Range Priority.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DynamicRange {
    /// The camera picks one for each photo.
    Auto,
    Percent(u16),
    /// D-Range Priority, with this strength.
    Priority(Choice),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WhiteBalance {
    /// One of the camera's own.
    Named(Choice),
    Kelvin(u16),
}

/// A setting that goes up and down from 0, in half steps: −3 is −1.5 on the camera.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Steps(i8);

/// Off, weak and strong, by the maker notes' numbers for the color chrome settings.
const STRENGTHS: [(i64, Choice); 3] = [
    (0, choice("off", "Off")),
    (32, choice("weak", "Weak")),
    (64, choice("strong", "Strong")),
];

/// The grain settings. A camera with one grain size has no size in its setting.
const GRAINS: [Choice; 7] = [
    choice("off", "Off"),
    choice("weak", "Weak"),
    choice("weak_small", "Weak, small"),
    choice("weak_large", "Weak, large"),
    choice("strong", "Strong"),
    choice("strong_small", "Strong, small"),
    choice("strong_large", "Strong, large"),
];

/// D-Range Priority with a strength that the camera picks for each photo.
const AUTO_PRIORITY: Choice = choice("priority_auto", "Auto");

/// The strengths of D-Range Priority, by their numbers.
const PRIORITIES: [(i64, Choice); 3] = [
    (1, choice("priority_weak", "Weak")),
    (2, choice("priority_strong", "Strong")),
    (3, choice("priority_plus", "Plus")),
];

/// The number for a white balance given as a color temperature, which has a tag of its own.
const KELVIN: i64 = 0xff0;

/// The color temperature that `number` says, or None when the camera has no such one.
fn kelvin_in(number: i64) -> Option<WhiteBalance> {
    let kelvin = u16::try_from(number).ok()?;
    (2500..=10_000)
        .contains(&kelvin)
        .then_some(WhiteBalance::Kelvin(kelvin))
}

/// The dynamic range that `number` says in percent, or None when the camera has no such one.
fn percent_in(number: i64) -> Option<DynamicRange> {
    let percent = u16::try_from(number).ok()?;
    // HDR goes up to 800.
    [100, 200, 230, 400, 800]
        .contains(&percent)
        .then_some(DynamicRange::Percent(percent))
}

/// The other white balances, by their numbers.
const WHITE_BALANCES: [(i64, Choice); 18] = [
    (0x000, choice("auto", "Auto")),
    (0x001, choice("auto_white", "Auto white priority")),
    (0x002, choice("auto_ambience", "Auto ambience priority")),
    (0x100, choice("daylight", "Daylight")),
    (0x200, choice("shade", "Shade")),
    (0x300, choice("fluorescent_1", "Fluorescent 1")),
    (0x301, choice("fluorescent_2", "Fluorescent 2")),
    (0x302, choice("fluorescent_3", "Fluorescent 3")),
    (0x303, choice("fluorescent_4", "Fluorescent 4")),
    (0x304, choice("fluorescent_5", "Fluorescent 5")),
    (0x400, choice("incandescent", "Incandescent")),
    (0x500, choice("flash", "Flash")),
    (0x600, choice("underwater", "Underwater")),
    (0xf00, choice("custom_1", "Custom 1")),
    (0xf01, choice("custom_2", "Custom 2")),
    (0xf02, choice("custom_3", "Custom 3")),
    (0xf03, choice("custom_4", "Custom 4")),
    (0xf04, choice("custom_5", "Custom 5")),
];

/// The numbers for the settings that go from −4 to +4, in that order.
const COLORS: [i64; 9] = [
    0x4e0, 0x4c0, 0x400, 0x180, 0x000, 0x080, 0x100, 0x0c0, 0x0e0,
];
const SHARPNESSES: [i64; 9] = [0x00, 0x01, 0x02, 0x82, 0x03, 0x84, 0x04, 0x05, 0x06];
const NOISE_REDUCTIONS: [i64; 9] = [
    0x2e0, 0x2c0, 0x200, 0x280, 0x000, 0x180, 0x100, 0x1c0, 0x1e0,
];

impl RecipeSettings {
    /// The settings in Fujifilm maker notes. None for the notes of another camera and for damaged
    /// ones. It's None too when a setting has a value that Cerno doesn't know, since the photo could
    /// then match a recipe it wasn't made with.
    pub(crate) fn from_notes(note: &[u8]) -> Option<RecipeSettings> {
        RecipeSettings::read(note).ok()
    }

    fn read(note: &[u8]) -> Result<RecipeSettings, Unreadable> {
        if !has_every_entry(note) {
            return Err(Unreadable);
        }
        let strength = |tag| read(note, tag, |n| find(&STRENGTHS, n));
        // The camera writes 16 for each step down.
        let tone = |tag| read(note, tag, |n| Steps::new(-n, 16, 4));
        let film = film_simulation(note).ok_or(Unreadable)?;
        let color = match numbers(note, SATURATION)? {
            // The film simulation, in place of the setting.
            Some([n]) if black_and_white(n).is_some() => None,
            Some([n]) => Some(Steps::listed(&COLORS, n).ok_or(Unreadable)?),
            None => None,
        };
        Ok(RecipeSettings {
            film: Some(film),
            dynamic_range: dynamic_range(note)?,
            highlight: tone(HIGHLIGHT)?,
            shadow: tone(SHADOW)?,
            color,
            sharpness: read(note, SHARPNESS, |n| Steps::listed(&SHARPNESSES, n))?,
            clarity: read(note, CLARITY, |n| Steps::new(n, 1000, 5))?,
            noise_reduction: read(note, NOISE_REDUCTION, |n| {
                Steps::listed(&NOISE_REDUCTIONS, n)
            })?,
            grain: grain(note)?,
            color_chrome: strength(COLOR_CHROME)?,
            fx_blue: strength(FX_BLUE)?,
            white_balance: white_balance(note)?,
            white_balance_shift: white_balance_shift(note)?,
            toning: toning(note, film)?,
        })
    }

    /// The film simulation's name, or empty text when there's none.
    pub fn film(&self) -> &'static str {
        self.film.unwrap_or_default()
    }

    /// Each setting after the film simulation, with its label and its value: ("Highlight", "−1"). One
    /// the camera doesn't have is left out.
    pub fn labelled(&self) -> Vec<(&'static str, String)> {
        let toning = (self.toning).map(|[warm, green]| format!("WC{warm} MG{green}"));
        (self.slots().into_iter())
            .chain([("Toning", toning)])
            .filter_map(|(label, value)| Some((label, value?)))
            .collect()
    }

    /// What `labelled` gives, with a place for each setting whether the camera has it or not. D-Range
    /// Priority is in the place of the dynamic range. The toning has no place, since a border leaves it
    /// out (D-59).
    pub(crate) fn slots(&self) -> [(&'static str, Option<String>); 11] {
        let steps = |steps: Option<Steps>| steps.map(|steps| steps.to_string());
        let named = |choice: Option<Choice>| choice.map(|choice| choice.text.to_owned());
        let (range_label, range) = match self.dynamic_range {
            Some(DynamicRange::Priority(choice)) => ("D-Range Priority", named(Some(choice))),
            Some(DynamicRange::Auto) => ("DR", Some("Auto".to_owned())),
            Some(DynamicRange::Percent(percent)) => ("DR", Some(percent.to_string())),
            None => ("DR", None),
        };
        let balance = self.white_balance.map(|balance| match balance {
            WhiteBalance::Named(choice) => choice.text.to_owned(),
            WhiteBalance::Kelvin(kelvin) => format!("{kelvin} K"),
        });
        let shift = (self.white_balance_shift).map(|[red, blue]| format!("R{red} B{blue}"));
        let balance: Vec<String> = balance.into_iter().chain(shift).collect();
        let balance = (!balance.is_empty()).then(|| balance.join(" "));
        [
            (range_label, range),
            ("Highlight", steps(self.highlight)),
            ("Shadow", steps(self.shadow)),
            ("Color", steps(self.color)),
            ("Sharpness", steps(self.sharpness)),
            ("Clarity", steps(self.clarity)),
            ("NR", steps(self.noise_reduction)),
            ("Grain", named(self.grain)),
            ("Color chrome", named(self.color_chrome)),
            ("FX blue", named(self.fx_blue)),
            ("WB", balance),
        ]
    }

    /// The settings that `table` holds, as `write` leaves them. One that isn't there is None. The
    /// error says which value is wrong, by its place after `path`.
    pub(crate) fn from_table(table: &dyn TableLike, path: &str) -> Result<RecipeSettings, String> {
        let at = |key: &str| format!("{path}.{key}");
        // With the limits that the camera's own values have.
        let steps = |key: &str, most: u8, step: f64, want: &str| {
            let want = format!("{want} from -{most} to {most}");
            get(table, &at(key), &want, |item| {
                let steps = number(item)?;
                let fits = steps % step == 0.0 && steps.abs() <= f64::from(most);
                fits.then_some(Steps((steps * 2.0) as i8))
            })
        };
        let whole = |key: &str, most| steps(key, most, 1.0, "a whole number");
        let halves = |key: &str, most| steps(key, most, 0.5, "a whole or half number");
        let named = |key: &str, choices: &[Choice]| {
            get(table, &at(key), &one_of(&keys(choices)), |item| {
                with_key(choices, item)
            })
        };
        let films = film_names();
        let strengths = STRENGTHS.map(|(_, choice)| choice);
        let [weak, strong, plus] = PRIORITIES.map(|(_, choice)| choice);
        let priorities = [AUTO_PRIORITY, weak, strong, plus];
        let ranges = format!(
            "\"auto\", {} or a percentage such as 200",
            listed(&keys(&priorities))
        );
        let balances = WHITE_BALANCES.map(|(_, choice)| choice);
        let shift = [
            whole("white_balance_red", 9)?,
            whole("white_balance_blue", 9)?,
        ];
        let toning = [
            whole("toning_warm", MOST_TONING)?,
            whole("toning_green", MOST_TONING)?,
        ];
        let film = get(table, &at("film_simulation"), &one_of(&films), |item| {
            let name = item.as_str()?;
            films.iter().copied().find(|film| *film == name)
        })?;
        Ok(RecipeSettings {
            film,
            dynamic_range: get(table, &at("dynamic_range"), &ranges, |item| {
                if item.as_str() == Some("auto") {
                    return Some(DynamicRange::Auto);
                }
                let priority = with_key(&priorities, item).map(DynamicRange::Priority);
                priority.or_else(|| percent_in(item.as_integer()?))
            })?,
            highlight: halves("highlight", 4)?,
            shadow: halves("shadow", 4)?,
            color: whole("color", 4)?,
            sharpness: whole("sharpness", 4)?,
            clarity: halves("clarity", 5)?,
            noise_reduction: whole("noise_reduction", 4)?,
            grain: named("grain", &GRAINS)?,
            color_chrome: named("color_chrome", &strengths)?,
            fx_blue: named("fx_blue", &strengths)?,
            white_balance: get(
                table,
                &at("white_balance"),
                &format!("{} or a temperature such as 5200", listed(&keys(&balances))),
                |item| {
                    let balance = with_key(&balances, item).map(WhiteBalance::Named);
                    balance.or_else(|| kelvin_in(item.as_integer()?))
                },
            )?,
            // Written by hand, one may stand alone.
            white_balance_shift: (shift != [None; 2])
                .then(|| shift.map(|steps| steps.unwrap_or(Steps(0)))),
            // A recipe saved before Cerno read the toning has none.
            toning: (film.is_some_and(is_toned))
                .then(|| toning.map(|steps| steps.unwrap_or(Steps(0)))),
        })
    }

    /// The settings as text, for the cache to keep. `from_text` reads them back.
    pub(crate) fn to_text(&self) -> String {
        let mut doc = DocumentMut::new();
        self.write(doc.as_table_mut());
        doc.to_string()
    }

    /// The settings that `to_text` wrote, or None when the text holds a value that Cerno doesn't know.
    pub(crate) fn from_text(text: &str) -> Option<RecipeSettings> {
        let doc: DocumentMut = text.parse().ok()?;
        RecipeSettings::from_table(doc.as_table(), "recipe").ok()
    }

    /// Sets the settings in `table`, and takes out those the camera doesn't have.
    pub(crate) fn write(&self, table: &mut dyn TableLike) {
        let steps = |steps: Option<Steps>| steps.map(Steps::value);
        let named = |choice: Option<Choice>| choice.map(|choice| Value::from(choice.key));
        let whole = |number: u16| Value::from(i64::from(number));
        let range = self.dynamic_range.map(|range| match range {
            DynamicRange::Auto => Value::from("auto"),
            DynamicRange::Percent(percent) => whole(percent),
            DynamicRange::Priority(choice) => Value::from(choice.key),
        });
        let balance = self.white_balance.map(|balance| match balance {
            WhiteBalance::Named(choice) => Value::from(choice.key),
            WhiteBalance::Kelvin(kelvin) => whole(kelvin),
        });
        let shift = self.white_balance_shift;
        for (key, value) in [
            ("film_simulation", self.film.map(Value::from)),
            ("dynamic_range", range),
            ("highlight", steps(self.highlight)),
            ("shadow", steps(self.shadow)),
            ("color", steps(self.color)),
            ("sharpness", steps(self.sharpness)),
            ("clarity", steps(self.clarity)),
            ("noise_reduction", steps(self.noise_reduction)),
            ("grain", named(self.grain)),
            ("color_chrome", named(self.color_chrome)),
            ("fx_blue", named(self.fx_blue)),
            ("white_balance", balance),
            ("white_balance_red", steps(shift.map(|[red, _]| red))),
            ("white_balance_blue", steps(shift.map(|[_, blue]| blue))),
            ("toning_warm", steps(self.toning.map(|[warm, _]| warm))),
            ("toning_green", steps(self.toning.map(|[_, green]| green))),
        ] {
            match value {
                Some(value) => set(table, key, value),
                None => {
                    table.remove(key);
                }
            }
        }
    }
}

/// The film simulation and the other settings on one line, with a dot between them.
impl fmt::Display for RecipeSettings {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let settings = self.labelled().into_iter();
        let settings = settings.map(|(label, value)| format!("{label} {value}"));
        let texts: Vec<_> = (self.film.map(str::to_owned).into_iter())
            .chain(settings)
            .collect();
        f.write_str(&texts.join(" · "))
    }
}

impl Steps {
    /// The steps that `number` stands for in `all`, the camera's numbers from −4 to +4.
    fn listed(all: &[i64; 9], number: i64) -> Option<Steps> {
        let place = all.iter().position(|n| *n == number)?;
        Steps::new(i64::try_from(place).ok()? - 4, 1, 4)
    }

    /// The steps in `number`, where one step is `size`. None when they aren't half or whole steps, or
    /// are more than the `most` that the camera has either way.
    fn new(number: i64, size: i64, most: i64) -> Option<Steps> {
        let half_steps = number * 2 / size;
        let fits = number * 2 % size == 0 && half_steps.abs() <= most * 2;
        fits.then_some(Steps(i8::try_from(half_steps).ok()?))
    }

    /// The steps as the settings file has them: a whole number, or one with a half.
    fn value(self) -> Value {
        match self.0 % 2 {
            0 => Value::from(i64::from(self.0 / 2)),
            _ => Value::from(f64::from(self.0) / 2.0),
        }
    }
}

/// The steps as the camera shows them: "+4", "0" or "−1.5".
impl fmt::Display for Steps {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let sign = match self.0 {
            ..0 => "−",
            0 => "",
            1.. => "+",
        };
        let half_steps = self.0.unsigned_abs();
        let half = if half_steps % 2 == 1 { ".5" } else { "" };
        write!(f, "{sign}{}{half}", half_steps / 2)
    }
}

/// The number under `tag`, as `known` takes it. An error when it's one that `known` has nothing for.
fn read<T>(
    note: &[u8],
    tag: u16,
    known: impl FnOnce(i64) -> Option<T>,
) -> Result<Option<T>, Unreadable> {
    match numbers(note, tag)? {
        Some([number]) => known(number).map(Some).ok_or(Unreadable),
        None => Ok(None),
    }
}

/// What `table` has for `number`.
fn find<T: Copy>(table: &[(i64, T)], number: i64) -> Option<T> {
    let (_, found) = table.iter().find(|(n, _)| *n == number)?;
    Some(*found)
}

/// D-Range Priority when it's on, and otherwise the dynamic range. With it on, the camera leaves out
/// the dynamic range. Either one counts as automatic when it is, whatever the camera picked for the
/// photo.
fn dynamic_range(note: &[u8]) -> Result<Option<DynamicRange>, Unreadable> {
    let priority = read(note, D_RANGE_PRIORITY, |n| match n {
        0 => Some(AUTO_PRIORITY),
        1 => find(&PRIORITIES, priority_strength(note, 1)?.into()),
        _ => None,
    })?;
    if priority.is_some() {
        return Ok(priority.map(DynamicRange::Priority));
    }
    read(note, DYNAMIC_RANGE, |n| match n {
        0 => Some(DynamicRange::Auto),
        1 => {
            let [percent] = numbers(note, DEVELOPMENT_DYNAMIC_RANGE).ok()??;
            percent_in(percent)
        }
        0x100 => Some(DynamicRange::Percent(100)),
        0x200 => Some(DynamicRange::Percent(230)),
        0x201 => Some(DynamicRange::Percent(400)),
        _ => None,
    })
}

fn grain(note: &[u8]) -> Result<Option<Choice>, Unreadable> {
    let Some([roughness]) = numbers(note, GRAIN)? else {
        return Ok(None);
    };
    let size = numbers(note, GRAIN_SIZE)?.map(|[size]| size);
    let [
        off,
        weak,
        weak_small,
        weak_large,
        strong,
        strong_small,
        strong_large,
    ] = GRAINS;
    Ok(Some(match (roughness, size) {
        (0, _) => off,
        (32, None | Some(0)) => weak,
        // An X-HF1 writes the size with the roughness, as 16 or 48 for small grain. Its large grain
        // looks the same as that of a camera with one size.
        (32, Some(16)) | (16, _) => weak_small,
        (32, Some(32)) => weak_large,
        (64, None | Some(0)) => strong,
        (64, Some(16)) | (48, _) => strong_small,
        (64, Some(32)) => strong_large,
        _ => return Err(Unreadable),
    }))
}

fn white_balance(note: &[u8]) -> Result<Option<WhiteBalance>, Unreadable> {
    read(note, WHITE_BALANCE, |n| {
        if n != KELVIN {
            return find(&WHITE_BALANCES, n).map(WhiteBalance::Named);
        }
        let [kelvin] = numbers(note, COLOR_TEMPERATURE).ok()??;
        kelvin_in(kelvin)
    })
}

/// The most steps the camera can shift the white balance by, either way.
const MOST_SHIFT: i64 = 9;

/// The red and blue shift of the white balance. Newer cameras write 20 for each step, and older ones
/// write the steps themselves, which are always fewer than 20.
fn white_balance_shift(note: &[u8]) -> Result<Option<[Steps; 2]>, Unreadable> {
    let Some(shift) = numbers::<2>(note, WHITE_BALANCE_SHIFT)? else {
        return Ok(None);
    };
    let is_steps = shift.iter().all(|by| by.abs() <= MOST_SHIFT);
    let size = if is_steps { 1 } else { 20 };
    let whole = |by: i64| (by % size == 0).then_some(by);
    let steps = |by| Steps::new(whole(by)?, size, MOST_SHIFT);
    match shift.map(steps) {
        [Some(red), Some(blue)] => Ok(Some([red, blue])),
        _ => Err(Unreadable),
    }
}

/// The most steps the camera can tone a photo by, either way.
const MOST_TONING: u8 = 18;

/// Whether the camera tones photos with `film`. Its manual says that it does so with Acros and
/// Monochrome, so not with Sepia.
fn is_toned(film: &str) -> bool {
    film.starts_with("Acros") || film.starts_with("Monochrome")
}

/// The toning towards warm and green of a photo with `film`. An older camera has only the first, or
/// neither.
fn toning(note: &[u8], film: &str) -> Result<Option<[Steps; 2]>, Unreadable> {
    if !is_toned(film) {
        return Ok(None);
    }
    let steps = |tag| {
        let steps = read(note, tag, |n| {
            // The camera calls the byte unsigned and writes −18 as 238. Exiftool reads it as signed too.
            let n = u8::try_from(n).map_or(n, |byte| byte.cast_signed().into());
            Steps::new(n, 1, MOST_TONING.into())
        })?;
        Ok(steps.unwrap_or(Steps(0)))
    };
    Ok(Some([steps(TONING_WARM)?, steps(TONING_GREEN)?]))
}

/// The number in `item`, with a fraction or without.
fn number(item: &Item) -> Option<f64> {
    let whole = item.as_integer().and_then(|n| i32::try_from(n).ok());
    whole.map(f64::from).or(item.as_float())
}

/// The one of `choices` whose key `item` holds.
fn with_key(choices: &[Choice], item: &Item) -> Option<Choice> {
    let key = item.as_str()?;
    choices.iter().copied().find(|choice| choice.key == key)
}

/// Says that a value should be one of `names`.
fn one_of(names: &[&str]) -> String {
    match names.split_last() {
        Some((last, others)) if !others.is_empty() => format!("{} or \"{last}\"", listed(others)),
        _ => listed(names),
    }
}

/// `names` in quotes, with commas between them.
fn listed(names: &[&str]) -> String {
    let quoted: Vec<String> = names.iter().map(|name| format!("\"{name}\"")).collect();
    quoted.join(", ")
}

/// The keys of `choices`, which the settings file has them by.
fn keys(choices: &[Choice]) -> Vec<&'static str> {
    choices.iter().map(|choice| choice.key).collect()
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::details::FILM_MODE;
    use crate::details::tests::samples;
    use crate::develop::{D_RANGE_PRIORITY_AUTO, D_RANGE_PRIORITY_FIXED};
    use crate::maker_notes::tests::notes_with;
    use crate::preview::tests::{jpeg_with_maker_notes, photo, solid_jpeg};

    /// One tag of the maker notes: its number, its type and its values.
    pub(crate) type Setting<'a> = (u16, u16, &'a [i32]);

    /// The settings of the sample photos, as an X100VI writes them.
    pub(crate) const X100VI: [Setting<'static>; 16] = [
        (SHARPNESS, 3, &[3]),
        (WHITE_BALANCE, 3, &[0]),
        (SATURATION, 3, &[0xe0]),
        (WHITE_BALANCE_SHIFT, 9, &[20, -40]),
        (NOISE_REDUCTION, 3, &[0x1e0]),
        (CLARITY, 9, &[0]),
        (SHADOW, 9, &[0]),
        (HIGHLIGHT, 9, &[16]),
        (GRAIN, 9, &[0]),
        (COLOR_CHROME, 9, &[64]),
        (SMOOTH_SKIN, 4, &[0]),
        (GRAIN_SIZE, 3, &[0]),
        (FX_BLUE, 9, &[64]),
        (FILM_MODE, 3, &[0x600]),
        (DYNAMIC_RANGE, 3, &[0]),
        (AUTO_DYNAMIC_RANGE, 3, &[200]),
    ];

    /// Two tags that aren't settings of a recipe: Smooth Skin (D-69), and what the camera picked for
    /// one photo with the dynamic range on Auto.
    const SMOOTH_SKIN: u16 = 0x104a;
    const AUTO_DYNAMIC_RANGE: u16 = 0x140b;

    /// Fujifilm maker notes with the settings of `X100VI`, those in `changed` in their place or added,
    /// and without the tags in `left_out`.
    pub(crate) fn notes(changed: &[Setting], left_out: &[u16]) -> Vec<u8> {
        let is_changed = |tag| changed.iter().any(|(other, ..)| *other == tag);
        let kept = (X100VI.iter()).filter(|(tag, ..)| !is_changed(*tag) && !left_out.contains(tag));
        let bytes = |(tag, kind, values): &Setting| {
            let bytes: Vec<u8> = match kind {
                1 | 6 => values.iter().map(|v| *v as u8).collect(),
                3 => (values.iter())
                    .flat_map(|v| (*v as u16).to_le_bytes())
                    .collect(),
                _ => values.iter().flat_map(|v| v.to_le_bytes()).collect(),
            };
            (*tag, *kind, values.len() as u32, bytes)
        };
        let entries: Vec<_> = kept.chain(changed).map(bytes).collect();
        let entries: Vec<_> = (entries.iter())
            .map(|(tag, kind, count, bytes)| (*tag, *kind, *count, bytes.as_slice()))
            .collect();
        notes_with(&entries, &[])
    }

    fn settings(changed: &[Setting], left_out: &[u16]) -> Option<RecipeSettings> {
        RecipeSettings::from_notes(&notes(changed, left_out))
    }

    /// What the settings with these changes say of `label`, or None when they leave it out.
    fn value(changed: &[Setting], left_out: &[u16], label: &str) -> Option<String> {
        let settings = settings(changed, left_out).unwrap_or_else(|| panic!("{changed:?}"));
        let mut labelled = settings.labelled().into_iter();
        labelled.find(|(l, _)| *l == label).map(|(_, value)| value)
    }

    #[test]
    fn a_recipe_reads_as_the_camera_shows_it() {
        assert_eq!(
            settings(&[], &[]).unwrap().to_string(),
            "Classic Chrome · DR Auto · Highlight −1 · Shadow 0 · Color +4 · Sharpness 0 · \
             Clarity 0 · NR +4 · Grain Off · Color chrome Strong · FX blue Strong · WB Auto R+1 B−2"
        );
        assert_eq!(settings(&[], &[]).unwrap().film(), "Classic Chrome");
    }

    #[test]
    fn the_settings_from_minus_4_to_4_read_every_step() {
        let color = [
            0x4e0, 0x4c0, 0x400, 0x180, 0x000, 0x080, 0x100, 0x0c0, 0x0e0,
        ];
        let sharpness = [0x00, 0x01, 0x02, 0x82, 0x03, 0x84, 0x04, 0x05, 0x06];
        let noise_reduction = [
            0x2e0, 0x2c0, 0x200, 0x280, 0x000, 0x180, 0x100, 0x1c0, 0x1e0,
        ];
        for (label, tag, written) in [
            ("Color", SATURATION, color),
            ("Sharpness", SHARPNESS, sharpness),
            ("NR", NOISE_REDUCTION, noise_reduction),
        ] {
            let read = written.map(|n| value(&[(tag, 3, &[n])], &[], label).unwrap());
            let steps = ["−4", "−3", "−2", "−1", "0", "+1", "+2", "+3", "+4"];
            assert_eq!(read, steps, "{label}");
        }
    }

    #[test]
    fn the_other_settings_read_what_the_camera_writes() {
        for (label, tag, kind, written, expected) in [
            ("Highlight", HIGHLIGHT, 9, -64, "+4"),
            ("Highlight", HIGHLIGHT, 9, 8, "−0.5"),
            ("Shadow", SHADOW, 9, -24, "+1.5"),
            ("Shadow", SHADOW, 9, 32, "−2"),
            ("Clarity", CLARITY, 9, -5000, "−5"),
            ("Clarity", CLARITY, 9, 1000, "+1"),
            ("Color chrome", COLOR_CHROME, 9, 32, "Weak"),
            ("FX blue", FX_BLUE, 9, 0, "Off"),
            ("WB", WHITE_BALANCE, 3, 1, "Auto white priority R+1 B−2"),
            ("WB", WHITE_BALANCE, 3, 0x200, "Shade R+1 B−2"),
            ("WB", WHITE_BALANCE, 3, 0x302, "Fluorescent 3 R+1 B−2"),
            ("DR", DYNAMIC_RANGE, 3, 0x100, "100"),
            ("DR", DYNAMIC_RANGE, 3, 0x200, "230"),
            ("DR", DYNAMIC_RANGE, 3, 0x201, "400"),
        ] {
            let read = value(&[(tag, kind, &[written])], &[], label);
            assert_eq!(read.as_deref(), Some(expected), "{label} {written}");
        }
    }

    #[test]
    fn the_white_balance_shift_reads_in_twentieths_and_in_whole_steps() {
        for (shift, expected) in [
            ([0, 0], "Auto R0 B0"),
            ([180, -180], "Auto R+9 B−9"),
            ([0, 20], "Auto R0 B+1"),
            ([-9, 3], "Auto R−9 B+3"),
        ] {
            let read = value(&[(WHITE_BALANCE_SHIFT, 9, &shift)], &[], "WB");
            assert_eq!(read.as_deref(), Some(expected), "{shift:?}");
        }
    }

    #[test]
    fn grain_reads_with_its_size_and_without() {
        let grain = |roughness: &[i32], size: &[i32]| {
            let size = (!size.is_empty()).then_some((GRAIN_SIZE, 3, size));
            let changed: Vec<_> = [(GRAIN, 9, roughness)].into_iter().chain(size).collect();
            let left_out: &[u16] = if size.is_none() { &[GRAIN_SIZE] } else { &[] };
            value(&changed, left_out, "Grain").unwrap()
        };
        assert_eq!(grain(&[0], &[32]), "Off");
        assert_eq!(grain(&[32], &[16]), "Weak, small");
        assert_eq!(grain(&[32], &[32]), "Weak, large");
        assert_eq!(grain(&[64], &[16]), "Strong, small");
        assert_eq!(grain(&[64], &[32]), "Strong, large");
        assert_eq!(grain(&[32], &[]), "Weak");
        assert_eq!(grain(&[64], &[]), "Strong");
        assert_eq!(grain(&[16], &[]), "Weak, small");
        assert_eq!(grain(&[48], &[]), "Strong, small");
    }

    #[test]
    fn a_dynamic_range_and_a_temperature_that_were_picked_read_as_numbers() {
        let range = [
            (DYNAMIC_RANGE, 3, &[1][..]),
            (DEVELOPMENT_DYNAMIC_RANGE, 3, &[400]),
        ];
        assert_eq!(value(&range, &[], "DR").unwrap(), "400");
        let kelvin = [
            (WHITE_BALANCE, 3, &[0xff0][..]),
            (COLOR_TEMPERATURE, 3, &[5200]),
        ];
        assert_eq!(value(&kelvin, &[], "WB").unwrap(), "5200 K R+1 B−2");
        // Two temperatures are two recipes.
        let warmer = [
            (WHITE_BALANCE, 3, &[0xff0][..]),
            (COLOR_TEMPERATURE, 3, &[6500]),
        ];
        assert_ne!(settings(&kelvin, &[]), settings(&warmer, &[]));
        // Neither is a number the camera has.
        assert_eq!(
            settings(&[range[0], (DEVELOPMENT_DYNAMIC_RANGE, 3, &[12345])], &[]),
            None
        );
        assert_eq!(
            settings(&[kelvin[0], (COLOR_TEMPERATURE, 3, &[0])], &[]),
            None
        );
        // Without its number, neither says what it is.
        assert_eq!(settings(&range[..1], &[]), None);
        assert_eq!(settings(&kelvin[..1], &[]), None);
    }

    #[test]
    fn d_range_priority_counts_and_shows_in_place_of_the_dynamic_range() {
        let priority = |changed: &[Setting]| {
            let settings = settings(changed, &[DYNAMIC_RANGE]).unwrap();
            assert!(settings.labelled().iter().all(|(label, _)| *label != "DR"));
            settings
        };
        let said = |settings: &RecipeSettings| settings.labelled()[0].clone();
        const ON: Setting = (D_RANGE_PRIORITY, 3, &[1]);
        // As the X100VI writes it.
        let strong = priority(&[ON, (D_RANGE_PRIORITY_FIXED, 3, &[2])]);
        assert_eq!(said(&strong), ("D-Range Priority", "Strong".to_owned()));
        // In the tag that another camera may have it in.
        assert_eq!(strong, priority(&[ON, (D_RANGE_PRIORITY_AUTO, 3, &[2])]));
        // The strength for Auto isn't in use.
        let both = [
            (D_RANGE_PRIORITY_FIXED, 3, &[1][..]),
            (D_RANGE_PRIORITY_AUTO, 3, &[2]),
        ];
        let weak = priority(&[ON, both[0], both[1]]);
        assert_eq!(said(&weak), ("D-Range Priority", "Weak".to_owned()));
        let auto = [&[1], &[2]].map(|picked| {
            priority(&[
                (D_RANGE_PRIORITY, 3, &[0]),
                (D_RANGE_PRIORITY_AUTO, 3, picked),
            ])
        });
        assert_eq!(said(&auto[0]), ("D-Range Priority", "Auto".to_owned()));
        // The strength is the camera's pick for one photo, so it isn't a setting.
        assert_eq!(auto[0], auto[1]);
        for other in [&weak, &auto[0], &settings(&[], &[]).unwrap()] {
            assert_ne!(&strong, other);
        }
    }

    #[test]
    fn what_isnt_a_setting_of_a_recipe_doesnt_count() {
        let settings = |changed| settings(changed, &[]).unwrap();
        assert_eq!(settings(&[(SMOOTH_SKIN, 4, &[64])]), settings(&[]));
        assert_eq!(settings(&[(AUTO_DYNAMIC_RANGE, 3, &[400])]), settings(&[]));
    }

    #[test]
    fn a_black_and_white_film_has_no_color_setting() {
        let acros = settings(&[(SATURATION, 3, &[0x501])], &[FILM_MODE]).unwrap();
        assert_eq!(acros.film(), "Acros+R");
        assert!(acros.labelled().iter().all(|(label, _)| *label != "Color"));
    }

    /// Acros with a yellow filter, toned by `warm` and `green` as the maker notes have them.
    fn acros(kind: u16, warm: i32, green: i32) -> Option<RecipeSettings> {
        let toning = [
            (TONING_WARM, kind, &[warm][..]),
            (TONING_GREEN, kind, &[green]),
        ];
        settings(&[ACROS, toning[0], toning[1]], &[FILM_MODE])
    }

    const ACROS: Setting = (SATURATION, 3, &[0x502]);

    #[test]
    fn a_black_and_white_photo_reads_every_step_of_its_toning() {
        // The camera writes an unsigned byte, and exiftool a signed one.
        for kind in [1, 6] {
            for step in -18..=18 {
                let toned = acros(kind, step, -step).unwrap();
                let said = match step {
                    0 => "WC0 MG0".to_owned(),
                    _ => format!("WC{step:+} MG{:+}", -step).replace('-', "−"),
                };
                assert_eq!(toned.labelled().last(), Some(&("Toning", said)));
            }
            for (warm, green) in [(19, 0), (0, -19), (127, 0), (0, -128)] {
                assert_eq!(acros(kind, warm, green), None, "{warm} {green}");
            }
        }
        // 238 is −18.
        assert_eq!(acros(1, 238, 0), acros(1, -18, 0));
    }

    #[test]
    fn two_photos_apart_in_one_toning_have_two_recipes() {
        let plain = acros(1, 0, 0);
        for (warm, green) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
            assert_ne!(acros(1, warm, green), plain, "{warm} {green}");
        }
        assert_ne!(acros(1, 3, 0), acros(1, 0, 3));
        // An older camera has no tag for one of them, or for either.
        let warm = settings(&[ACROS, (TONING_WARM, 1, &[3])], &[FILM_MODE]);
        assert_eq!(warm, acros(1, 3, 0));
        assert_eq!(settings(&[ACROS], &[FILM_MODE]), plain);
    }

    #[test]
    fn toning_counts_only_for_the_films_the_camera_tones() {
        let toned = [(TONING_WARM, 1, &[3][..]), (TONING_GREEN, 1, &[99])];
        assert_eq!(settings(&toned, &[]), settings(&[], &[]));
        const SEPIA: Setting = (SATURATION, 3, &[0x310]);
        let sepia = settings(&[SEPIA, toned[0], toned[1]], &[FILM_MODE]);
        assert_eq!(sepia, settings(&[SEPIA], &[FILM_MODE]));
        assert!(
            sepia
                .unwrap()
                .labelled()
                .iter()
                .all(|(l, _)| *l != "Toning")
        );
        // The same holds for a recipe that was written by hand.
        let from_text = |text: &str| RecipeSettings::from_text(text).unwrap();
        for film in ["", "film_simulation = \"Velvia\"\n"] {
            let toned = format!("{film}toning_warm = 3\n");
            assert_eq!(from_text(&toned), from_text(film));
        }
    }

    #[test]
    fn a_recipe_saved_without_its_toning_has_none() {
        let plain = settings(&[ACROS], &[FILM_MODE]).unwrap();
        let text = plain.to_text();
        assert!(
            text.ends_with("toning_warm = 0\ntoning_green = 0\n"),
            "{text}"
        );
        let (before, _) = text.split_once("toning_warm").unwrap();
        assert_eq!(RecipeSettings::from_text(before), Some(plain));
        let half = format!("{before}toning_green = -2\n");
        assert_eq!(RecipeSettings::from_text(&half), acros(1, 0, -2));
    }

    #[test]
    fn a_border_has_no_place_for_the_toning() {
        let toned = acros(1, 3, -2).unwrap();
        assert!(toned.to_string().ends_with(" · Toning WC+3 MG−2"));
        assert!(toned.slots().iter().all(|(label, _)| *label != "Toning"));
    }

    #[test]
    fn a_camera_without_a_setting_has_a_recipe_without_it() {
        let older = settings(&[], &[CLARITY, GRAIN_SIZE, FX_BLUE]).unwrap();
        let labels: Vec<_> = older.labelled().iter().map(|(label, _)| *label).collect();
        assert!(
            !labels.contains(&"Clarity") && !labels.contains(&"FX blue"),
            "{labels:?}"
        );
        assert_ne!(Some(older), settings(&[], &[]));
        assert_eq!(value(&[], &[WHITE_BALANCE_SHIFT], "WB").unwrap(), "Auto");
        assert_eq!(value(&[], &[WHITE_BALANCE], "WB").unwrap(), "R+1 B−2");
        assert_eq!(
            value(&[], &[WHITE_BALANCE, WHITE_BALANCE_SHIFT], "WB"),
            None
        );
        let no_dynamic_range = settings(&[], &[DYNAMIC_RANGE]).unwrap();
        assert_eq!(no_dynamic_range.labelled()[0].0, "Highlight");
    }

    #[test]
    fn a_value_cerno_doesnt_know_gives_no_recipe() {
        let unknown: [Setting; 17] = [
            (FILM_MODE, 3, &[0xfff0]),
            (SATURATION, 3, &[0x200]),
            (SHARPNESS, 3, &[0x8000]),
            (NOISE_REDUCTION, 3, &[7]),
            (CLARITY, 9, &[250]),
            (HIGHLIGHT, 9, &[3]),
            (SHADOW, 9, &[-72]),
            (HIGHLIGHT, 9, &[-800]),
            (CLARITY, 9, &[6000]),
            (GRAIN, 9, &[33]),
            (COLOR_CHROME, 9, &[1]),
            (FX_BLUE, 9, &[1]),
            (WHITE_BALANCE, 3, &[0xfe0]),
            (WHITE_BALANCE_SHIFT, 9, &[20, 30]),
            (WHITE_BALANCE_SHIFT, 9, &[200, 0]),
            (DYNAMIC_RANGE, 3, &[0x8000]),
            (D_RANGE_PRIORITY, 3, &[1]),
        ];
        for setting in unknown {
            assert_eq!(settings(&[setting], &[]), None, "{setting:?}");
        }
        let wrong_type = notes(&[(CLARITY, 9, &[0, 0])], &[]);
        assert_eq!(RecipeSettings::from_notes(&wrong_type), None);
    }

    #[test]
    fn damaged_notes_give_no_recipe_and_never_a_panic() {
        assert_eq!(RecipeSettings::from_notes(b"NIKON\0\0\0\x02\x10"), None);
        assert_eq!(RecipeSettings::from_notes(b""), None);
        let whole = notes(&[], &[]);
        for end in 0..whole.len() {
            assert_eq!(
                RecipeSettings::from_notes(&whole[..end]),
                None,
                "{end} bytes"
            );
        }
        // The last entry isn't one of the recipe's, and nothing is kept past the entries.
        let whole = notes(&[], &[WHITE_BALANCE_SHIFT]);
        assert!(RecipeSettings::from_notes(&whole).is_some());
        let last_entry = whole.len() - 4;
        assert_eq!(RecipeSettings::from_notes(&whole[..last_entry - 1]), None);
        // Any one byte changed gives a recipe or none.
        let whole = notes(&[], &[]);
        for at in 0..whole.len() {
            for byte in [0, 1, 0x7f, 0x80, 0xff] {
                let mut notes = whole.clone();
                notes[at] = byte;
                if let Some(settings) = RecipeSettings::from_notes(&notes) {
                    let _ = settings.to_string();
                }
            }
        }
    }

    #[test]
    fn settings_come_back_from_the_text_they_are_kept_as() {
        let priority = [
            (D_RANGE_PRIORITY, 3, &[1][..]),
            (D_RANGE_PRIORITY_FIXED, 3, &[1]),
        ];
        let kelvin = [
            (WHITE_BALANCE, 3, &[0xff0][..]),
            (COLOR_TEMPERATURE, 3, &[5200]),
        ];
        let halves = [(HIGHLIGHT, 9, &[24][..]), (SHADOW, 9, &[-8])];
        let range = [
            (DYNAMIC_RANGE, 3, &[1][..]),
            (DEVELOPMENT_DYNAMIC_RANGE, 3, &[200]),
        ];
        let grain = [(GRAIN, 9, &[64][..]), (GRAIN_SIZE, 3, &[32])];
        let toning = [ACROS, (TONING_WARM, 1, &[18]), (TONING_GREEN, 1, &[238])];
        for (changed, left_out) in [
            (&[][..], &[][..]),
            (&[], &[CLARITY, WHITE_BALANCE_SHIFT]),
            (&priority, &[DYNAMIC_RANGE]),
            (&kelvin, &[]),
            (&halves, &[]),
            (&range, &[]),
            (&grain, &[]),
            (&toning, &[FILM_MODE]),
        ] {
            let settings = settings(changed, left_out).unwrap();
            let mut doc = DocumentMut::new();
            // A setting the camera doesn't have goes, when the table had one.
            doc["clarity"] = toml_edit::value(3);
            settings.write(doc.as_table_mut());
            let read = RecipeSettings::from_text(&doc.to_string());
            assert_eq!(read, Some(settings), "{doc}");
        }
        let mut doc = DocumentMut::new();
        settings(&halves, &[]).unwrap().write(doc.as_table_mut());
        assert_eq!(
            doc.to_string(),
            r#"film_simulation = "Classic Chrome"
dynamic_range = "auto"
highlight = -1.5
shadow = 0.5
color = 4
sharpness = 0
clarity = 0
noise_reduction = 4
grain = "off"
color_chrome = "strong"
fx_blue = "strong"
white_balance = "auto"
white_balance_red = 1
white_balance_blue = -2
"#
        );
    }

    #[test]
    fn a_blank_name_is_no_name() {
        for (name, has_name) in [("", false), ("  ", false), ("Street", true)] {
            let settings = settings(&[], &[]).unwrap();
            let name = name.to_owned();
            assert_eq!(Recipe { name, settings }.has_name(), has_name);
        }
    }

    #[test]
    fn a_wrong_value_in_the_text_says_what_it_should_be() {
        for (text, expected) in [
            (
                "film_simulation = \"Classic Negative\"",
                "r.film_simulation should be \"Provia\", \"Astia\", \"Velvia\", \"Pro Neg. Std\", \
                 \"Pro Neg. Hi\", \"Classic Chrome\", \"Eterna\", \"Classic Neg.\", \
                 \"Eterna Bleach Bypass\", \"Nostalgic Neg.\", \"Reala Ace\", \"Monochrome\", \
                 \"Monochrome+R\", \"Monochrome+Ye\", \"Monochrome+G\", \"Sepia\", \"Acros\", \
                 \"Acros+R\", \"Acros+Ye\" or \"Acros+G\"",
            ),
            (
                "highlight = 0.25",
                "r.highlight should be a whole or half number from -4 to 4",
            ),
            (
                "shadow = nan",
                "r.shadow should be a whole or half number from -4 to 4",
            ),
            (
                "color = \"high\"",
                "r.color should be a whole number from -4 to 4",
            ),
            (
                "clarity = 1000",
                "r.clarity should be a whole or half number from -5 to 5",
            ),
            (
                "sharpness = 0.5",
                "r.sharpness should be a whole number from -4 to 4",
            ),
            (
                "highlight = -4.5",
                "r.highlight should be a whole or half number from -4 to 4",
            ),
            (
                "white_balance_red = 10",
                "r.white_balance_red should be a whole number from -9 to 9",
            ),
            (
                "toning_warm = 19",
                "r.toning_warm should be a whole number from -18 to 18",
            ),
            (
                "toning_green = 0.5",
                "r.toning_green should be a whole number from -18 to 18",
            ),
            (
                "fx_blue = \"on\"",
                "r.fx_blue should be \"off\", \"weak\" or \"strong\"",
            ),
            (
                "dynamic_range = 150",
                "r.dynamic_range should be \"auto\", \"priority_auto\", \"priority_weak\", \
                 \"priority_strong\", \"priority_plus\" or a percentage such as 200",
            ),
            (
                "white_balance = 100",
                "r.white_balance should be \"auto\", \"auto_white\", \"auto_ambience\", \"daylight\", \"shade\", \"fluorescent_1\", \"fluorescent_2\", \"fluorescent_3\", \"fluorescent_4\", \"fluorescent_5\", \"incandescent\", \"flash\", \"underwater\", \"custom_1\", \"custom_2\", \"custom_3\", \"custom_4\", \"custom_5\" or a temperature such as 5200",
            ),
        ] {
            let doc: DocumentMut = text.parse().unwrap();
            let read = RecipeSettings::from_table(doc.as_table(), "r");
            assert_eq!(read, Err(expected.to_owned()), "{text}");
        }
    }

    /// Compares the settings with exiftool's, on the sample files. Run with `cargo test -- --ignored`.
    #[test]
    #[ignore]
    fn the_sample_recipes_match_exiftool() {
        for photo in samples() {
            // Each file on its own, so the RAF's maker notes are compared too.
            for file in photo.jpg().into_iter().chain(photo.raf()) {
                let name = file.display();
                let photo = &crate::pair([file.to_path_buf()])[0];
                let ours = crate::shot_details(photo).unwrap().recipe;
                let ours = ours.unwrap_or_else(|| panic!("{name} has no recipe"));
                assert_eq!(as_exiftool(&ours), exiftools(file), "{name}");
            }
        }
    }

    /// Compares toned photos too, which the sample files may not have. These JPEGs are made here, with
    /// maker notes as an X100VI writes them.
    #[test]
    #[ignore]
    fn the_toning_of_made_photos_matches_exiftool() {
        let tmp = tempfile::tempdir().unwrap();
        for (film, warm, green) in [
            (0x300, 18, -18),
            (0x301, -18, 18),
            (0x500, 1, -1),
            (0x502, 0, 0),
            (0x503, -7, 12),
        ] {
            let film = [film];
            let toned = [
                (SATURATION, 3, &film[..]),
                (TONING_WARM, 1, &[warm]),
                (TONING_GREEN, 1, &[green]),
            ];
            let notes = notes(&toned, &[FILM_MODE]);
            let jpeg = jpeg_with_maker_notes(&solid_jpeg(64, 48, [90; 3]), notes);
            let photo = photo(tmp.path(), &[("a.jpg", jpeg)]);
            let ours = crate::shot_details(&photo).unwrap().recipe.unwrap();
            assert_eq!(as_exiftool(&ours), exiftools(photo.jpg().unwrap()));
        }
    }

    /// The settings after the film simulation, with the minus sign that exiftool has.
    fn as_exiftool(settings: &RecipeSettings) -> Vec<(&'static str, String)> {
        (settings.labelled().into_iter())
            .map(|(label, value)| (label, value.replace('−', "-")))
            .collect()
    }

    /// The settings of the photo at `file` after its film simulation, as exiftool reads them. The
    /// film simulation is compared with the other shot details, in `details`.
    fn exiftools(file: &std::path::Path) -> Vec<(&'static str, String)> {
        let output = std::process::Command::new("exiftool")
            // With -a, since the EXIF has a Sharpness of its own that would hide this one.
            .args(["-a", "-s2", "-FujiFilm:all"])
            .arg(file)
            .output()
            .expect("exiftool is installed");
        let output = String::from_utf8(output.stdout).unwrap();
        // The first line for a tag, and None for one the camera didn't write.
        let tag = |tag: &str| {
            let mut lines = output.lines().filter_map(|line| line.split_once(": "));
            lines.find(|(name, _)| *name == tag).map(|(_, value)| value)
        };
        // Such as "-1 (medium soft)".
        let steps = |name| tag(name).map(|value| value.split(' ').next().unwrap().to_owned());
        let named = |name| tag(name).map(str::to_owned);
        let color = steps("Saturation").filter(|steps| steps.parse::<i8>().is_ok());
        let range = match (tag("DRangePriority"), tag("DynamicRangeSetting")) {
            (Some("Auto"), _) => ("D-Range Priority", named("DRangePriority")),
            (Some(_), _) => {
                let fixed = named("DRangePriorityFixed");
                ("D-Range Priority", fixed.or(named("DRangePriorityAuto")))
            }
            (None, Some("Manual")) => ("DR", named("DevelopmentDynamicRange")),
            (None, _) => ("DR", named("DynamicRangeSetting")),
        };
        let grain = named("GrainEffectRoughness").map(|roughness| {
            match named("GrainEffectSize").filter(|size| size != "Off") {
                Some(size) => format!("{roughness}, {}", size.to_lowercase()),
                None => roughness,
            }
        });
        let balance = tag("WhiteBalance").map(|balance| {
            let balance = match balance {
                "Auto (white priority)" => "Auto white priority".to_owned(),
                "Auto (ambiance priority)" => "Auto ambience priority".to_owned(),
                "Cloudy" => "Shade".to_owned(),
                "Kelvin" => format!("{} K", tag("ColorTemperature").unwrap()),
                other => other.to_owned(),
            };
            // Such as "Red +20, Blue -40".
            let shift = tag("WhiteBalanceFineTune").unwrap();
            let shift = shift
                .split([' ', ','])
                .filter_map(|n| n.parse::<i32>().ok());
            let shift: Vec<i32> = shift.map(|by| by / 20).collect();
            let sign = |by: i32| {
                if by == 0 {
                    "0".to_owned()
                } else {
                    format!("{by:+}")
                }
            };
            format!("{balance} R{} B{}", sign(shift[0]), sign(shift[1]))
        });
        // Such as "None (B&W)", "B&W Red Filter" or "Acros Yellow Filter".
        let film = tag("Saturation").unwrap_or_default();
        let is_toned = film != "B&W Sepia" && (film.contains("B&W") || film.starts_with("Acros"));
        let toning = is_toned.then(|| {
            let by = |name| tag(name).unwrap_or("0");
            format!("WC{} MG{}", by("BWAdjustment"), by("BWMagentaGreen"))
        });
        [
            range,
            ("Highlight", steps("HighlightTone")),
            ("Shadow", steps("ShadowTone")),
            ("Color", color),
            ("Sharpness", steps("Sharpness")),
            ("Clarity", steps("Clarity")),
            ("NR", steps("NoiseReduction")),
            ("Grain", grain),
            ("Color chrome", named("ColorChromeEffect")),
            ("FX blue", named("ColorChromeFXBlue")),
            ("WB", balance),
            ("Toning", toning),
        ]
        .into_iter()
        .filter_map(|(label, value)| Some((label, value?)))
        .collect()
    }
}
