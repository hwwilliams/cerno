//! Finds the bursts and brackets among a folder's photos, by the numbers the camera gives each
//! frame (D-99).

use crate::details::{Frame, IMAGE_COUNT_MAX};
use crate::pairing::Photo;

/// Photos that follow each other in a folder, and are one burst or may turn out to be.
#[derive(Debug, PartialEq, Eq)]
pub struct Run<'a> {
    pub photos: Vec<&'a Photo>,
    /// Whether they are one burst or bracket. Otherwise a photo that decides it hasn't been read yet.
    pub is_burst: bool,
}

/// The bursts among the `photos` of one folder, in the folder's order, and the photos that may be in
/// one once more of them are read. `frame` gives a photo's `ShotDetails::frame`, with a number of 0 for
/// a photo that has none, or None when it hasn't been read yet.
///
/// The next photo joins a burst when its number is higher than the one before, unless the camera's
/// image count shows that it's from a later burst. So a burst with frames missing is still one, its
/// first frame too. A frame on its own isn't a burst. A duplicate (D-72) is passed over, since it
/// repeats a number.
///
/// A photo with a number that isn't higher, or with none, ends the burst. When the burst goes on after
/// that, as after an edited copy of a frame, the frames there are in no burst.
pub fn bursts<'a>(photos: &'a [Photo], frame: impl Fn(&Photo) -> Option<Frame>) -> Vec<Run<'a>> {
    let photos = photos.iter().filter(|photo| !photo.is_duplicate());
    let frames: Vec<_> = photos.map(|photo| (photo, frame(photo))).collect();
    let mut runs = Vec::new();
    // The last frame before the run, past any single shots. None when it hasn't been read.
    let mut before = Some(Frame::default());
    for run in frames.chunk_by(|(_, before), (_, next)| may_follow(*before, *next)) {
        let goes_on = match (before, run[0].1) {
            (_, Some(first)) if first.number <= 1 => Some(false),
            (Some(before), Some(first)) => Some(is_same_burst(before, first)),
            _ => None,
        };
        let is_known = goes_on.is_some() && run.iter().all(|(_, frame)| frame.is_some());
        let is_burst = is_known && goes_on == Some(false);
        // A photo on its own can't be in a burst, whatever its number turns out to be.
        if run.len() > 1 && (is_burst || !is_known) {
            let photos = run.iter().map(|(photo, _)| *photo).collect();
            runs.push(Run { photos, is_burst });
        }
        let is_single = |frame: &Option<Frame>| frame.is_some_and(|frame| frame.number == 0);
        if let Some((_, last)) = run.iter().rfind(|(_, frame)| !is_single(frame)) {
            before = *last;
        }
    }
    runs
}

/// Whether the photo `next` can be in the same burst as the one `before` it. One that hasn't been read
/// may have any number.
fn may_follow(before: Option<Frame>, next: Option<Frame>) -> bool {
    match (before, next) {
        (Some(before), Some(next)) => next.number > before.number && is_same_burst(before, next),
        (Some(before), None) => before.number > 0,
        (None, Some(next)) => next.number > 1,
        (None, None) => true,
    }
}

/// Whether two frames can be from one burst, `next` being the later one or a copy of `before`. The
/// camera's image count goes up by one with each frame, so between two bursts it goes up by more than
/// their numbers do. It can't tell when a camera doesn't write it.
fn is_same_burst(before: Frame, next: Frame) -> bool {
    if before.number == 0 || next.number < before.number {
        return false;
    }
    let (Some(count), Some(next_count)) = (before.image_count, next.image_count) else {
        return true;
    };
    let taken = next_count.wrapping_sub(count) & IMAGE_COUNT_MAX;
    taken <= next.number - before.number
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    /// A frame of a camera that doesn't write its image count.
    fn numbered(number: u32) -> Frame {
        Frame {
            number,
            image_count: None,
        }
    }

    /// The runs among photos with these frames, each as the places of its photos. A photo that hasn't
    /// been read is a None.
    fn runs(frames: &[Option<Frame>]) -> (Vec<Vec<usize>>, Vec<Vec<usize>>) {
        let files = (0..frames.len()).map(|i| PathBuf::from(format!("/s/{i:03}.jpg")));
        let photos = crate::pair(files);
        let at = |photo: &Photo| photos.iter().position(|p| p == photo).unwrap();
        let (bursts, unread): (Vec<_>, Vec<_>) = bursts(&photos, |photo| frames[at(photo)])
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
        all_known(numbers.iter().copied().map(numbered))
    }

    /// The bursts among photos with these numbers and image counts, all read.
    fn all_counted(frames: &[(u32, u32)]) -> Vec<Vec<usize>> {
        all_known(frames.iter().map(|&(number, count)| Frame {
            number,
            image_count: Some(count),
        }))
    }

    fn all_known(frames: impl Iterator<Item = Frame>) -> Vec<Vec<usize>> {
        let (bursts, unread) = runs(&frames.map(Some).collect::<Vec<_>>());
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
    fn a_burst_without_its_first_frame_is_still_one() {
        assert_eq!(all_read(&[0, 2, 3, 5]), [[1, 2, 3]]);
        assert_eq!(all_read(&[1, 2, 3, 2, 3]), [vec![0, 1, 2], vec![3, 4]]);
        assert_eq!(all_counted(&[(2, 11), (3, 12)]), [[0, 1]]);
    }

    #[test]
    fn the_image_count_tells_a_burst_from_the_one_after_it() {
        // Frames 1 to 3 of the later burst are gone, so the numbers go on.
        let later = [(1, 11), (2, 12), (3, 13), (4, 17), (5, 18)];
        assert_eq!(all_counted(&later), [vec![0, 1, 2], vec![3, 4]]);
        // Frame 3 of the one burst is gone too.
        assert_eq!(all_counted(&[(2, 12), (4, 17)]), [[0; 0]; 0]);
        assert_eq!(all_counted(&[(1, 11), (4, 14)]), [[0, 1]]);
        // The count starts over.
        let over = [(1, 0x7fff), (2, 0), (3, 1), (4, 5), (5, 6)];
        assert_eq!(all_counted(&over), [vec![0, 1, 2], vec![3, 4]]);
        // A camera that counts a burst as one photo.
        assert_eq!(all_counted(&[(1, 11), (2, 11), (3, 11)]), [[0, 1, 2]]);
        // Without a count, nothing tells them apart.
        assert_eq!(all_read(&[1, 2, 3, 4, 5]), [[0, 1, 2, 3, 4]]);
    }

    #[test]
    fn a_burst_ends_at_a_copy_of_a_frame() {
        let copies = [
            // It keeps the camera's numbers, or loses them.
            [(1, 11), (2, 12), (2, 12), (3, 13), (4, 14)],
            [(1, 11), (2, 12), (0, 0), (3, 13), (4, 14)],
        ];
        for frames in copies {
            assert_eq!(all_counted(&frames), [[0, 1]], "{frames:?}");
            assert_eq!(all_read(&frames.map(|(number, _)| number)), [[0, 1]]);
        }
        // A single shot in the same place is before another burst.
        let single = [(1, 11), (2, 12), (0, 13), (3, 16), (4, 17)];
        assert_eq!(all_counted(&single), [[0, 1], [3, 4]]);
    }

    #[test]
    fn single_shots_and_lone_frames_are_no_burst() {
        for numbers in [&[][..], &[0, 0, 0], &[1], &[1, 1, 0], &[0, 2, 0], &[3, 2]] {
            assert!(all_read(numbers).is_empty(), "{numbers:?}");
        }
    }

    #[test]
    fn a_burst_is_told_only_once_all_that_decides_it_is_read() {
        let [none, one, two, three] = [0, 1, 2, 3].map(|n| Some(numbered(n)));
        // The photo after it may still join.
        assert_eq!(runs(&[one, two, None]), (vec![], vec![vec![0, 1, 2]]));
        assert_eq!(runs(&[one, None, three]), (vec![], vec![vec![0, 1, 2]]));
        assert_eq!(runs(&[None, two]), (vec![], vec![vec![0, 1]]));
        // The burst may go on from the unread one.
        assert_eq!(runs(&[None, none, two, three]), (vec![], vec![vec![2, 3]]));
        // Whatever these unread ones have, they're in no burst.
        let (bursts, unread) = runs(&[None, one, two, none, None]);
        assert_eq!(bursts, [[1, 2]]);
        assert!(unread.is_empty(), "{unread:?}");
    }

    #[test]
    fn a_duplicate_is_in_no_burst_and_ends_none() {
        let files = ["/s/a.jpg", "/s/b.JPG", "/s/b.jpg", "/s/c.jpg"];
        let photos = crate::pair(files.map(PathBuf::from));
        let number = |photo: &Photo| match photo.base().to_str().unwrap() {
            "a" => 1,
            "b" => 2,
            _ => 3,
        };
        let found = bursts(&photos, |photo| Some(numbered(number(photo))));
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
        let frame = |photo: &Photo| {
            let details = crate::shot_details(photo).unwrap();
            Some(details.frame.unwrap_or_default())
        };
        let found: Vec<Vec<_>> = bursts(&photos, frame)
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
