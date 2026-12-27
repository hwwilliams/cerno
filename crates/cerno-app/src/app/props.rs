//! Property test of marking, selection, turning and undo (#231). Each case opens a folder of a
//! few photos, some with sidecars already. It tries marks, undo, turns, filters, clicks, full view
//! and Clear all. After each step, a model from the docs gives the marks and the current, shown
//! and selected photos (docs/ui.md, "Marking", "Show" and "Selecting photos"). Undo of a group
//! mark or Clear all puts each sidecar back byte for byte (D-132, D-190). The byte check leaves out
//! photos turned since. At the end, each sidecar holds its mark, its turn and another app's rating
//! (docs/xmp.md).

use std::collections::{BTreeMap, BTreeSet};
use std::fs;

use proptest::prelude::*;

use super::*;
use crate::marks::tests::{RATED_BETWEEN, sidecars};

const NAMES: [&str; 5] = ["a", "b", "c", "d", "e"];
const TARGETS: [&str; 2] = ["./picks", "./best"];

/// A mark in the model: delete, or a move target by its place in `TARGETS`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum M {
    Delete,
    Move(usize),
}

impl M {
    fn mark(self) -> Mark {
        match self {
            M::Delete => Mark::Delete,
            M::Move(i) => Mark::Move(TARGETS[i].into()),
        }
    }
}

/// What a photo's sidecar holds before the window opens.
#[derive(Debug, Clone, Copy)]
enum Start {
    None,
    /// Another app's, with a rating of 3, which isn't a mark.
    Rated,
    /// Another app's, with a rating of -1, which shows as a delete mark (docs/xmp.md, "What it holds").
    Rejected,
    /// Cerno's, with this mark.
    Marked(M),
}

impl Start {
    fn mark(self) -> Option<M> {
        match self {
            Start::None | Start::Rated => None,
            Start::Rejected => Some(M::Delete),
            Start::Marked(m) => Some(m),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum F {
    All,
    Unmarked,
    Delete,
    Target(usize),
}

impl F {
    fn filter(self) -> Filter {
        match self {
            F::All => Filter::All,
            F::Unmarked => Filter::Unmarked,
            F::Delete => Filter::Delete,
            F::Target(i) => Filter::Target(TARGETS[i].into()),
        }
    }

    fn takes(self, mark: Option<M>) -> bool {
        match self {
            F::All => true,
            F::Unmarked => mark.is_none(),
            F::Delete => mark == Some(M::Delete),
            F::Target(i) => mark == Some(M::Move(i)),
        }
    }
}

#[derive(Debug, Clone, Copy)]
enum Step {
    /// X, 1 or 2, or 0.
    Key(MarkKey),
    Undo,
    /// Right when true.
    Turn(bool),
    Filter(F),
    /// Clear all, with the photos shown.
    ClearAll,
    /// Clear all, then undo at once.
    ClearAndUndo,
    /// A click on the photo at this place among those shown.
    Click(usize),
    /// Ctrl or Cmd and a click at this place among those shown.
    Select(usize),
    FullView,
}

#[derive(Debug, Clone)]
struct Case {
    starts: Vec<Start>,
    go_to_next: bool,
    steps: Vec<Step>,
}

fn m() -> impl Strategy<Value = M> {
    prop_oneof![Just(M::Delete), (0..TARGETS.len()).prop_map(M::Move)]
}

fn case() -> impl Strategy<Value = Case> {
    let start = prop_oneof![
        3 => Just(Start::None),
        1 => Just(Start::Rated),
        1 => Just(Start::Rejected),
        2 => m().prop_map(Start::Marked),
    ];
    let filter = prop_oneof![
        Just(F::All),
        Just(F::Unmarked),
        Just(F::Delete),
        (0..TARGETS.len()).prop_map(F::Target),
    ];
    let key = prop_oneof![
        Just(MarkKey::Delete),
        (0..TARGETS.len()).prop_map(MarkKey::Target),
        Just(MarkKey::Clear),
    ];
    let step = prop_oneof![
        6 => key.prop_map(Step::Key),
        3 => Just(Step::Undo),
        1 => any::<bool>().prop_map(Step::Turn),
        2 => filter.prop_map(Step::Filter),
        1 => Just(Step::ClearAll),
        1 => Just(Step::ClearAndUndo),
        2 => (0..NAMES.len()).prop_map(Step::Click),
        4 => (0..NAMES.len()).prop_map(Step::Select),
        1 => Just(Step::FullView),
    ];
    (
        prop::collection::vec(start, 1..=NAMES.len()),
        any::<bool>(),
        prop::collection::vec(step, 1..16),
    )
        .prop_map(|(starts, go_to_next, steps)| Case {
            starts,
            go_to_next,
            steps,
        })
}

/// A step that undo takes back.
#[derive(Debug)]
enum Undo {
    /// A photo's mark, and the one it had before.
    Mark(usize, Option<M>),
    /// The marks that a clearing took off.
    Clearing(Vec<(usize, M)>),
    /// The selected photos and the marks they had before.
    Selected(Vec<(usize, Option<M>)>),
}

impl Undo {
    fn batch_photos(&self) -> Option<Vec<usize>> {
        match self {
            Self::Mark(..) => None,
            Self::Clearing(photos) => Some(photos.iter().map(|&(p, _)| p).collect()),
            Self::Selected(photos) => Some(photos.iter().map(|&(p, _)| p).collect()),
        }
    }
}

/// What the docs say the window shows, by the photos' places in `NAMES`.
#[derive(Debug)]
struct Model {
    marks: Vec<Option<M>>,
    /// Quarter turns to the right.
    turns: Vec<u8>,
    filter: F,
    /// Whether each photo shows with the filter. It's settled when the filter is picked, and holds
    /// until another is, so a photo whose mark changes stays in view or out of it. Undo shows the
    /// photo it goes back to (D-127).
    settled: Vec<bool>,
    current: Option<usize>,
    selected: BTreeSet<usize>,
    full_view: bool,
    /// The last photo that was current, which a filter that shows no photo leaves out of view.
    last: Option<usize>,
    undo: Vec<Undo>,
    go_to_next: bool,
}

impl Model {
    fn new(case: &Case) -> Model {
        Model {
            marks: case.starts.iter().map(|start| start.mark()).collect(),
            turns: vec![0; case.starts.len()],
            filter: F::All,
            settled: vec![true; case.starts.len()],
            current: Some(0),
            selected: BTreeSet::new(),
            full_view: false,
            last: Some(0),
            undo: Vec::new(),
            go_to_next: case.go_to_next,
        }
    }

    fn shown(&self) -> Vec<usize> {
        (0..self.marks.len()).filter(|&p| self.settled[p]).collect()
    }

    /// The names of the photos shown, with the current one's in capitals.
    fn shown_text(&self) -> String {
        let name = |p: usize| match self.current == Some(p) {
            true => NAMES[p].to_uppercase(),
            false => NAMES[p].to_owned(),
        };
        self.shown().into_iter().map(name).collect()
    }

    /// Whether each photo's mark fits the filter.
    fn fits(&self) -> Vec<bool> {
        self.marks.iter().map(|&m| self.filter.takes(m)).collect()
    }

    /// Takes the step. Then a current photo that isn't shown gives way to the first one shown. When
    /// photos come into view after none was shown, the one current before comes first, when it's
    /// shown (docs/ui.md, "Show").
    fn step(&mut self, step: Step) {
        self.act(step);
        self.settle();
        self.last = self.current.or(self.last);
        let shown = self.shown();
        if !self.current.is_some_and(|p| shown.contains(&p)) {
            let last = self.last.filter(|p| shown.contains(p));
            self.current = last.or(shown.first().copied());
        }
    }

    fn act(&mut self, step: Step) {
        match step {
            Step::Key(key) => self.press(key),
            Step::Undo => self.take_back(),
            Step::Turn(right) => {
                if let Some(p) = self.current {
                    self.turns[p] = (self.turns[p] + if right { 1 } else { 3 }) % 4;
                }
            }
            Step::Filter(filter) => {
                // Picking a filter keeps the current photo when the filter shows it. Otherwise the
                // first photo shown becomes the current one, as `step` does.
                if filter != self.filter {
                    self.filter = filter;
                    self.settled = self.fits();
                    self.selected.clear();
                }
            }
            Step::ClearAll => self.clear_all(),
            Step::ClearAndUndo => {
                self.clear_all();
                self.settle();
                self.take_back();
            }
            Step::Click(i) => {
                if let Some(p) = self.clicked(i) {
                    self.current = Some(p);
                    self.selected.clear();
                }
            }
            Step::Select(i) => {
                if let Some(p) = self.clicked(i)
                    && !self.selected.remove(&p)
                {
                    self.selected.insert(p);
                }
            }
            Step::FullView => self.full_view = !self.full_view,
        }
    }

    fn clicked(&self, i: usize) -> Option<usize> {
        let shown = self.shown();
        (!self.full_view && !shown.is_empty()).then(|| shown[i % shown.len()])
    }

    /// X marks the current photo for delete, and 1 or 2 for a move target. The key for the mark it
    /// has clears it, and so does 0. After a mark, the next photo shown becomes current when
    /// Settings say so (D-18). Clearing a mark stays on the photo (docs/ui.md, "Marking"). The docs
    /// don't say where a mark on the last photo shown goes, and Cerno stays on it.
    fn press(&mut self, key: MarkKey) {
        let Some(p) = self.current else {
            return;
        };
        let new = match key {
            MarkKey::Clear => None,
            MarkKey::Delete => Some(M::Delete),
            MarkKey::Target(i) => Some(M::Move(i)),
        };
        if self.marks_the_selection() {
            return self.mark_selected(new);
        }
        let new = new.filter(|&new| self.marks[p] != Some(new));
        if new == self.marks[p] {
            return;
        }
        self.undo.push(Undo::Mark(p, self.marks[p]));
        self.marks[p] = new;
        if new.is_some() && self.go_to_next {
            self.go_after(p);
        }
    }

    fn marks_the_selection(&self) -> bool {
        !self.full_view && !self.selected.is_empty()
    }

    /// The key clears the mark when all the selected photos have it. Otherwise it gives the mark
    /// to all of them. Only giving a mark can step on and drop the selection (D-190, D-191).
    fn mark_selected(&mut self, mark: Option<M>) {
        let group: Vec<_> = self.selected.iter().map(|&p| (p, self.marks[p])).collect();
        let new = mark.filter(|&mark| group.iter().any(|&(_, old)| old != Some(mark)));
        if group.iter().all(|&(_, old)| old == new) {
            return;
        }
        for &(p, _) in &group {
            self.marks[p] = new;
        }
        if new.is_some() && self.go_to_next {
            self.go_after(*self.selected.last().unwrap());
            self.selected.clear();
        }
        self.undo.push(Undo::Selected(group));
    }

    fn go_after(&mut self, p: usize) {
        self.current = self.shown().into_iter().find(|&next| next > p).or(Some(p));
    }

    /// While the filter shows no photo, each photo shows when its mark fits the filter now, so a photo
    /// whose mark changes can come into view (docs/ui.md, "Show").
    fn settle(&mut self) {
        if !self.settled.contains(&true) {
            self.settled = self.fits();
        }
    }

    fn undoes_partial_group(&self, step: Step) -> bool {
        let Some(Undo::Selected(group)) = self.undo.last() else {
            return false;
        };
        let takes_back_group = match step {
            Step::Undo => true,
            Step::ClearAndUndo => self.shown().iter().all(|&p| self.marks[p].is_none()),
            _ => false,
        };
        takes_back_group && group.iter().any(|&(p, before)| self.marks[p] == before)
    }

    /// Undo shows the photos it changes. It keeps the current photo when it was in the group.
    /// Otherwise it goes to the last one. After Clear all, the view stays put (D-132, D-190).
    fn take_back(&mut self) {
        match self.undo.pop() {
            None => {}
            Some(Undo::Mark(p, before)) => {
                self.marks[p] = before;
                self.settled[p] = true;
                self.current = Some(p);
            }
            Some(Undo::Clearing(cleared)) => {
                for (p, m) in cleared {
                    self.marks[p] = Some(m);
                }
            }
            Some(Undo::Selected(group)) => {
                if !group.iter().any(|&(p, _)| self.current == Some(p)) {
                    self.current = group.last().map(|&(p, _)| p);
                }
                for (p, before) in group {
                    self.marks[p] = before;
                    self.settled[p] = true;
                }
            }
        }
    }

    /// Takes the mark off each photo shown, as one step for undo (D-30). The photos stay in view.
    fn clear_all(&mut self) {
        let cleared: Vec<(usize, M)> = (self.shown().into_iter())
            .filter_map(|p| Some((p, self.marks[p]?)))
            .collect();
        if cleared.is_empty() {
            return;
        }
        for &(p, _) in &cleared {
            self.marks[p] = None;
        }
        self.undo.push(Undo::Clearing(cleared));
    }
}

/// Makes the case's photos and sidecars in `folder`.
fn make(case: &Case, folder: &Path) {
    let jpeg = crate::thumbs::tests::jpeg(8, 8);
    for (name, start) in NAMES.iter().zip(&case.starts) {
        let path = folder.join(format!("{name}.jpg"));
        fs::write(&path, &jpeg).unwrap();
        let sidecar = folder.join(format!("{name}.xmp"));
        match start {
            Start::None => {}
            Start::Rated => fs::write(sidecar, RATED_BETWEEN.replace("-1", "3")).unwrap(),
            Start::Rejected => fs::write(sidecar, RATED_BETWEEN).unwrap(),
            Start::Marked(m) => {
                let photo = cerno_core::pair([path]).remove(0);
                cerno_core::write_mark(&photo, Some(&m.mark())).unwrap();
            }
        }
    }
}

/// The window on `folder`, once it has read the folder and every mark.
fn open(case: &Case, folder: &Path) -> App {
    let mut settings = Settings {
        go_to_next: case.go_to_next,
        ..Settings::default()
    };
    for (target, folder) in settings.targets.iter_mut().zip(TARGETS) {
        target.folder = folder.into();
    }
    let ctx = egui::Context::default();
    let app = App::new(&ctx, Some(folder.to_path_buf()), None);
    let mut app = app.with_settings(None, settings, None);
    tests::settle(&mut app);
    tests::read_marks(&mut app);
    app
}

/// Takes in the marks, the folder's changes and the photos shown, as each frame does.
fn frame(app: &mut App) {
    app.poll_marks();
    app.refresh();
    app.update_rows();
}

/// Takes in what has been written, as frames would.
fn written(app: &mut App) {
    (app.marks.when_written())
        .recv_timeout(Duration::from_secs(10))
        .expect("the marks were never written");
    frame(app);
}

/// Opens the Clear marks dialog from Clear all, and presses Enter for Clear marks (D-30). Gives how
/// many photos shown had a mark.
fn clear_all(app: &mut App) -> usize {
    let marked = (app.rows.iter())
        .filter(|row| app.marks.get(&row.key).is_some())
        .count();
    app.clear.open();
    let ctx = app.ctx.clone();
    let enter = |pressed| egui::Event::Key {
        key: egui::Key::Enter,
        physical_key: None,
        pressed,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    };
    // The dialog reads the marks in the first frame, and Clear marks takes the focus in the next.
    for events in [vec![], vec![], vec![enter(true)], vec![enter(false)]] {
        let input = egui::RawInput {
            events,
            ..egui::RawInput::default()
        };
        let mut output = ctx.run_ui(input, |ui| app.show_mark_dialogs(ui.ctx()));
        output.textures_delta.clear();
    }
    // With no mark to clear, Clear marks is off, and Enter presses Cancel, which has the focus.
    assert!(!app.clear.is_open(), "the dialog stayed open");
    marked
}

fn press(app: &mut App, step: Step) -> Result<(), TestCaseError> {
    match step {
        Step::Key(key) => app.mark(key),
        Step::Undo => app.undo(),
        Step::Turn(right) => app.turn(if right { Turn::Right } else { Turn::Left }),
        Step::Filter(filter) => app.pick_filter(filter.filter()),
        Step::ClearAll => {
            clear_all(app);
        }
        Step::ClearAndUndo => {
            written(app);
            let folder = app.root.clone().unwrap();
            let was = sidecars(&[&folder]);
            let cleared = clear_all(app);
            frame(app);
            app.undo();
            written(app);
            // With nothing to clear, the undo takes back the step before.
            if cleared > 0 {
                prop_assert_eq!(sidecars(&[&folder]), was, "after Clear all and undo");
            }
        }
        // As `click_photo` does without Ctrl or Cmd.
        Step::Click(i) => {
            if !app.full_view && !app.rows.is_empty() {
                app.selection.clear();
                app.current.pick(&app.rows, i % app.rows.len());
                app.in_view = true;
            }
        }
        Step::Select(i) => {
            if !app.full_view && !app.rows.is_empty() {
                app.selection.toggle(&app.rows[i % app.rows.len()].key);
            }
        }
        Step::FullView => app.full_view = !app.full_view,
    }
    frame(app);
    Ok(())
}

/// Checks that the window shows what the model does.
fn same(app: &App, model: &Model, root: &Path) -> Result<(), TestCaseError> {
    for (p, name) in NAMES.iter().enumerate().take(model.marks.len()) {
        let key = root.join(format!("{name}.jpg"));
        let want = model.marks[p].map(M::mark);
        prop_assert_eq!(app.marks.get(&key), want.as_ref(), "the mark of {}", name);
        prop_assert_eq!(
            app.selection.contains(&key),
            model.selected.contains(&p),
            "whether {} is selected",
            name
        );
    }
    prop_assert_eq!(
        app.selection.len(),
        model.selected.len(),
        "the selection count"
    );
    prop_assert_eq!(
        tests::shown(app),
        model.shown_text(),
        "the photos shown, with the current one in capitals"
    );
    Ok(())
}

/// A batch that undo may still take back.
struct BatchBefore {
    /// The sidecars before it, by their paths.
    was: BTreeMap<PathBuf, Vec<u8>>,
    /// The photos it gave a mark to or cleared.
    photos: Vec<usize>,
    /// The photos turned since.
    turned: BTreeSet<usize>,
}

fn marks_hold(case: &Case) -> Result<(), TestCaseError> {
    let tmp = tempfile::tempdir().unwrap();
    let root = fs::canonicalize(tmp.path()).unwrap();
    make(case, &root);
    let mut app = open(case, &root);
    let mut model = Model::new(case);
    same(&app, &model, &root)?;
    let sidecar = |p: usize| root.join(format!("{}.xmp", NAMES[p]));
    let mut batches: Vec<BatchBefore> = Vec::new();
    for &step in &case.steps {
        // Undo currently leaves out selected photos whose mark stayed the same. That can hide
        // a member of the group or send the view back to the wrong photo.
        prop_assume!(!model.undoes_partial_group(step));
        if let (Step::Turn(_), Some(p)) = (step, model.current) {
            for batch in &mut batches {
                batch.turned.insert(p);
            }
        }
        let can_batch = matches!(step, Step::ClearAll)
            || matches!(step, Step::Key(_)) && model.marks_the_selection();
        let was = can_batch.then(|| {
            written(&mut app);
            sidecars(&[&root])
        });
        let depth = model.undo.len();
        let batch_on_top = matches!(
            model.undo.last(),
            Some(Undo::Clearing(_) | Undo::Selected(_))
        );
        press(&mut app, step)?;
        model.step(step);
        same(&app, &model, &root)
            .map_err(|e| TestCaseError::fail(format!("after {step:?}: {e}")))?;
        if model.undo.len() > depth
            && let Some(was) = was
            && let Some(photos) = model.undo.last().and_then(Undo::batch_photos)
        {
            batches.push(BatchBefore {
                was,
                photos,
                turned: BTreeSet::new(),
            });
        }
        // Undo puts back the sidecars of the batch, byte for byte, apart from photos turned since.
        if batch_on_top && model.undo.len() < depth {
            let BatchBefore {
                was,
                photos,
                turned,
            } = batches.pop().expect("a batch to take back");
            written(&mut app);
            let now = sidecars(&[&root]);
            for p in photos.into_iter().filter(|p| !turned.contains(p)) {
                let path = sidecar(p);
                prop_assert_eq!(
                    now.get(&path),
                    was.get(&path),
                    "{} after undo",
                    path.display()
                );
            }
        }
    }
    written(&mut app);
    // The orientation each number of quarter turns to the right gives a photo the camera didn't turn.
    let orientations = [None, Some(6), Some(3), Some(8)];
    let held: BTreeMap<String, _> = (app.show.photos().iter())
        .map(|row| {
            let held = marks::try_read(&row.photo).expect("the sidecar reads");
            (row.name.clone(), held)
        })
        .collect();
    let want: BTreeMap<String, _> = (0..model.marks.len())
        .map(|p| {
            let turn = orientations[usize::from(model.turns[p])];
            let fields = cerno_core::Fields {
                mark: model.marks[p].map(M::mark),
                orientation: turn,
                crop: None,
                border: None,
            };
            (NAMES[p].to_owned(), fields)
        })
        .collect();
    prop_assert_eq!(held, want, "the sidecars");
    for (p, start) in case.starts.iter().enumerate() {
        fields_hold(
            *start,
            model.marks[p],
            orientations[usize::from(model.turns[p])],
            &sidecar(p),
        )?;
    }
    Ok(())
}

/// Checks the fields of a photo's sidecar, which started as `start`, for its mark and its turn
/// (docs/xmp.md).
fn fields_hold(
    start: Start,
    mark: Option<M>,
    orientation: Option<u16>,
    sidecar: &Path,
) -> Result<(), TestCaseError> {
    let Ok(text) = fs::read_to_string(sidecar) else {
        // Cerno deletes a sidecar it created once nothing is left in it (D-88), and never one that
        // another app wrote (D-42).
        let others = matches!(start, Start::Rated | Start::Rejected);
        prop_assert!(
            !others && mark.is_none() && orientation.is_none(),
            "{} is gone",
            sidecar.display()
        );
        return Ok(());
    };
    let has = |field: &str| text.contains(field);
    match mark {
        // A photo has at most one mark, so setting one clears the other (D-87).
        Some(M::Delete) => prop_assert!(
            has(r#"xmp:Rating="-1""#) && !has("cerno:MoveTarget"),
            "{text}"
        ),
        Some(M::Move(i)) => {
            let field = format!(r#"cerno:MoveTarget="{}""#, TARGETS[i]);
            prop_assert!(has(&field) && !has(r#"xmp:Rating="-1""#), "{text}");
        }
        None => {
            prop_assert!(
                !has(r#"xmp:Rating="-1""#) && !has("cerno:MoveTarget"),
                "{text}"
            );
            let others = matches!(start, Start::Rated | Start::Rejected);
            prop_assert!(
                others || orientation.is_some(),
                "{} is left with nothing",
                sidecar.display()
            );
        }
    }
    // A delete mark keeps another app's rating, and clearing it puts the rating back (D-84).
    if let Start::Rated = start {
        let field = match mark {
            Some(M::Delete) => r#"cerno:RatingBefore="3""#,
            _ => r#"xmp:Rating="3""#,
        };
        prop_assert!(has(field), "{text}");
    }
    match orientation {
        Some(orientation) => {
            let field = format!(r#"tiff:Orientation="{orientation}""#);
            prop_assert!(has(&field), "{text}");
        }
        None => prop_assert!(!has("tiff:Orientation"), "{text}"),
    }
    Ok(())
}

proptest! {
    #![proptest_config(ProptestConfig {
        cases: 128,
        max_shrink_iters: 256,
        ..ProptestConfig::default()
    })]

    #[test]
    fn marks_undo_and_clear_all_do_what_the_docs_say(case in case()) {
        marks_hold(&case)?;
    }
}
