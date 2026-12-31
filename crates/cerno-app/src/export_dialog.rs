//! The Export dialog: which photos to export, at what size, where to and under what names (D-44 to
//! D-52). Export starts the export in the background, and the dialog closes.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::thread;
use std::time::SystemTime;

use cerno_core::border::WordChoices;
use cerno_core::export::{self, Export, FullSize, OutputFolder};
use cerno_core::names::{NameOf, Named, Names, Pattern, date_of, file_name, name_all, repeats};
use cerno_core::settings::{export_folder_shape, name_parts};
use cerno_core::{
    Border, ExportFolder, Format, MetadataChoices, NamePart, NameTag, Preset, SavedCrop, Scanned,
    Settings,
};

use eframe::egui;

use crate::details::Details;
use crate::dialog;
use crate::export_run::{
    ExportRun, IfExists, Job, MOST_NUMBERS, Order, Outcome, Protected, folder_text,
};
use crate::list::{self, Row};
use crate::look;
use crate::marks::{Marks, Unreadable};
use crate::run::count;
use crate::selection::Selection;
use crate::settings_dialog::export::{FOLDER, PATTERN, folder_advice, pattern_advice};
use crate::settings_dialog::metadata::line_name;
use crate::settings_dialog::presets::{preset_advice, typed_numbers, typed_preset};
use crate::show::{Filter, Show};

/// The most bytes a file name can have on most disks.
const MOST_NAME_BYTES: usize = 255;

/// How much of a file name a problem shows.
const SHOWN_CHARS: usize = 40;

/// What `{preset}` and the summary call a size typed in the dialog.
const CUSTOM: &str = "Custom";

/// What the dialog needs from the window.
pub struct Window<'a> {
    /// The photo the window is on.
    pub current: Option<&'a Row>,
    /// Every photo in view, and the filter.
    pub show: &'a Show,
    pub selection: &'a Selection,
    pub marks: &'a Marks,
    pub details: &'a Details,
    pub settings: &'a Settings,
    /// What to say while the scan may still find photos. None once it can't.
    pub looking: Option<&'static str>,
    pub scanned: &'a Scanned,
    /// The open folder.
    pub root: &'a Path,
    /// The export folder set in Settings, which the folder's view leaves out (D-31).
    pub export_folder: &'a ExportFolder,
}

/// Which photos the export takes (D-44).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Which {
    /// The photo the window was on, by its key.
    This(PathBuf),
    Selected,
    /// The photos in view that a filter would show.
    Group(Filter),
    /// Every photo in view.
    All,
}

impl Window<'_> {
    /// The photos in view that can be exported, which leaves out the view-only files (D-180).
    fn in_view(&self) -> impl Iterator<Item = &Row> {
        (self.show.photos().iter()).filter(|row| row.photo.can_be_exported())
    }

    /// The current photo's format, when it's one that can only be looked at (D-180).
    fn view_only(&self) -> Option<Format> {
        self.current?.photo.view_only().map(|(format, _)| format)
    }

    /// The choices of photos, in order, each with what the dialog calls it. A group or a selection with
    /// no photos isn't offered.
    pub fn photo_choices(&self) -> Vec<(Which, String)> {
        let mut choices = Vec::new();
        if let Some(row) = self.current.filter(|row| row.photo.can_be_exported()) {
            let this = Which::This(row.key.clone());
            choices.push((this, format!("This photo ({})", row.name)));
        }
        let selected = self.photos(&Which::Selected).len();
        if selected > 0 {
            choices.push((Which::Selected, format!("Selected photos ({selected})")));
        }
        for choice in self.show.choices() {
            let count = match &choice.filter {
                // Only this one can have view-only files, since they can't be marked.
                Filter::Unmarked => self.photos(&Which::Group(Filter::Unmarked)).len(),
                _ => choice.count,
            };
            let name = match &choice.filter {
                _ if count == 0 => continue,
                Filter::All => continue,
                Filter::Unmarked => "Unmarked photos".to_owned(),
                Filter::Delete => "Photos marked for delete".to_owned(),
                Filter::Target(_) => format!("Photos marked for {}", choice.label()),
            };
            let label = format!("{name} ({count})");
            choices.push((Which::Group(choice.filter.clone()), label));
        }
        let all = self.in_view().count();
        if all > 0 {
            choices.push((Which::All, format!("All photos in view ({all})")));
        }
        choices
    }

    /// The choice the dialog starts with: the selection when there is one, then the group the filter
    /// shows, then the first choice. None on a view-only file, so that no photos are
    /// exported in its place.
    pub fn first_choice(&self, choices: &[(Which, String)]) -> Option<Which> {
        let offered = |which: &Which| offers(choices, which);
        let group = Which::Group(self.show.filter().clone());
        [Which::Selected, group]
            .into_iter()
            .find(offered)
            .or_else(|| {
                let first = choices.first().filter(|_| self.view_only().is_none());
                first.map(|(which, _)| which.clone())
            })
    }

    /// The photos that `which` takes, in the order of the view.
    pub fn photos(&self, which: &Which) -> Vec<&Row> {
        let in_view = self.in_view();
        match which {
            Which::This(key) => in_view.filter(|row| row.key == *key).collect(),
            Which::Selected => in_view
                .filter(|row| self.selection.contains(&row.key))
                .collect(),
            Which::Group(filter) => in_view
                .filter(|row| filter.shows(self.marks, &row.key))
                .collect(),
            Which::All => in_view.collect(),
        }
    }
}

/// Whether `choices` has `which`.
pub fn offers(choices: &[(Which, String)], which: &Which) -> bool {
    choices.iter().any(|(offered, _)| offered == which)
}

/// The size an export is made at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SizeChoice {
    /// The preset with this place in Settings' list.
    Preset(usize),
    /// The size typed in the dialog.
    Custom,
}

/// The choices made in the dialog.
#[derive(Debug, Clone, PartialEq)]
pub struct Picked {
    /// None when the window offers no photos.
    pub which: Option<Which>,
    pub size: SizeChoice,
    /// The custom size's long side, quality and maximum MB, as typed.
    pub custom: [String; 3],
    /// Whether a RAF+JPEG pair starts from its RAF (D-23).
    pub from_raf: bool,
    /// Whether the photos' crops are applied (D-04).
    pub crop: bool,
    /// Whether the photos' borders are added (D-56).
    pub border: bool,
    pub folder: String,
    pub pattern: String,
    pub if_exists: IfExists,
}

impl Picked {
    /// What the dialog starts with: the photos `window` offers first, the first preset, and the folder
    /// and the pattern from Settings.
    pub fn new(window: &Window) -> Picked {
        let settings = window.settings;
        let presets = &settings.presets;
        let custom = presets
            .first()
            .cloned()
            .unwrap_or_else(|| Preset::defaults().remove(0));
        Picked {
            which: window.first_choice(&window.photo_choices()),
            size: if presets.is_empty() {
                SizeChoice::Custom
            } else {
                SizeChoice::Preset(0)
            },
            custom: typed_numbers(&custom),
            from_raf: false,
            crop: true,
            border: true,
            folder: settings.export_folder.clone(),
            pattern: settings.name_pattern.clone(),
            if_exists: IfExists::default(),
        }
    }

    /// The preset that `size` picks, or what to do about it when it can't be used.
    fn preset(&self, settings: &Settings) -> Result<Preset, &'static str> {
        match self.size {
            SizeChoice::Preset(i) => match settings.presets.get(i) {
                Some(preset) => match preset.problem() {
                    Some(problem) => Err(preset_advice(problem)),
                    None => Ok(preset.clone()),
                },
                None => Err("Pick a size."),
            },
            SizeChoice::Custom => typed_preset(CUSTOM, self.custom.each_ref().map(String::as_str)),
        }
    }
}

/// What the sidecars of the photos to export say of their crops and borders.
#[derive(Default)]
struct Sidecars {
    /// How many photos have a crop that Cerno applies.
    applied: usize,
    /// How many have a tilted one, which it doesn't (D-184).
    tilted: usize,
    /// How many have a crop that can't be read, which it doesn't apply.
    unreadable_crop: usize,
    borders: usize,
    /// How many have a sidecar that can't be read. An export that asks for crops or borders leaves them out.
    unreadable: usize,
    /// How many have a sidecar that opens but holds a turn that isn't a number from 1 to 8.
    unreadable_turn: usize,
    /// Whether some haven't been read yet, so the counts may still go up.
    reading: bool,
}

impl Sidecars {
    fn of(photos: &[&Row], marks: &Marks) -> Sidecars {
        let mut sidecars = Sidecars::default();
        for Row { key, .. } in photos {
            match marks.known(key) {
                None => sidecars.reading = true,
                Some(Err(Unreadable)) => sidecars.unreadable += 1,
                Some(Ok(_)) => {
                    match marks.crop(key) {
                        Some(SavedCrop::Straight(_)) => sidecars.applied += 1,
                        Some(SavedCrop::Tilted) => sidecars.tilted += 1,
                        Some(SavedCrop::Damaged) => sidecars.unreadable_crop += 1,
                        None => {}
                    }
                    sidecars.borders += usize::from(marks.border(key).is_some());
                    sidecars.unreadable_turn += usize::from(marks.has_unreadable_turn(key));
                }
            }
        }
        sidecars
    }

    /// What the summary says of them, each part after a space.
    fn text(&self, picked: &Picked) -> String {
        let edits = match (picked.crop, picked.border) {
            (true, true) => "crops and borders",
            (true, false) => "crops",
            (false, true) => "borders",
            (false, false) => return self.turns_text(),
        };
        if self.reading {
            return format!(" Still counting the {edits}.");
        }
        let mut text = String::new();
        if picked.crop {
            if self.applied > 0 {
                text += &format!(" {} cropped.", self.applied);
            }
            match self.tilted {
                0 => {}
                1 => text += " 1 has a tilted crop, so it's exported whole.",
                n => text += &format!(" {n} have a tilted crop, so they're exported whole."),
            }
            match self.unreadable_crop {
                0 => {}
                1 => text += " 1 has a crop that can't be read, so it's exported whole.",
                n => {
                    text +=
                        &format!(" {n} have a crop that can't be read, so they're exported whole.");
                }
            }
        }
        if picked.border && self.borders > 0 {
            text += &format!(" {} with a border.", self.borders);
        }
        match self.unreadable_turn {
            0 => {}
            1 => {
                text +=
                    " 1 has a turn that can't be read, so a saved turn could be missing from it."
            }
            n => {
                text += &format!(
                    " {n} have a turn that can't be read, so saved turns could be missing from them."
                )
            }
        }
        match self.unreadable {
            0 => {}
            1 => text += " 1 has a sidecar that can't be read, so it isn't exported.",
            n => {
                text +=
                    &format!(" {n} have a sidecar that can't be read, so they aren't exported.");
            }
        }
        text
    }

    /// The same, for an export without crops and borders. It turns each photo as its sidecar says, or as the
    /// camera did when the sidecar or its turn can't be read.
    fn turns_text(&self) -> String {
        if self.reading {
            return " Still checking the sidecars.".to_owned();
        }
        match (self.unreadable, self.unreadable_turn) {
            (0, 0) => String::new(),
            (1, 0) => {
                " 1 has a sidecar that can't be read, so a saved turn could be missing from it."
                    .to_owned()
            }
            (n, 0) => format!(
                " {n} have a sidecar that can't be read, so saved turns could be missing from them."
            ),
            (0, 1) => " 1 has a turn that can't be read, so a saved turn could be missing from it."
                .to_owned(),
            (0, n) => format!(
                " {n} have a turn that can't be read, so saved turns could be missing from them."
            ),
            (a, b) => format!(
                " {} have a sidecar or turn that can't be read, so saved turns could be missing from them.",
                a + b
            ),
        }
    }
}

/// What an export with the choices made would do, and what keeps it from starting.
pub struct Plan<'a> {
    pub photos: Vec<&'a Row>,
    pub preset: Result<Preset, &'static str>,
    sidecars: Sidecars,
    output: Option<OutputFolder>,
    /// The names of the photos, once they can be given.
    named: Option<Rc<(Vec<Named>, Names)>>,
    /// What keeps the export from starting, in the order of the fields.
    pub problems: Vec<String>,
    /// What the export waits for before it can start.
    pub waiting: Option<&'static str>,
}

impl<'a> Plan<'a> {
    /// The plan for the choices `picked`. `cache` has the names given last, and takes the names given
    /// now.
    pub fn new(picked: &Picked, window: &'a Window, cache: &mut NameCache) -> Plan<'a> {
        let settings = window.settings;
        let photos = (picked.which.as_ref()).map_or_else(Vec::new, |which| window.photos(which));
        let mut problems = Vec::new();
        let preset = picked.preset(settings);
        if let Err(advice) = preset {
            problems.push(advice.to_owned());
        }
        // The metadata line shows above the folder and the pattern.
        if let Err(error) = MetadataChoices::from_settings(settings).credits() {
            problems.push(format!(
                "{}. Shorten it in Settings.",
                look::sentence(&error.to_string())
            ));
        }
        let output = output_folder(picked.folder.trim()).map_err(|advice| problems.push(advice));
        let preset_name = preset.as_ref().map_or(CUSTOM, |preset| &preset.name);
        let pattern = Pattern::new(picked.pattern.trim(), preset_name);
        let pattern = pattern.map_err(|problem| problems.push(pattern_advice(&problem)));
        let uses_date = name_parts(picked.pattern.trim())
            .is_ok_and(|parts| parts.contains(&NamePart::Tag(NameTag::Date)));
        // With a filter on, its group may be the one to start with once the marks are known.
        let by_mark =
            matches!(picked.which, Some(Which::Group(_))) || *window.show.filter() != Filter::All;
        let reading_marks = by_mark && window.show.is_reading();
        let reading_dates = uses_date && photos.iter().any(|row| !window.details.is_done(&row.key));
        let waiting = (window.looking)
            .or(reading_marks.then_some("Reading marks…"))
            .or(reading_dates.then_some("Reading the dates the photos were taken…"));
        let named = match (&output, &pattern) {
            (Ok(output), Ok(pattern)) if waiting.is_none() => {
                let from = NamedFrom {
                    pattern: picked.pattern.trim(),
                    preset: preset_name,
                    output,
                    details: uses_date.then(|| window.details.version()),
                };
                Some(cache.named(&from, &photos, || {
                    let of = photos.iter().map(|row| {
                        let date = uses_date.then(|| {
                            let taken = window.details.get(&row.key).and_then(|d| d.taken);
                            date_of(taken, &row.photo)
                        });
                        let of = NameOf {
                            base: row.photo.base(),
                            date: date.flatten(),
                        };
                        (output.for_photo(folder_of(row)), of)
                    });
                    name_all(pattern, of)
                }))
            }
            _ => None,
        };
        if let Some(named) = &named {
            let (named, _) = &**named;
            let repeated = repeats(named);
            if repeated > 0 && !settings.number_repeated_names {
                problems.push(format!(
                    "{} would repeat a name. Add {{name}} or {{n}} to the pattern, or turn on \
                     numbering in Settings.",
                    count(repeated, "file"),
                ));
            }
            // A file already there with the name gets the export a number at the end, which can make the
            // name longer.
            let longest = |named: &Named| match picked.if_exists {
                IfExists::Number => file_name(&named.stem, MOST_NUMBERS),
                _ => name_of(named),
            };
            if let Some(long) = named
                .iter()
                .map(longest)
                .find(|n| n.len() > MOST_NAME_BYTES)
            {
                let long: String = long.to_string_lossy().chars().take(SHOWN_CHARS).collect();
                problems.push(format!(
                    "The file names are too long, such as {long}…. Shorten the pattern."
                ));
            }
        }
        Plan {
            sidecars: Sidecars::of(&photos, window.marks),
            photos,
            preset,
            output: output.ok(),
            named: named.filter(|_| problems.is_empty()),
            problems,
            waiting,
        }
    }

    /// Whether Export can start the export.
    pub fn is_ready(&self) -> bool {
        !self.photos.is_empty() && self.problems.is_empty() && self.waiting.is_none()
    }

    /// The line that sums up the export: how many photos go where, at what size, how many are converted
    /// from RAF (D-23), how many have a crop or a border, and the first file name.
    pub fn summary(&self, picked: &Picked) -> String {
        let Ok(preset) = &self.preset else {
            return String::new();
        };
        if self.photos.is_empty() {
            return "No photos to export.".to_owned();
        }
        let size = match preset.long_side() {
            Some(long) => format!("at most {long} px on the long side"),
            None => "full size".to_owned(),
        };
        let mut text = format!(
            "{} to {}, {size}, {}.",
            list::photos(self.photos.len()),
            folder_text(picked.folder.trim()),
            quality(preset),
        );
        let converted = (self.photos.iter())
            .filter(|row| is_converted(row, picked.from_raf))
            .count();
        if converted > 0 {
            text += &format!(" {converted} converted from RAF.");
        }
        text += &self.sidecars.text(picked);
        if let Some(named) = &self.named {
            let (named, _) = &**named;
            let first = name_of(&named[0]);
            text += &format!(" First file: {}.", first.to_string_lossy());
            let repeated = repeats(named);
            if repeated > 0 {
                text += &format!(
                    " {} a name, so a number is added to the end: _2, _3…",
                    match repeated {
                        1 => "1 file repeats".to_owned(),
                        n => format!("{n} files repeat"),
                    }
                );
            }
        }
        text
    }

    /// Everything the export needs. None until it's ready, and when the scan doesn't have the open
    /// folder.
    pub fn order(self, picked: &Picked, window: &Window) -> Option<Order> {
        if !self.is_ready() {
            return None;
        }
        let (preset, output, named) = (self.preset.ok()?, self.output?, self.named?);
        let (named, names) = Rc::try_unwrap(named).unwrap_or_else(|named| (*named).clone());
        let protected = Protected::new(window.scanned, window.root, window.export_folder)?;
        let settings = window.settings;
        let jobs = (self.photos.iter().zip(named))
            .map(|(row, named)| Job {
                photo: row.photo.clone(),
                named,
            })
            .collect();
        Some(Order {
            jobs,
            names,
            export: Export {
                long: preset.long_side(),
                // `problem` has checked that it's from 50 to 100.
                quality: u8::try_from(preset.quality).unwrap_or(u8::MAX),
                most_bytes: preset.max_bytes(),
                from_raf: picked.from_raf,
                sharpen: settings.sharpen_raws,
                crop: picked.crop,
                border: picked.border.then(|| WordChoices::from_settings(settings)),
            },
            metadata: MetadataChoices::from_settings(settings),
            output,
            folder_text: folder_text(picked.folder.trim()),
            if_exists: picked.if_exists,
            protected,
            pressed: SystemTime::now(),
            written: window.marks.when_written(),
        })
    }
}

/// The file name `named` gives.
fn name_of(named: &Named) -> OsString {
    file_name(&named.stem, named.number)
}

/// What a plan's names were given from, apart from the photos.
#[derive(Debug, Clone)]
struct NamedFrom<'a> {
    pattern: &'a str,
    preset: &'a str,
    output: &'a OutputFolder,
    /// The details' version, when the names have the dates the photos were taken.
    details: Option<u64>,
}

/// The names a plan gave last, and what they were given from. A plan made again with the same choices
/// and photos takes them, rather than naming every photo again each frame. That also saves reading the
/// disk for each photo with no date in its EXIF.
#[derive(Default)]
pub struct NameCache {
    from: Option<(String, String, OutputFolder, Option<u64>)>,
    keys: Vec<PathBuf>,
    named: Option<Rc<(Vec<Named>, Names)>>,
}

impl NameCache {
    /// The names for `photos` given from `from`, from those given last when they're for the same ones.
    /// Otherwise `give` gives them.
    fn named(
        &mut self,
        from: &NamedFrom,
        photos: &[&Row],
        give: impl FnOnce() -> (Vec<Named>, Names),
    ) -> Rc<(Vec<Named>, Names)> {
        let same_from = self
            .from
            .as_ref()
            .is_some_and(|(pattern, preset, output, details)| {
                (pattern.as_str(), preset.as_str(), output, *details)
                    == (from.pattern, from.preset, from.output, from.details)
            });
        let same_photos = self.keys.iter().eq(photos.iter().map(|row| &row.key));
        if let Some(named) = self.named.as_ref().filter(|_| same_from && same_photos) {
            return named.clone();
        }
        let named = Rc::new(give());
        self.from = Some((
            from.pattern.to_owned(),
            from.preset.to_owned(),
            from.output.clone(),
            from.details,
        ));
        self.keys = photos.iter().map(|row| row.key.clone()).collect();
        self.named = Some(named.clone());
        named
    }
}

/// The output folder typed as `folder`, or what to do about it.
fn output_folder(folder: &str) -> Result<OutputFolder, String> {
    if let Some(problem) = export_folder_shape(folder) {
        return Err(folder_advice(problem).to_owned());
    }
    OutputFolder::new(folder, list::home())
        .map_err(|_| "Cerno can't find your home folder. Start the folder with ./ or /.".to_owned())
}

/// The folder that holds the photo in `row`.
fn folder_of(row: &Row) -> &Path {
    row.key.parent().unwrap_or(Path::new(""))
}

/// Whether the export of the photo in `row` starts from its RAF.
fn is_converted(row: &Row, from_raf: bool) -> bool {
    let photo = &row.photo;
    photo.raf().is_some() && (from_raf || photo.jpg().is_none())
}

/// The quality of `preset`, as the dialog says it.
fn quality(preset: &Preset) -> String {
    match preset.max_mb {
        0 => format!("quality {}", preset.quality),
        mb => format!(
            "quality up to {}, lowered to fit under {mb} MB",
            preset.quality
        ),
    }
}

/// How a size choice reads: its name, and the size of a photo that's `full` in size when exported at
/// it, or else its long side. Then its quality.
pub fn size_label(name: &str, preset: &Preset, full: Option<&FullSize>) -> String {
    let size = match (full, preset.long_side()) {
        (Some(full), long) => {
            let (width, height) = full.exported(long);
            let megapixels = f64::from(width) * f64::from(height) / 1e6;
            format!("{width} × {height} px ({megapixels:.1} MP)")
        }
        (None, Some(long)) => format!("{long} px on the long side"),
        (None, None) => "full size".to_owned(),
    };
    format!("{name}: {size}, {}", quality(preset))
}

/// The line that says what export removes from each file's metadata, and what it adds (D-12, D-52).
pub fn metadata_line(settings: &Settings) -> String {
    let removed: Vec<_> = settings
        .remove_metadata
        .iter()
        .map(|kind| line_name(*kind))
        .collect();
    let mut text = match removed.as_slice() {
        [] => "Nothing is removed.".to_owned(),
        [one] => format!("Removes the {one}."),
        [first @ .., last] => format!("Removes the {} and {last}.", first.join(", ")),
    };
    let added: Vec<_> = [
        (!settings.artist.trim().is_empty()).then_some("artist name"),
        (!settings.copyright.trim().is_empty()).then_some("copyright line"),
    ]
    .into_iter()
    .flatten()
    .collect();
    if !added.is_empty() {
        text += &format!(" Adds the {}.", added.join(" and "));
    }
    text + " Change this in Settings."
}

/// The width of what's in the dialog, in a window with room for it.
const WIDTH: f32 = 560.0;

/// The room the line at the foot of the dialog and the space above it take.
const FOOT: f32 = 48.0;

/// The lines of text under the choices that the dialog leaves room for. Most summaries take two.
const TEXT_LINES: f32 = 2.0;

/// The least height the choices keep when there's a lot of text under them. The text then scrolls.
const LEAST_CHOICES: f32 = 80.0;

/// The choices for a file that has the export's name, and what the dialog calls each (D-45).
const IF_EXISTS: [(IfExists, &str); 3] = [
    (IfExists::Number, "Add a number: _2, _3…"),
    (IfExists::Skip, "Skip that photo"),
    (IfExists::Replace, "Replace the file"),
];

/// The titles of the custom size's fields, and their hints.
const CUSTOM_FIELDS: [(&str, &str); 3] = [
    ("Long side (px, 0 = full)", "0"),
    ("Quality", "50–100"),
    ("Max MB", "none"),
];

/// The dialog, open or closed, and the export it started.
#[derive(Default)]
pub struct ExportDialog {
    /// E was pressed, and the dialog opens when it's next drawn.
    opening: bool,
    open: Option<Open>,
    run: Option<ExportRun>,
    /// For a test: each photo of the next export waits at it (`ExportRun::start_gated`).
    #[cfg(test)]
    pub(crate) gate: Option<std::sync::mpsc::Receiver<()>>,
}

/// What the dialog holds while it's open.
struct Open {
    picked: Picked,
    /// What it opened with, which tells whether anything was changed (D-39).
    start: Picked,
    /// A click outside found changes, so the dialog asks to export or cancel (D-39).
    ask: bool,
    on_cancel: dialog::OnBack,
    /// The photos were picked in the dialog. Until they are, they follow what the window offers first.
    chosen: bool,
    /// A text field had the keyboard focus last, and nothing else has had it since.
    in_field: bool,
    /// A text field has the keyboard focus this frame, or gave it up.
    field_now: bool,
    /// The size of the first photo's picture, once it's been read.
    first: Option<FirstPhoto>,
    names: NameCache,
    /// The height of the choices and the text under them. It's set when the dialog opens, so no choice
    /// moves the buttons or the dialog's edges (#347).
    middle: Option<f32>,
    /// The width of Export, with room for any number of the photos. It's set as `middle` is.
    export_width: Option<f32>,
}

/// The size of a photo's picture, for the sizes the dialog offers.
struct FirstPhoto {
    key: PathBuf,
    /// Whether the export starts from its RAF.
    from_raf: bool,
    /// Whether the crop is applied.
    crop: bool,
    /// Whether the border is added.
    border: bool,
    /// Whether the sidecar could be read then, its orientation, crop and border. Another app may
    /// change it while the dialog is open.
    sidecar: (Option<bool>, Option<u16>, Option<SavedCrop>, Option<Border>),
    /// Whether a crop was still on its way to the sidecar then.
    cropping: bool,
    /// Whether a border was still on its way to the sidecar then.
    bordering: bool,
    /// None when it can't be read.
    size: Option<FullSize>,
}

enum Click {
    Cancel,
    Export,
}

impl ExportDialog {
    pub fn is_open(&self) -> bool {
        self.opening || self.open.is_some()
    }

    pub fn open(&mut self) {
        self.opening |= self.open.is_none();
    }

    /// Closes the dialog. An export that's running goes on.
    pub fn close(&mut self) {
        self.opening = false;
        self.open = None;
    }

    /// Another app changed the photo, so when it's the first one, its size is read again.
    pub fn renew(&mut self, key: &Path) {
        if let Some(open) = &mut self.open {
            open.first.take_if(|first| first.key == key);
        }
    }

    /// The photo's file may be readable now, so when it's the first one and its size couldn't be read,
    /// that's tried again.
    pub fn retry(&mut self, key: &Path) {
        if let Some(open) = &mut self.open {
            (open.first).take_if(|first| first.key == key && first.size.is_none());
        }
    }

    /// Whether anything was changed since the dialog opened (D-39).
    pub fn has_changes(&self) -> bool {
        (self.open.as_ref()).is_some_and(|open| open.picked != open.start)
    }

    /// Whether an export is running. Another can't start until it ends (D-47).
    pub fn is_running(&self) -> bool {
        self.run.is_some()
    }

    /// Finishes the photo the export is at, and exports no more.
    pub fn stop(&self) {
        self.run.iter().for_each(ExportRun::stop);
    }

    /// While an export runs: how many photos are done, how many there are, and whether Stop was pressed.
    pub fn progress(&self) -> Option<(usize, usize, bool)> {
        let run = self.run.as_ref()?;
        let (done, total) = run.progress();
        Some((done, total, run.is_stopping()))
    }

    /// Starts exporting the photos in `order`, at the gate when a test has set one.
    fn start(&mut self, ctx: &egui::Context, order: Order) -> ExportRun {
        #[cfg(test)]
        if let Some(gate) = self.gate.take() {
            return ExportRun::start_gated(ctx, order, gate);
        }
        ExportRun::start(ctx, order)
    }

    /// How the export went, once, when it has ended. An error means that Cerno panicked outside a photo.
    pub fn poll(&mut self) -> Option<thread::Result<Outcome>> {
        let outcome = self.run.as_mut()?.poll()?;
        self.run = None;
        Some(outcome)
    }

    /// Draws the dialog when it's open. Call it after the window, so it's over that. Export starts the
    /// export, and closes the dialog.
    pub fn show(&mut self, ctx: &egui::Context, window: &Window) {
        if std::mem::take(&mut self.opening) {
            let picked = Picked::new(window);
            self.open = Some(Open {
                start: picked.clone(),
                picked,
                ask: false,
                on_cancel: dialog::OnBack::No,
                chosen: false,
                in_field: false,
                field_now: false,
                first: None,
                names: NameCache::default(),
                middle: None,
                export_width: None,
            });
        }
        let running = self.is_running();
        let Some(open) = &mut self.open else { return };
        dialog::only_new_presses(ctx);
        let choices = window.photo_choices();
        if !open.chosen {
            // A selection, or the filter's group once its marks are read (D-44).
            let first = window.first_choice(&choices);
            open.start.which.clone_from(&first);
            open.picked.which = first;
        } else if !(open.picked.which.as_ref()).is_some_and(|which| offers(&choices, which)) {
            // The photos picked are gone, or no longer in the group. Export is off until others are.
            open.picked.which = None;
        }
        let room = dialog::room(ctx);
        let modal = dialog::show(ctx, "export", |ui| {
            open.contents(ui, room, window, &choices, running)
        });
        let (outside, close) = (modal.backdrop_response.clicked(), modal.should_close());
        let (clicked, plan) = modal.inner;
        open.chosen |= open.picked.which != open.start.which;
        let changed = open.picked != open.start;
        if !changed {
            open.ask = false;
        }
        match clicked {
            Some(Click::Export) => {
                if let Some(order) = plan.order(&open.picked, window) {
                    self.run = Some(self.start(ctx, order));
                    self.open = None;
                }
            }
            Some(Click::Cancel) => self.open = None,
            None => {
                if outside && changed {
                    open.ask = true;
                } else if close {
                    self.open = None;
                }
            }
        }
    }
}

impl Open {
    /// Draws what's in the dialog, no bigger than `room`. Gives the button clicked, and the plan made
    /// with the choices as they are now.
    fn contents<'w>(
        &mut self,
        ui: &mut egui::Ui,
        room: egui::Vec2,
        window: &'w Window,
        choices: &[(Which, String)],
        running: bool,
    ) -> (Option<Click>, Plan<'w>) {
        ui.set_width(room.x.min(WIDTH));
        ui.heading("Export");
        ui.weak("Files are saved as sRGB JPEGs.");
        ui.add_space(8.0);
        // Made before the choices are drawn, so they leave room for what it says under them. A choice
        // changed this frame shows in the next one.
        let plan = Plan::new(&self.picked, window, &mut self.names);
        let width = ui.available_width();
        let warnings: Vec<_> = (plan.problems.iter())
            .map(|problem| look::Warning::new(ui, problem, width))
            .collect();
        let summary = plan.problems.is_empty().then(|| {
            let text = egui::WidgetText::from(plan.summary(&self.picked));
            text.into_galley(
                ui,
                Some(egui::TextWrapMode::Wrap),
                width,
                egui::TextStyle::Body,
            )
        });
        let gap = ui.spacing().item_spacing.y;
        let heights = warnings
            .iter()
            .map(look::Warning::size)
            .chain(summary.iter().map(|s| s.size()));
        let all_text: f32 = heights.map(|size| size.y + gap).sum();
        let used = ui.min_rect().height();
        let room = (room.y - used - FOOT).max(0.0);
        let middle = self.middle.map_or(room, |middle| middle.min(room));
        let text = all_text.min((middle - LEAST_CHOICES).max(0.0));
        let before = self.picked.clone();
        self.field_now = false;
        let top = ui.cursor().top();
        let scrolled = egui::ScrollArea::vertical()
            .max_height(middle - text)
            .show(ui, |ui| {
                dialog::follow_focus(ui, |ui| self.choices(ui, window, choices, &plan))
            });
        if self.picked != before {
            ui.ctx().request_repaint();
        }
        let drawn = ui.cursor().top() - top - gap;
        let kept = *self.middle.get_or_insert_with(|| {
            let line = ui.text_style_height(&egui::TextStyle::Body);
            let least = TEXT_LINES * line + gap;
            scrolled.content_size.y + scrolled.inner + text.max(least)
        });
        // Longer text takes the space left here first, and then the choices scroll.
        let left = kept.min(room) - text - drawn;
        ui.add_space(8.0 + left.max(0.0));
        dialog::list_area((text - gap).max(0.0))
            .id_salt("export text")
            .show(ui, |ui| {
                for warning in &warnings {
                    warning.show(ui);
                }
                if let Some(summary) = summary {
                    ui.label(summary);
                }
            });
        ui.separator();
        (self.foot(ui, window, &plan, running), plan)
    }

    /// The choices: the photos, the size, where the files go and what they're called. Gives the height
    /// of the lines that don't show now but would with other choices.
    fn choices(
        &mut self,
        ui: &mut egui::Ui,
        window: &Window,
        choices: &[(Which, String)],
        plan: &Plan,
    ) -> f32 {
        let mut hidden = 0.0;
        let gap = ui.spacing().item_spacing.y;
        let picked = &mut self.picked;
        let title = ui.label(look::bold_text("Photos"));
        let chosen = choices
            .iter()
            .find(|(which, _)| Some(which) == picked.which.as_ref());
        let none = match choices.is_empty() {
            true => "No photos",
            false => "Pick the photos",
        };
        let text = chosen.map_or(none, |(_, label)| label.as_str());
        egui::ComboBox::from_id_salt("export photos")
            .selected_text(text)
            .width(ui.available_width().min(WIDTH))
            .show_ui(ui, |ui| {
                for (which, label) in choices {
                    ui.selectable_value(&mut picked.which, Some(which.clone()), label);
                }
            })
            .response
            .labelled_by(title.id);
        if picked.which.is_none()
            && let Some(format) = window.view_only()
        {
            ui.weak(format!("{} files can't be exported.", format.name()));
        }

        ui.add_space(12.0);
        ui.label(look::bold_text("Size"));
        let first = plan.photos.first();
        let from_raf = picked.from_raf;
        let full = first.and_then(|row| {
            let crop = picked.crop;
            let border = picked.border;
            let marks = window.marks;
            let sidecar = (
                marks.known(&row.key).map(|known| known.is_ok()),
                marks.orientation(&row.key),
                marks.crop(&row.key),
                marks.border(&row.key),
            );
            let cropping = marks.is_cropping(&row.key);
            let bordering = marks.is_bordering(&row.key);
            let known = (self.first.as_ref()).filter(|first| {
                first.key == row.key
                    && first.from_raf == from_raf
                    && first.crop == crop
                    && first.border == border
                    && first.sidecar == sidecar
                    && first.cropping == cropping
                    && first.bordering == bordering
            });
            if known.is_none() {
                // Only the files' headers, the shot details and the sidecar are read, once for each change.
                let words = border.then(|| WordChoices::from_settings(window.settings));
                self.first = Some(FirstPhoto {
                    key: row.key.clone(),
                    from_raf,
                    crop,
                    border,
                    sidecar,
                    cropping,
                    bordering,
                    size: export::full_size(&row.photo, from_raf, crop, words.as_ref()).ok(),
                });
            }
            self.first.as_ref()?.size.as_ref()
        });
        for (i, preset) in window.settings.presets.iter().enumerate() {
            let label = match preset.problem() {
                Some(_) => format!("{} (can't be used)", preset.name),
                None => size_label(&preset.name, preset, full),
            };
            look::radio(ui, &mut picked.size, SizeChoice::Preset(i), &label);
        }
        let custom = typed_preset(CUSTOM, picked.custom.each_ref().map(String::as_str));
        let label = match custom {
            Ok(custom) => size_label(CUSTOM, &custom, full),
            Err(_) => CUSTOM.to_owned(),
        };
        look::radio(ui, &mut picked.size, SizeChoice::Custom, &label);
        if picked.size == SizeChoice::Custom {
            ui.horizontal_wrapped(|ui| {
                for ((title, hint), text) in CUSTOM_FIELDS.iter().zip(&mut picked.custom) {
                    let title = ui.weak(*title);
                    let field = egui::TextEdit::singleline(text)
                        .hint_text(*hint)
                        .desired_width(64.0);
                    let field = look::text_box(ui, field).labelled_by(title.id);
                    self.field_now |= field.has_focus() || field.lost_focus();
                }
            });
        } else {
            // A text box is a line of text with a margin of 2 over and under it.
            let line = ui.text_style_height(&egui::TextStyle::Body);
            hidden += (line + 4.0).max(ui.spacing().interact_size.y) + gap;
        }
        if let (Some(first), Some(_), 2..) = (first, full, plan.photos.len()) {
            ui.weak(format!(
                "The sizes are those of {}, the first photo.",
                first.name
            ));
        } else if window.show.photos().len() > 1 {
            hidden += ui.text_style_height(&egui::TextStyle::Body) + gap;
        }

        ui.add_space(12.0);
        ui.label(look::bold_text("For a RAF+JPEG pair, start from"));
        look::radio(
            ui,
            &mut picked.from_raf,
            false,
            "The camera JPEG, which keeps the film simulation",
        );
        look::radio(ui, &mut picked.from_raf, true, "The RAF, converted");
        ui.weak(
            "A photo with only a RAF is always converted. A photo with only a JPEG always uses it.",
        );

        ui.add_space(12.0);
        look::checkbox(ui, &mut picked.crop, "Apply crops");
        look::checkbox(ui, &mut picked.border, "Add borders");

        ui.add_space(12.0);
        ui.weak(metadata_line(window.settings));

        ui.add_space(12.0);
        let width = ui.available_width();
        for (title, text, hint, note) in [
            (
                FOLDER,
                &mut picked.folder,
                "./export or ~/path",
                "./ means inside each photo's own folder. A fixed folder starts with ~/ or /.",
            ),
            (
                PATTERN,
                &mut picked.pattern,
                "{name}_{preset}",
                "Text and tags: {name}, {preset}, {date} and {n}.",
            ),
        ] {
            let title = ui.label(look::bold_text(title));
            let field = egui::TextEdit::singleline(text)
                .hint_text(hint)
                .desired_width(width);
            let field = look::text_box(ui, field).labelled_by(title.id);
            self.field_now |= field.has_focus() || field.lost_focus();
            ui.weak(note);
            ui.add_space(8.0);
        }

        let title = ui.label(look::bold_text("If a file with that name exists"));
        let chosen = IF_EXISTS
            .iter()
            .find(|(choice, _)| *choice == picked.if_exists);
        egui::ComboBox::from_id_salt("export if exists")
            .selected_text(chosen.map_or("", |(_, text)| *text))
            .show_ui(ui, |ui| {
                for (choice, text) in IF_EXISTS {
                    ui.selectable_value(&mut picked.if_exists, choice, text);
                }
            })
            .response
            .labelled_by(title.id);
        hidden
    }

    /// The line at the foot of the dialog: Export and Cancel, and what Export waits for.
    fn foot(
        &mut self,
        ui: &mut egui::Ui,
        window: &Window,
        plan: &Plan,
        running: bool,
    ) -> Option<Click> {
        let mut clicked = None;
        // One line high. By itself, it would take all the height that's left.
        let line = egui::vec2(ui.available_width(), ui.spacing().interact_size.y);
        let from_right = egui::Layout::right_to_left(egui::Align::Center);
        ui.allocate_ui_with_layout(line, from_right, |ui| {
            let text = match plan.photos.len() {
                0 => "Export".to_owned(),
                n => format!("Export {}", list::photos(n)),
            };
            let width = *self.export_width.get_or_insert_with(|| {
                let (most, looking) = (window.show.photos().len(), window.looking.is_some());
                dialog::count_width(ui, most, looking, |n| format!("Export {n} photos"))
            });
            let ready = plan.is_ready() && !running;
            let export = look::finish_button(&text).min_size(egui::vec2(width, 0.0));
            let export = ui.add_enabled(ready, export);
            if export.clicked() {
                clicked = Some(Click::Export);
            }
            let cancel = ui.button("Cancel");
            if cancel.clicked() {
                clicked = Some(Click::Cancel);
            }
            // Enter in a text field gives up its focus. While Export is off, the focus stays off Cancel
            // then, so pressing Enter again doesn't throw the options away.
            let focus = ui.ctx().memory(egui::Memory::focused);
            if self.field_now {
                self.in_field = true;
            } else if focus.is_some() {
                self.in_field = false;
            }
            if ready || !self.in_field {
                dialog::focus_finish(ui, &mut self.on_cancel, ready, (&export, &cancel));
            } else {
                dialog::keep_on_back(ui, &mut self.on_cancel, &cancel);
            }
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                ui.shrink_clip_rect(ui.max_rect());
                if self.ask {
                    let text = match ready {
                        true => "You changed the options. Export, or Cancel.",
                        false => "You changed the options. Cancel drops them.",
                    };
                    look::Warning::new(ui, text, f32::INFINITY).show(ui);
                } else if let Some(waiting) = plan.waiting {
                    ui.spinner();
                    ui.weak(waiting);
                } else if running {
                    ui.weak("An export is running. Export waits for it to end.");
                }
            });
        });
        clicked
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use cerno_core::{Mark, Scan, write_mark};

    use super::*;
    use crate::thumbs::tests::jpeg;

    /// A scanned folder of photos, with the window's parts for them.
    struct Shoot {
        _tmp: tempfile::TempDir,
        root: PathBuf,
        rows: Vec<Row>,
        show: Show,
        marks: Marks,
        details: Details,
        selection: Selection,
        settings: Settings,
        scan: Scan,
    }

    /// A folder with a 60 × 40 JPEG for each of `marks`, named from a on, with that mark. Every mark
    /// has been read.
    fn shoot(marks: &[Option<Mark>]) -> Shoot {
        let tmp = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(tmp.path()).unwrap().join("shoot");
        fs::create_dir(&root).unwrap();
        for name in ["a", "b", "c", "d", "e"].iter().take(marks.len()) {
            fs::write(root.join(format!("{name}.jpg")), jpeg(60, 40)).unwrap();
        }
        let mut scan = Scan::start(root.clone(), || {});
        while scan.wait() {}
        let rows = list::rows(scan.scanned(), &root);
        let ctx = eframe::egui::Context::default();
        let mut read = Marks::new(&ctx);
        for (row, mark) in rows.iter().zip(marks) {
            write_mark(&row.photo, mark.as_ref()).unwrap();
            read.read_now(row);
        }
        let settings = Settings::default();
        let mut show = Show::default();
        show.set_photos(rows.clone());
        show.update(&read, &settings.targets);
        Shoot {
            _tmp: tmp,
            root,
            rows,
            show,
            marks: read,
            details: Details::new(&ctx, None),
            selection: Selection::default(),
            settings,
            scan,
        }
    }

    impl Shoot {
        fn window(&self) -> Window<'_> {
            Window {
                current: self.rows.first(),
                show: &self.show,
                selection: &self.selection,
                marks: &self.marks,
                details: &self.details,
                settings: &self.settings,
                looking: None,
                scanned: self.scan.scanned(),
                root: &self.root,
                export_folder: &ExportFolder::None,
            }
        }

        fn labels(&self) -> Vec<String> {
            let choices = self.window().photo_choices();
            choices.into_iter().map(|(_, label)| label).collect()
        }

        fn names(&self, which: &Which) -> String {
            let window = self.window();
            let photos = window.photos(which);
            photos.iter().map(|row| row.name.as_str()).collect()
        }
    }

    fn file_names(plan: &Plan) -> Vec<String> {
        let (named, _) = &**plan.named.as_ref().unwrap();
        let name = |named: &Named| name_of(named).to_string_lossy().into_owned();
        named.iter().map(name).collect()
    }

    #[test]
    fn each_choice_of_photos_with_some_is_offered_with_its_count() {
        let mut shoot = shoot(&[None, Some(Mark::Delete), None, Some(Mark::Delete), None]);
        assert_eq!(
            shoot.labels(),
            [
                "This photo (a)",
                "Unmarked photos (3)",
                "Photos marked for delete (2)",
                "All photos in view (5)"
            ]
        );
        assert_eq!(shoot.names(&Which::This(shoot.rows[0].key.clone())), "a");
        assert_eq!(shoot.names(&Which::Group(Filter::Unmarked)), "ace");
        assert_eq!(shoot.names(&Which::Group(Filter::Delete)), "bd");
        assert_eq!(shoot.names(&Which::All), "abcde");

        shoot.selection.toggle(&shoot.rows[4].key);
        shoot.selection.toggle(&shoot.rows[1].key);
        assert_eq!(shoot.labels()[1], "Selected photos (2)");
        // In the order of the view.
        assert_eq!(shoot.names(&Which::Selected), "be");
    }

    #[test]
    fn gifs_are_left_out_of_every_choice() {
        let mut shoot = shoot(&[None, Some(Mark::Delete), None]);
        let gif = shoot.root.join("0.gif");
        fs::write(&gif, cerno_test_files::gif(6, 4, &[[0; 3]])).unwrap();
        let photo = cerno_core::pair([gif.clone()]).remove(0);
        let row = Row {
            key: gif.clone(),
            name: "0".to_owned(),
            kind: photo.kind(),
            subfolder: None,
            duplicate: false,
            photo,
        };
        shoot.marks.read_now(&row);
        shoot.rows.insert(0, row);
        shoot.show.set_photos(shoot.rows.clone());
        shoot.show.update(&shoot.marks, &shoot.settings.targets);
        shoot.selection.toggle(&gif);
        // The GIF is the current photo and the only one selected.
        assert_eq!(
            shoot.labels(),
            [
                "Unmarked photos (2)",
                "Photos marked for delete (1)",
                "All photos in view (3)"
            ]
        );
        assert_eq!(shoot.names(&Which::All), "abc");
        assert_eq!(shoot.names(&Which::Group(Filter::Unmarked)), "ac");
        assert_eq!(shoot.names(&Which::This(gif)), "");

        // So nothing is chosen, until a photo is selected or a filter is picked.
        let first = |shoot: &Shoot| {
            let window = shoot.window();
            window.first_choice(&window.photo_choices())
        };
        assert_eq!(first(&shoot), None);
        shoot.show.pick(Filter::Delete);
        shoot.show.update(&shoot.marks, &shoot.settings.targets);
        assert_eq!(first(&shoot), Some(Which::Group(Filter::Delete)));
        shoot.selection.toggle(&shoot.rows[1].key);
        assert_eq!(first(&shoot), Some(Which::Selected));
    }

    #[test]
    fn the_selection_is_chosen_first_then_the_filter_then_this_photo() {
        let mut shoot = shoot(&[None, Some(Mark::Delete), None]);
        let first = |shoot: &Shoot| {
            let window = shoot.window();
            window.first_choice(&window.photo_choices())
        };
        assert_eq!(first(&shoot), Some(Which::This(shoot.rows[0].key.clone())));
        shoot.show.pick(Filter::Delete);
        shoot.show.update(&shoot.marks, &shoot.settings.targets);
        assert_eq!(first(&shoot), Some(Which::Group(Filter::Delete)));
        shoot.selection.toggle(&shoot.rows[2].key);
        assert_eq!(first(&shoot), Some(Which::Selected));
    }

    #[test]
    fn with_no_photos_nothing_is_chosen_and_export_stays_off() {
        let shoot = shoot(&[]);
        let window = shoot.window();
        assert!(window.photo_choices().is_empty());
        let picked = Picked::new(&window);
        assert_eq!(picked.which, None);
        let plan = Plan::new(&picked, &window, &mut NameCache::default());
        assert!(!plan.is_ready());
        assert_eq!(plan.summary(&picked), "No photos to export.");
    }

    #[test]
    fn the_summary_says_how_many_go_where_and_the_first_file_name() {
        let shoot = shoot(&[None, None, None]);
        let window = shoot.window();
        let picked = Picked {
            which: Some(Which::All),
            size: SizeChoice::Preset(4),
            ..Picked::new(&window)
        };
        let plan = Plan::new(&picked, &window, &mut NameCache::default());
        assert!(plan.is_ready(), "{:?}", plan.problems);
        assert_eq!(
            file_names(&plan),
            ["a_share.jpg", "b_share.jpg", "c_share.jpg"]
        );
        assert_eq!(
            plan.summary(&picked),
            "3 photos to ./export, at most 2048 px on the long side, quality 85. First file: \
             a_share.jpg."
        );
        let picked = Picked {
            folder: "./".to_owned(),
            size: SizeChoice::Preset(2),
            ..picked
        };
        let plan = Plan::new(&picked, &window, &mut NameCache::default());
        assert_eq!(
            plan.summary(&picked),
            "3 photos to each photo's own folder, full size, quality up to 95, lowered to fit \
             under 10 MB. First file: a_under-10-mb.jpg."
        );
    }

    #[test]
    fn the_summary_counts_the_crops_and_borders_asked_for() {
        let mut shoot = shoot(&[None, None, None]);
        let crop = cerno_core::Crop::new([0.0, 0.0, 0.5, 1.0]);
        for row in &shoot.rows[..2] {
            cerno_core::write_crop(&row.photo, crop).unwrap();
            cerno_core::write_border(&row.photo, Some(Border::default())).unwrap();
        }
        let tilt = |shoot: &Shoot, name: &str| {
            let sidecar = shoot.root.join(name);
            let text = fs::read_to_string(&sidecar).unwrap();
            let tilted = text.replace(r#"crs:CropAngle="0""#, r#"crs:CropAngle="2""#);
            assert_ne!(tilted, text);
            fs::write(sidecar, tilted).unwrap();
        };
        let read = |shoot: &mut Shoot| {
            shoot.marks.clear();
            for row in &shoot.rows {
                shoot.marks.read_now(row);
            }
        };
        let summary = |shoot: &Shoot, crop, border| {
            let window = shoot.window();
            let start = Picked::new(&window);
            assert!(start.crop && start.border);
            let picked = Picked {
                which: Some(Which::All),
                crop,
                border,
                ..start
            };
            let plan = Plan::new(&picked, &window, &mut NameCache::default());
            let summary = plan.summary(&picked);
            let export = plan.order(&picked, &window).unwrap().export;
            assert_eq!(export.crop, crop);
            assert_eq!(
                export.border,
                border.then(|| WordChoices::from_settings(window.settings))
            );
            let (_, sidecars) = summary.split_once("quality 90.").unwrap();
            sidecars.replace(" First file: a_24-mp.jpg.", "")
        };
        read(&mut shoot);
        assert_eq!(summary(&shoot, true, true), " 2 cropped. 2 with a border.");
        assert_eq!(summary(&shoot, true, false), " 2 cropped.");
        assert_eq!(summary(&shoot, false, true), " 2 with a border.");
        assert_eq!(summary(&shoot, false, false), "");
        tilt(&shoot, "b.xmp");
        read(&mut shoot);
        let one = " 1 cropped. 1 has a tilted crop, so it's exported whole.";
        assert_eq!(summary(&shoot, true, false), one);
        tilt(&shoot, "a.xmp");
        read(&mut shoot);
        let both = " 2 have a tilted crop, so they're exported whole.";
        assert_eq!(summary(&shoot, true, false), both);
        fs::write(shoot.root.join("a.xmp"), "<not a sidecar").unwrap();
        read(&mut shoot);
        let tilted = " 1 has a tilted crop, so it's exported whole.";
        let unreadable = " 1 has a sidecar that can't be read, so it isn't exported.";
        assert_eq!(
            summary(&shoot, true, true),
            format!("{tilted} 1 with a border.{unreadable}")
        );
        assert_eq!(
            summary(&shoot, true, false),
            format!("{tilted}{unreadable}")
        );
        assert_eq!(
            summary(&shoot, false, true),
            format!(" 1 with a border.{unreadable}")
        );
        let unreadable =
            " 1 has a sidecar that can't be read, so a saved turn could be missing from it.";
        assert_eq!(summary(&shoot, false, false), unreadable);
        fs::write(shoot.root.join("b.xmp"), "<not a sidecar").unwrap();
        read(&mut shoot);
        let unreadable =
            " 2 have a sidecar that can't be read, so saved turns could be missing from them.";
        assert_eq!(summary(&shoot, false, false), unreadable);
        // Only the last photo's sidecar is still to be read.
        shoot.marks.clear();
        for row in &shoot.rows[..2] {
            shoot.marks.read_now(row);
        }
        assert_eq!(
            summary(&shoot, true, true),
            " Still counting the crops and borders."
        );
        assert_eq!(summary(&shoot, true, false), " Still counting the crops.");
        assert_eq!(summary(&shoot, false, true), " Still counting the borders.");
        assert_eq!(
            summary(&shoot, false, false),
            " Still checking the sidecars."
        );

        // A damaged crop and an unreadable turn are counted too.
        let bad_crop = concat!(
            r#"<x:xmpmeta xmlns:x="adobe:ns:meta/">"#,
            r#"<rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">"#,
            r#"<rdf:Description xmlns:crs="http://ns.adobe.com/camera-raw-settings/1.0/" "#,
            r#"crs:HasCrop="True" crs:CropLeft="0.1"/>"#,
            r#"</rdf:RDF></x:xmpmeta>"#,
        );
        let bad_turn = concat!(
            r#"<x:xmpmeta xmlns:x="adobe:ns:meta/">"#,
            r#"<rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">"#,
            r#"<rdf:Description xmlns:tiff="http://ns.adobe.com/tiff/1.0/" "#,
            r#"tiff:Orientation="9"/>"#,
            r#"</rdf:RDF></x:xmpmeta>"#,
        );
        fs::write(shoot.root.join("a.xmp"), bad_crop).unwrap();
        fs::write(shoot.root.join("b.xmp"), bad_turn).unwrap();
        let _ = fs::remove_file(shoot.root.join("c.xmp"));
        read(&mut shoot);
        assert_eq!(
            summary(&shoot, true, true),
            " 1 has a crop that can't be read, so it's exported whole. \
             1 has a turn that can't be read, so a saved turn could be missing from it."
        );
        assert_eq!(
            summary(&shoot, false, false),
            " 1 has a turn that can't be read, so a saved turn could be missing from it."
        );
        fs::write(shoot.root.join("c.xmp"), "<not a sidecar").unwrap();
        read(&mut shoot);
        assert_eq!(
            summary(&shoot, false, false),
            " 2 have a sidecar or turn that can't be read, so saved turns could be missing from them."
        );
    }

    #[test]
    fn repeated_names_get_a_number_or_keep_export_off_as_settings_say() {
        let mut shoot = shoot(&[None, None, Some(Mark::Delete)]);
        let mut picked = Picked {
            which: Some(Which::All),
            pattern: "{preset}".to_owned(),
            ..Picked::new(&shoot.window())
        };
        let window = shoot.window();
        let plan = Plan::new(&picked, &window, &mut NameCache::default());
        assert!(plan.is_ready());
        assert_eq!(
            file_names(&plan),
            ["24-mp.jpg", "24-mp_2.jpg", "24-mp_3.jpg"]
        );
        assert!(plan.summary(&picked).ends_with(
            "First file: 24-mp.jpg. 2 files repeat a name, so a number is added to the end: _2, _3…"
        ));

        shoot.settings.number_repeated_names = false;
        let window = shoot.window();
        let unmarked = Which::Group(Filter::Unmarked);
        for (which, repeated) in [(Which::All, "2 files"), (unmarked, "1 file")] {
            picked.which = Some(which);
            let plan = Plan::new(&picked, &window, &mut NameCache::default());
            assert!(!plan.is_ready());
            let problem = format!(
                "{repeated} would repeat a name. Add {{name}} or {{n}} to the pattern, or turn on \
                 numbering in Settings."
            );
            assert_eq!(plan.problems, [problem]);
        }
        let picked = Picked {
            pattern: "{preset}_{n}".to_owned(),
            ..picked
        };
        assert!(Plan::new(&picked, &window, &mut NameCache::default()).is_ready());
    }

    #[test]
    fn what_settings_would_refuse_keeps_export_off_and_says_why() {
        let mut shoot = shoot(&[None]);
        shoot.settings.presets[0].quality = 40;
        shoot.settings.artist = "x".repeat(1001);
        let window = shoot.window();
        let picked = Picked {
            folder: "export".to_owned(),
            pattern: "{name".to_owned(),
            ..Picked::new(&window)
        };
        let plan = Plan::new(&picked, &window, &mut NameCache::default());
        assert!(!plan.is_ready());
        assert_eq!(
            plan.problems,
            [
                "Type a quality from 50 to 100.",
                "The artist name is longer than 1000 characters. Shorten it in Settings.",
                "Start the folder with ./, ~/ or /.",
                "Close {name with a }.",
            ]
        );
        assert_eq!(plan.summary(&picked), "");
    }

    #[test]
    fn a_custom_size_is_read_as_a_preset_is() {
        let shoot = shoot(&[None]);
        let window = shoot.window();
        let custom = |numbers: [&str; 3]| {
            let picked = Picked {
                size: SizeChoice::Custom,
                custom: numbers.map(str::to_owned),
                ..Picked::new(&window)
            };
            let plan = Plan::new(&picked, &window, &mut NameCache::default());
            (plan.preset.clone(), file_names_or_problems(&plan))
        };
        let (preset, names) = custom(["1000", "80", "2"]);
        assert_eq!(preset, Ok(Preset::new(CUSTOM, 1000, 80, 2)));
        assert_eq!(names, ["a_custom.jpg"]);
        assert_eq!(
            custom(["big", "80", ""]).0,
            Err("Type the long side as a whole number of pixels, or 0 for full size.")
        );
        assert_eq!(
            custom(["0", "", ""]).0,
            Err("Type a quality from 50 to 100.")
        );
    }

    fn file_names_or_problems(plan: &Plan) -> Vec<String> {
        match plan.named {
            Some(_) => file_names(plan),
            None => plan.problems.clone(),
        }
    }

    #[test]
    fn a_name_too_long_for_a_file_keeps_export_off() {
        let shoot = shoot(&[None]);
        let window = shoot.window();
        let ready = |if_exists, xs| {
            let picked = Picked {
                pattern: format!("{{name}}{}", "x".repeat(xs)),
                if_exists,
                ..Picked::new(&window)
            };
            let plan = Plan::new(&picked, &window, &mut NameCache::default());
            if let Some(problem) = plan.problems.first() {
                assert!(problem.ends_with("…. Shorten the pattern."), "{problem}");
            }
            plan.is_ready()
        };
        // With a and .jpg, one byte too many, then just right.
        assert!(!ready(IfExists::Skip, MOST_NAME_BYTES - 4));
        assert!(ready(IfExists::Skip, MOST_NAME_BYTES - 5));
        // A file already there may get it _10000 too.
        assert!(!ready(IfExists::Number, MOST_NAME_BYTES - 10));
        assert!(ready(IfExists::Number, MOST_NAME_BYTES - 11));
    }

    #[test]
    fn names_given_before_are_given_again_only_for_the_same_photos_and_choices() {
        let mut shoot = shoot(&[None, None]);
        let mut cache = NameCache::default();
        let names = |shoot: &Shoot, cache: &mut NameCache, which, pattern: &str| {
            let window = shoot.window();
            let picked = Picked {
                which: Some(which),
                pattern: pattern.to_owned(),
                ..Picked::new(&window)
            };
            file_names(&Plan::new(&picked, &window, cache))
        };
        assert_eq!(
            names(&shoot, &mut cache, Which::All, "{name}"),
            ["a.jpg", "b.jpg"]
        );
        assert_eq!(
            names(&shoot, &mut cache, Which::All, "{n}"),
            ["001.jpg", "002.jpg"]
        );
        let b = Which::This(shoot.rows[1].key.clone());
        assert_eq!(names(&shoot, &mut cache, b, "{n}"), ["001.jpg"]);
        // The same photos in another order are named again.
        shoot.rows.reverse();
        shoot.show.set_photos(shoot.rows.clone());
        shoot.show.update(&shoot.marks, &shoot.settings.targets);
        assert_eq!(
            names(&shoot, &mut cache, Which::All, "{name}"),
            ["b.jpg", "a.jpg"]
        );
    }

    #[test]
    fn the_order_has_the_size_and_names_chosen() {
        let mut shoot = shoot(&[None, None]);
        shoot.settings.sharpen_raws = false;
        let window = shoot.window();
        let picked = Picked {
            which: Some(Which::All),
            size: SizeChoice::Preset(2),
            from_raf: true,
            if_exists: IfExists::Skip,
            ..Picked::new(&window)
        };
        let order = Plan::new(&picked, &window, &mut NameCache::default())
            .order(&picked, &window)
            .unwrap();
        let export = &order.export;
        assert_eq!(export.long, None);
        assert_eq!(export.quality, 95);
        assert_eq!(export.most_bytes, Some(10_000_000));
        assert!(export.from_raf && !export.sharpen);
        assert_eq!(order.if_exists, IfExists::Skip);
        let files: Vec<_> = order.jobs.iter().map(|job| job.named.file()).collect();
        let export = shoot.root.join("export");
        assert_eq!(
            files,
            [
                export.join("a_under-10-mb.jpg"),
                export.join("b_under-10-mb.jpg")
            ]
        );
    }

    #[test]
    fn each_size_says_how_big_the_first_photo_comes_out() {
        let share = Preset::new("Share", 2048, 85, 0);
        let full = |width, height| FullSize {
            picture: (width, height),
            frame: None,
        };
        assert_eq!(
            size_label("Share", &share, Some(&full(6000, 4000))),
            "Share: 2048 × 1365 px (2.8 MP), quality 85"
        );
        assert_eq!(
            size_label("Share", &share, Some(&full(1000, 1500))),
            "Share: 1000 × 1500 px (1.5 MP), quality 85"
        );
        assert_eq!(
            size_label("Share", &share, None),
            "Share: 2048 px on the long side, quality 85"
        );
        let under = Preset::new("Under 10 MB", 0, 95, 10);
        assert_eq!(
            size_label("Under 10 MB", &under, None),
            "Under 10 MB: full size, quality up to 95, lowered to fit under 10 MB"
        );
    }

    #[test]
    fn the_metadata_line_says_what_is_removed_and_added() {
        let mut settings = Settings::default();
        assert_eq!(
            metadata_line(&settings),
            "Removes the GPS location and serial numbers. Change this in Settings."
        );
        settings.remove_metadata.insert(cerno_core::Metadata::Lens);
        settings.copyright = "© me".to_owned();
        assert_eq!(
            metadata_line(&settings),
            "Removes the GPS location, serial numbers and lens. Adds the copyright line. Change \
             this in Settings."
        );
        settings.remove_metadata.clear();
        settings.artist = "Me".to_owned();
        assert_eq!(
            metadata_line(&settings),
            "Nothing is removed. Adds the artist name and copyright line. Change this in Settings."
        );
    }
}
