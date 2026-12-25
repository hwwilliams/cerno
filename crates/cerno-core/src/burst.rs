//! Finds the bursts and brackets among a folder's photos, by the numbers the camera gives each
//! frame (D-99).

use crate::details::Frame;
use crate::pairing::Photo;

/// Photos that follow each other in a folder, and are one burst or may turn out to be.
#[derive(Debug, PartialEq, Eq)]
pub struct Run<'a> {
    pub photos: Vec<Member<'a>>,
    /// Whether they are one burst or bracket. Otherwise a photo that decides it hasn't been read yet.
    pub is_burst: bool,
}

/// A photo in a run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Member<'a> {
    pub photo: &'a Photo,
    /// It's an edited copy of the frame before it (D-131).
    pub is_copy: bool,
}

/// What's known of a photo's `ShotDetails::frame`. None when it hasn't been read yet.
type Known = Option<Option<Frame>>;

/// The bursts among the `photos` of one folder, in the folder's order, and the photos that may be in
/// one once more of them are read. `frame` gives a photo's `ShotDetails::frame`, or None when it hasn't
/// been read yet.
///
/// The next photo joins a burst when its number is higher than the one before, unless the camera's
/// image count shows that it's from a later burst. So a burst with frames missing is still one, its
/// first frame too. It carries on past an edited copy of a frame. A frame on its own isn't a burst,
/// even with a copy. A duplicate (D-72) is passed over, since it repeats a number, and so is
/// a view-only file (D-180).
pub fn bursts<'a>(photos: &'a [Photo], frame: impl Fn(&Photo) -> Known) -> Vec<Run<'a>> {
    let members = members(photos.iter().filter(|photo| photo.can_be_marked()), frame);
    let runs =
        members.chunk_by(|(_, before), (next, frame)| next.is_copy || may_follow(*before, *frame));
    // A frame on its own can't be in a burst, whatever its number turns out to be.
    let runs = runs.filter(|run| run.iter().filter(|(member, _)| !member.is_copy).count() > 1);
    runs.map(|run| Run {
        photos: run.iter().map(|(member, _)| *member).collect(),
        is_burst: run.iter().all(|(_, frame)| frame.is_some()),
    })
    .collect()
}

/// Tells which `photos` are edited copies, each of the nearest photo before it that isn't a copy. Each
/// comes with the frame that the photo after it has to follow.
fn members<'a>(
    photos: impl Iterator<Item = &'a Photo>,
    frame: impl Fn(&Photo) -> Known,
) -> Vec<(Member<'a>, Known)> {
    let mut members: Vec<(Member, Known)> = Vec::new();
    // The photos that the next one may be a copy of: the last that isn't a copy, and those after it that
    // may not be one either.
    let mut originals: Vec<(&Photo, Known)> = Vec::new();
    for photo in photos {
        let own = frame(photo);
        let mut answers = originals.iter().map(|&(original, of)| {
            if is_named_after(photo, original) {
                is_copy(of, own)
            } else {
                Some(false)
            }
        });
        let first = answers.next().unwrap_or(Some(false));
        // It's known only when it's the same for each of them.
        let is_copy = first.filter(|_| answers.all(|answer| answer == first));
        if is_copy == Some(false) {
            originals.clear();
        }
        if is_copy != Some(true) {
            originals.push((photo, own));
        }
        let frame = match is_copy {
            Some(false) => own,
            // The burst goes on from the frame before the copy.
            Some(true) => members.last().and_then(|(_, before)| *before),
            // One that may be a copy or a frame is as good as unread.
            None => None,
        };
        let is_copy = is_copy == Some(true);
        members.push((Member { photo, is_copy }, frame));
    }
    members
}

/// Whether a photo with the frame `own`, named after one with the frame `of`, is an edited copy of it. A
/// copy has the same frame, or none when the editor left the maker notes out. One with another frame is
/// a photo of its own, as when the camera's files were renamed to "beach", "beach-1" and so on. None
/// when that isn't known yet.
fn is_copy(of: Known, own: Known) -> Option<bool> {
    match (of, own) {
        (_, Some(None)) => Some(true),
        (Some(of), Some(Some(own))) => Some(of.is_some_and(|of| is_same_frame(of, own))),
        _ => None,
    }
}

/// Whether the photo's name is that of `original` with more after it, such as "DSCF0002-edit". A digit
/// right after it makes another number.
fn is_named_after(photo: &Photo, original: &Photo) -> bool {
    let [name, original] = [photo, original].map(|photo| photo.base().as_encoded_bytes());
    let more = name.strip_prefix(original).and_then(<[u8]>::first);
    more.is_some_and(|c| !c.is_ascii_digit())
}

/// Whether two photos are of one frame.
fn is_same_frame(a: Frame, b: Frame) -> bool {
    a.number == b.number && b.taken_since(a).is_none_or(|taken| taken == 0)
}

/// Whether the photo `next` can be in the same burst as the one `before` it. One that hasn't been read
/// may have any number.
fn may_follow(before: Known, next: Known) -> bool {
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
mod props;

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
            let places = |run: Run| run.photos.iter().map(|member| at(member.photo)).collect();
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
    fn a_duplicate_or_a_gif_is_in_no_burst_and_ends_none() {
        let files = ["/s/a.jpg", "/s/b.JPG", "/s/b.gif", "/s/b.jpg", "/s/c.jpg"];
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
        assert!(run.photos.iter().all(|m| m.photo.can_be_marked()));
    }

    /// The runs among photos with these names and frames, in the order of their names. Each photo is
    /// given by its name, with a "+" after a copy's, and a run that may not be a burst starts with a "?".
    fn named(photos: &[(&str, Known)]) -> Vec<String> {
        let files = photos.iter().map(|(name, _)| format!("/s/{name}.jpg"));
        let paired = crate::pair(files.map(PathBuf::from));
        let name = |photo: &Photo| photo.base().to_str().unwrap().to_owned();
        let known = |photo: &Photo| photos.iter().find(|p| p.0 == name(photo)).unwrap().1;
        let runs = bursts(&paired, known).into_iter().map(|run| {
            let photos = run.photos.iter();
            let names = photos.map(|m| name(m.photo) + if m.is_copy { "+" } else { "" });
            let start = if run.is_burst { "" } else { "?" };
            start.to_owned() + &names.collect::<Vec<_>>().join(" ")
        });
        runs.collect()
    }

    #[test]
    fn a_burst_carries_on_past_an_edited_copy() {
        let counted = |number| Some(frame(number, Some(10 + number)));
        let [one, two, three] = [1, 2, 3].map(counted);
        // The copy has its frame's numbers, only one of them, or none.
        for copy in [two, Some(frame(2, None)), Some(None)] {
            for name in ["a2-edit", "a2 (1)", "a2_v2", "a2b"] {
                let photos = [("a1", one), ("a2", two), (name, copy), ("a3", three)];
                assert_eq!(named(&photos), [format!("a1 a2 {name}+ a3")]);
            }
        }
        // At either end, and two of one frame.
        let photos = [
            ("a1", one),
            ("a1-bw", one),
            ("a1-edit", Some(None)),
            ("a3", three),
            ("a3-edit", three),
        ];
        assert_eq!(named(&photos), ["a1 a1-bw+ a1-edit+ a3 a3-edit+"]);
        // One frame and its copy.
        assert!(named(&[("a1", one), ("a1-edit", one)]).is_empty());
    }

    #[test]
    fn a_photo_thats_no_copy_isnt_taken_for_one() {
        let [one, two, three] = [1, 2, 3].map(|number| Some(frame(number, None)));
        // A burst that was renamed.
        let renamed = [("a", one), ("a-1", two), ("a-2", three)];
        assert_eq!(named(&renamed), ["a a-1 a-2"]);
        // Another photo that sorts between two frames.
        for name in ["a20", "b"] {
            let photos = [("a1", one), ("a2", two), (name, Some(None)), ("c", three)];
            assert_eq!(named(&photos), ["a1 a2"], "{name}");
        }
        // The same number in another burst.
        let later = Some(frame(2, Some(30)));
        let photos = [
            ("a1", Some(frame(1, Some(11)))),
            ("a2", Some(frame(2, Some(12)))),
            ("a2-x", later),
        ];
        assert_eq!(named(&photos), ["a1 a2"]);
    }

    #[test]
    fn a_photo_that_may_be_a_copy_leaves_its_burst_undecided() {
        let [one, two, three] = [1, 2, 3].map(|number| Some(frame(number, None)));
        let photos = |original, copy| {
            [
                ("a1", one),
                ("a2", original),
                ("a2-edit", copy),
                ("a3", three),
            ]
        };
        assert_eq!(named(&photos(two, None)), ["?a1 a2 a2-edit a3"]);
        assert_eq!(named(&photos(None, two)), ["?a1 a2 a2-edit a3"]);
        // One with no number is a copy, whatever the other has.
        assert_eq!(named(&photos(None, Some(None))), ["?a1 a2 a2-edit+ a3"]);
    }

    #[test]
    fn a_photo_named_after_one_that_may_be_a_copy_leaves_its_burst_undecided() {
        let [one, two] = [1, 2].map(|number| Some(frame(number, None)));
        // "a-1" may be the frame that "a-1-edit" is a copy of.
        let photos = |unread| {
            [
                ("a", Some(None)),
                ("a-1", unread),
                ("a-1-edit", one),
                ("a-2", two),
            ]
        };
        assert_eq!(named(&photos(None)), ["?a-1 a-1-edit a-2"]);
        assert_eq!(named(&photos(one)), ["a-1 a-1-edit+ a-2"]);
        // "a-bw" may be a frame, and "a-edit" is then no copy of "a".
        let photos = |unread| [("a", one), ("a-bw", unread), ("a-edit", one), ("b", two)];
        assert_eq!(named(&photos(None)), ["?a a-bw a-edit b"]);
        assert_eq!(named(&photos(one)), ["a a-bw+ a-edit+ b"]);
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
                    .map(|m| m.photo.base().to_str().unwrap())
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
