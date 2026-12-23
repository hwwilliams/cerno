//! Finds the bursts and brackets among a folder's photos, by the numbers the camera gives each
//! frame (D-99).

use crate::details::Frame;
use crate::pairing::Photo;

/// Photos that follow each other in a folder, and are one burst or may turn out to be.
#[derive(Debug, PartialEq, Eq)]
pub struct Run<'a> {
    pub photos: Vec<&'a Photo>,
    /// Whether they are one burst or bracket. Otherwise a photo that decides it hasn't been read yet.
    pub is_burst: bool,
}

/// The bursts among the `photos` of one folder, in the folder's order, and the photos that may be in
/// one once more of them are read. `frame` gives a photo's `ShotDetails::frame`, or None when it hasn't
/// been read yet.
///
/// The next photo joins a burst when its number is higher than the one before, unless the camera's
/// image count shows that it's from a later burst. So a burst with frames missing is still one, its
/// first frame too. A frame on its own isn't a burst. A duplicate (D-72) is passed over, since it
/// repeats a number.
pub fn bursts<'a>(
    photos: &'a [Photo],
    frame: impl Fn(&Photo) -> Option<Option<Frame>>,
) -> Vec<Run<'a>> {
    let photos = photos.iter().filter(|photo| !photo.is_duplicate());
    let frames: Vec<_> = photos.map(|photo| (photo, frame(photo))).collect();
    let runs = frames.chunk_by(|(_, before), (_, next)| may_follow(*before, *next));
    // A photo on its own can't be in a burst, whatever its number turns out to be.
    let runs = runs.filter(|run| run.len() > 1);
    runs.map(|run| Run {
        photos: run.iter().map(|(photo, _)| *photo).collect(),
        is_burst: run.iter().all(|(_, frame)| frame.is_some()),
    })
    .collect()
}

/// Whether the photo `next` can be in the same burst as the one `before` it. One that hasn't been read
/// may have any number.
fn may_follow(before: Option<Option<Frame>>, next: Option<Option<Frame>>) -> bool {
    match (before, next) {
        (Some(None), _) | (_, Some(None)) => false,
        (Some(Some(before)), Some(Some(next))) => is_later_frame(before, next),
        (None, Some(Some(next))) => next.number > 1,
        (_, None) => true,
    }
}

/// Whether `next` is a later frame of the burst that `before` is in. The camera's image count goes up
/// by one with each photo, so by a frame of another burst it has gone up by that frame's number or
/// more. A camera that doesn't write it can't tell the two apart when the numbers go on rising.
fn is_later_frame(before: Frame, next: Frame) -> bool {
    let taken = next.taken_since(before);
    next.number > before.number && taken.is_none_or(|taken| taken < next.number)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    /// A frame with this number and image count. A single shot has a 0.
    fn frame(number: u32, image_count: Option<u32>) -> Option<Frame> {
        (number > 0).then_some(Frame {
            number,
            image_count,
        })
    }

    /// The runs among photos with these frames, each as the places of its photos. A photo that hasn't
    /// been read is a None.
    fn runs(frames: &[Option<Option<Frame>>]) -> (Vec<Vec<usize>>, Vec<Vec<usize>>) {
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

    /// The bursts among photos with these numbers, all read, of a camera that doesn't write its image
    /// count.
    fn all_read(numbers: &[u32]) -> Vec<Vec<usize>> {
        all_known(numbers.iter().map(|number| frame(*number, None)))
    }

    /// The bursts among photos with these numbers and image counts, all read.
    fn all_counted(frames: &[(u32, u32)]) -> Vec<Vec<usize>> {
        all_known(
            frames
                .iter()
                .map(|&(number, count)| frame(number, Some(count))),
        )
    }

    fn all_known(frames: impl Iterator<Item = Option<Frame>>) -> Vec<Vec<usize>> {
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
        // One that skips a count, though not by as much as a later burst would.
        assert_eq!(all_counted(&[(2, 12), (3, 14)]), [[0, 1]]);
        // The count is an earlier one.
        assert_eq!(all_counted(&[(1, 20), (2, 19)]), [[0; 0]; 0]);
        // A camera that counts a burst as one photo.
        assert_eq!(all_counted(&[(1, 11), (2, 11), (3, 11)]), [[0, 1, 2]]);
        // Without a count, nothing tells them apart.
        assert_eq!(all_read(&[1, 2, 3, 4, 5]), [[0, 1, 2, 3, 4]]);
    }

    #[test]
    fn single_shots_and_lone_frames_are_no_burst() {
        for numbers in [&[][..], &[0, 0, 0], &[1], &[1, 1, 0], &[0, 2, 0], &[3, 2]] {
            assert!(all_read(numbers).is_empty(), "{numbers:?}");
        }
    }

    #[test]
    fn a_burst_is_told_only_once_all_that_decides_it_is_read() {
        let [none, one, two, three] = [0, 1, 2, 3].map(|n| Some(frame(n, None)));
        // The photo after it may still join.
        assert_eq!(runs(&[one, two, None]), (vec![], vec![vec![0, 1, 2]]));
        assert_eq!(runs(&[one, None, three]), (vec![], vec![vec![0, 1, 2]]));
        assert_eq!(runs(&[None, two]), (vec![], vec![vec![0, 1]]));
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
        let found = bursts(&photos, |photo| Some(frame(number(photo), None)));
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
            Some(details.frame)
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
