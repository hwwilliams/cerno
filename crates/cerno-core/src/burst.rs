//! Finds the bursts and brackets among a folder's photos, by the number the camera gives each frame
//! (D-99).

use crate::pairing::Photo;

/// Photos that follow each other in a folder, and are one burst or may turn out to be.
#[derive(Debug, PartialEq, Eq)]
pub struct Run<'a> {
    pub photos: Vec<&'a Photo>,
    /// Whether they are one burst or bracket. Otherwise some of their numbers haven't been read yet, and
    /// those decide it.
    pub is_burst: bool,
}

/// The bursts among the `photos` of one folder, in the folder's order, and the photos that may be in
/// one once more numbers are read. `number` gives a photo's `ShotDetails::sequence`, with a 0 for a
/// photo that has none, or None when it hasn't been read yet.
///
/// A frame numbered 1 starts a burst. The next photo joins it when its number is higher than the one
/// before, so a burst with frames missing is still one. A frame on its own isn't a burst. A duplicate
/// (D-72) is passed over, since it repeats a number.
pub fn bursts<'a>(photos: &'a [Photo], number: impl Fn(&Photo) -> Option<u32>) -> Vec<Run<'a>> {
    let mut runs: Vec<Vec<(&Photo, Option<u32>)>> = Vec::new();
    for photo in photos.iter().filter(|photo| !photo.is_duplicate()) {
        let frame = (photo, number(photo));
        match runs.last_mut() {
            Some(run) if run.last().is_some_and(|last| may_follow(last.1, frame.1)) => {
                run.push(frame);
            }
            _ => runs.push(vec![frame]),
        }
    }
    runs.into_iter()
        .filter_map(|run| {
            let is_known = run.iter().all(|(_, number)| number.is_some());
            let is_burst = is_known && run[0].1 == Some(1) && run.len() > 1;
            (is_burst || !is_known).then(|| Run {
                photos: run.into_iter().map(|(photo, _)| photo).collect(),
                is_burst,
            })
        })
        .collect()
}

/// Whether a frame numbered `next` can be in the same burst as the one `before` it. One that hasn't
/// been read may have any number.
fn may_follow(before: Option<u32>, next: Option<u32>) -> bool {
    match (before, next) {
        (Some(before), Some(next)) => before > 0 && next > before,
        (Some(before), None) => before > 0,
        (None, Some(next)) => next > 1,
        (None, None) => true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    /// The runs among photos with these numbers, each as the places of its photos. A photo that hasn't
    /// been read is a None.
    fn runs(numbers: &[Option<u32>]) -> (Vec<Vec<usize>>, Vec<Vec<usize>>) {
        let files = (0..numbers.len()).map(|i| PathBuf::from(format!("/s/{i:03}.jpg")));
        let photos = crate::pair(files);
        let at = |photo: &Photo| photos.iter().position(|p| p == photo).unwrap();
        let (bursts, unread): (Vec<_>, Vec<_>) = bursts(&photos, |photo| numbers[at(photo)])
            .into_iter()
            .partition(|run| run.is_burst);
        let places = |runs: Vec<Run>| {
            let places = |run: Run| run.photos.into_iter().map(at).collect();
            runs.into_iter().map(places).collect()
        };
        (places(bursts), places(unread))
    }

    /// The bursts among photos with these numbers, all read.
    fn all_read(numbers: &[u32]) -> Vec<Vec<usize>> {
        let numbers: Vec<_> = numbers.iter().copied().map(Some).collect();
        let (bursts, unread) = runs(&numbers);
        assert!(unread.is_empty());
        bursts
    }

    #[test]
    fn a_burst_goes_on_while_the_numbers_rise() {
        assert_eq!(all_read(&[0, 1, 2, 3, 0]), [[1, 2, 3]]);
        assert_eq!(all_read(&[1, 2, 1, 2]), [[0, 1], [2, 3]]);
        assert_eq!(all_read(&[1, 3]), [[0, 1]], "a frame is missing");
        assert_eq!(all_read(&[1, 2, 2]), [[0, 1]]);
        let long: Vec<u32> = (1..=200).collect();
        assert_eq!(all_read(&long), [(0..200).collect::<Vec<_>>()]);
    }

    #[test]
    fn single_shots_and_lone_frames_are_no_burst() {
        for numbers in [&[][..], &[0, 0, 0], &[1], &[1, 1, 0], &[0, 2, 3]] {
            assert!(all_read(numbers).is_empty(), "{numbers:?}");
        }
    }

    #[test]
    fn a_burst_is_told_only_once_all_that_decides_it_is_read() {
        let (one, two, three) = (Some(1), Some(2), Some(3));
        // The photo after it may still join.
        assert_eq!(runs(&[one, two, None]), (vec![], vec![vec![0, 1, 2]]));
        assert_eq!(runs(&[one, None, three]), (vec![], vec![vec![0, 1, 2]]));
        assert_eq!(runs(&[None, two]), (vec![], vec![vec![0, 1]]));
        // Whatever the unread one has, it's not in the bursts beside it.
        let (bursts, unread) = runs(&[None, one, two, Some(0), None]);
        assert_eq!(bursts, [[1, 2]]);
        assert_eq!(unread, [[0], [4]]);
    }

    #[test]
    fn a_duplicate_is_in_no_burst_and_ends_none() {
        let files = ["/s/a.jpg", "/s/b.JPG", "/s/b.jpg", "/s/c.jpg"];
        let photos = crate::pair(files.map(PathBuf::from));
        let number = |photo: &Photo| match photo.base().to_str().unwrap() {
            "a" => Some(1),
            "b" => Some(2),
            _ => Some(3),
        };
        let found = bursts(&photos, number);
        let [run] = &found[..] else {
            panic!("{found:?}")
        };
        assert!(run.is_burst);
        assert_eq!(run.photos.len(), 3);
        assert!(run.photos.iter().all(|photo| !photo.is_duplicate()));
    }

    /// Run with `cargo test -- --ignored`.
    #[test]
    #[ignore]
    fn the_bracketed_samples_form_bursts_and_single_shots_dont() {
        let photos = crate::details::tests::samples();
        let number =
            |photo: &Photo| Some(crate::shot_details(photo).unwrap().sequence.unwrap_or(0));
        let found: Vec<Vec<_>> = bursts(&photos, number)
            .iter()
            .map(|run| {
                run.photos
                    .iter()
                    .map(|p| p.base().to_str().unwrap())
                    .collect()
            })
            .collect();
        // The frame between each two is missing.
        let expected = [["0022", "0024"], ["0032", "0034"]];
        assert_eq!(
            found,
            expected.map(|run| run.map(|n| format!("2026-12-20_{n}")))
        );
    }
}
