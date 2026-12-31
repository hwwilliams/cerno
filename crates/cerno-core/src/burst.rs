//! Finds the bursts and brackets among a folder's photos, by the numbers the camera gives each
//! frame (D-99).

use crate::details::Frame;
use crate::pairing::Photo;

/// A photo in a burst or bracket.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Member<'a> {
    pub photo: &'a Photo,
    /// It's an edited copy of the frame before it (D-131).
    pub is_copy: bool,
}

/// The bursts and brackets among the `photos` of one folder, each with its photos in the folder's order.
/// `frame` gives a photo's `ShotDetails::frame`.
///
/// The next photo joins a burst when its number is higher than the one before, unless the camera's
/// image count shows that it's from a later burst. So a burst with frames missing is still one, its
/// first frame too. It carries on past an edited copy of a frame. A frame on its own isn't a burst,
/// even with a copy. A duplicate (D-72) is passed over, since it repeats a number, and so is
/// a view-only file (D-180).
pub fn bursts<'a>(
    photos: &'a [Photo],
    frame: impl Fn(&Photo) -> Option<Frame>,
) -> Vec<Vec<Member<'a>>> {
    let members = members(photos.iter().filter(|photo| photo.can_be_marked()), frame);
    let runs = members.chunk_by(|(_, before), (next, frame)| {
        next.is_copy
            || (before.zip(*frame)).is_some_and(|(before, next)| is_later_frame(before, next))
    });
    let bursts = runs.filter(|run| run.iter().filter(|(member, _)| !member.is_copy).count() > 1);
    bursts
        .map(|run| run.iter().map(|(member, _)| *member).collect())
        .collect()
}

/// Tells which `photos` are edited copies, each of the nearest photo before it that isn't a copy. Each
/// comes with the frame that the photo after it has to follow. After a copy, that's the frame it's of.
fn members<'a>(
    photos: impl Iterator<Item = &'a Photo>,
    frame: impl Fn(&Photo) -> Option<Frame>,
) -> Vec<(Member<'a>, Option<Frame>)> {
    // The last photo that isn't a copy, and its frame.
    let mut original: Option<(&Photo, Option<Frame>)> = None;
    photos
        .map(|photo| {
            let own = frame(photo);
            let is_copy = original
                .is_some_and(|(original, of)| is_named_after(photo, original) && is_copy(of, own));
            let (_, frame) = match original {
                Some(original) if is_copy => original,
                _ => *original.insert((photo, own)),
            };
            (Member { photo, is_copy }, frame)
        })
        .collect()
}

/// Whether a photo with the frame `own`, named after one with the frame `of`, is an edited copy of it. A
/// copy has the same frame, or none when the editor left the maker notes out. One with another frame is
/// a photo of its own, as when the camera's files were renamed to "beach", "beach-1" and so on.
fn is_copy(of: Option<Frame>, own: Option<Frame>) -> bool {
    own.is_none_or(|own| of.is_some_and(|of| is_same_frame(of, own)))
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

    /// The bursts among photos with these frames, each as the places of its photos.
    fn places(frames: &[Option<Frame>]) -> Vec<Vec<usize>> {
        let files = (0..frames.len()).map(|i| PathBuf::from(format!("/s/{i:03}.jpg")));
        let photos = crate::pair(files);
        let at = |photo: &Photo| photos.iter().position(|p| p == photo).unwrap();
        let bursts = bursts(&photos, |photo| frames[at(photo)]).into_iter();
        bursts
            .map(|burst| burst.iter().map(|member| at(member.photo)).collect())
            .collect()
    }

    /// The bursts among photos with these numbers, of a camera that doesn't write its image count.
    fn numbered(numbers: &[u32]) -> Vec<Vec<usize>> {
        places(&numbers.iter().map(|&n| frame(n, None)).collect::<Vec<_>>())
    }

    /// The bursts among photos with these numbers and image counts.
    fn counted(frames: &[(u32, u32)]) -> Vec<Vec<usize>> {
        places(
            &frames
                .iter()
                .map(|&(n, count)| frame(n, Some(count)))
                .collect::<Vec<_>>(),
        )
    }

    #[test]
    fn a_burst_goes_on_while_the_numbers_rise() {
        assert_eq!(numbered(&[0, 1, 2, 3, 0]), [[1, 2, 3]]);
        assert_eq!(numbered(&[1, 2, 1, 2]), [[0, 1], [2, 3]]);
        assert_eq!(numbered(&[1, 3]), [[0, 1]], "a frame is missing");
        assert_eq!(numbered(&[1, 2, 2]), [[0, 1]]);
        let long: Vec<u32> = (1..=200).collect();
        assert_eq!(numbered(&long), [(0..200).collect::<Vec<_>>()]);
    }

    #[test]
    fn a_burst_without_its_first_frame_is_still_one() {
        assert_eq!(numbered(&[0, 2, 3, 5]), [[1, 2, 3]]);
        assert_eq!(numbered(&[1, 2, 3, 2, 3]), [vec![0, 1, 2], vec![3, 4]]);
        assert_eq!(counted(&[(2, 11), (3, 12)]), [[0, 1]]);
    }

    #[test]
    fn the_image_count_tells_a_burst_from_the_one_after_it() {
        // Frames 1 to 3 of the later burst are gone, so the numbers go on.
        let later = [(1, 11), (2, 12), (3, 13), (4, 17), (5, 18)];
        assert_eq!(counted(&later), [vec![0, 1, 2], vec![3, 4]]);
        // Frame 3 of the one burst is gone too.
        assert_eq!(counted(&[(2, 12), (4, 17)]), [[0; 0]; 0]);
        assert_eq!(counted(&[(1, 11), (4, 14)]), [[0, 1]]);
        // The count starts over.
        let over = [(1, 0x7fff), (2, 0), (3, 1), (4, 5), (5, 6)];
        assert_eq!(counted(&over), [vec![0, 1, 2], vec![3, 4]]);
        // One that skips a count, though not by as much as a later burst would.
        assert_eq!(counted(&[(2, 12), (3, 14)]), [[0, 1]]);
        // The count is an earlier one.
        assert_eq!(counted(&[(1, 20), (2, 19)]), [[0; 0]; 0]);
        // A camera that counts a burst as one photo.
        assert_eq!(counted(&[(1, 11), (2, 11), (3, 11)]), [[0, 1, 2]]);
        // Without a count, nothing tells them apart.
        assert_eq!(numbered(&[1, 2, 3, 4, 5]), [[0, 1, 2, 3, 4]]);
    }

    #[test]
    fn single_shots_and_lone_frames_are_no_burst() {
        for numbers in [&[][..], &[0, 0, 0], &[1], &[1, 1, 0], &[0, 2, 0], &[3, 2]] {
            assert!(numbered(numbers).is_empty(), "{numbers:?}");
        }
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
        let found = bursts(&photos, |photo| frame(number(photo), None));
        let [burst] = &found[..] else {
            panic!("{found:?}")
        };
        assert_eq!(burst.len(), 3);
        assert!(burst.iter().all(|m| m.photo.can_be_marked()));
    }

    /// The bursts among photos with these names and frames, in the order of their names. Each photo is
    /// given by its name, with a "+" after a copy's.
    fn named(photos: &[(&str, Option<Frame>)]) -> Vec<String> {
        let files = photos.iter().map(|(name, _)| format!("/s/{name}.jpg"));
        let paired = crate::pair(files.map(PathBuf::from));
        let name = |photo: &Photo| photo.base().to_str().unwrap().to_owned();
        let frame = |photo: &Photo| photos.iter().find(|p| p.0 == name(photo)).unwrap().1;
        let names = |burst: Vec<Member>| {
            let names = burst.iter();
            let names = names.map(|m| name(m.photo) + if m.is_copy { "+" } else { "" });
            names.collect::<Vec<_>>().join(" ")
        };
        bursts(&paired, frame).into_iter().map(names).collect()
    }

    #[test]
    fn a_burst_carries_on_past_an_edited_copy() {
        let [one, two, three] = [1, 2, 3].map(|number| frame(number, Some(10 + number)));
        // The copy has its frame's numbers, only one of them, or none.
        for copy in [two, frame(2, None), None] {
            for name in ["a2-edit", "a2 (1)", "a2_v2", "a2b"] {
                let photos = [("a1", one), ("a2", two), (name, copy), ("a3", three)];
                assert_eq!(named(&photos), [format!("a1 a2 {name}+ a3")]);
            }
        }
        // At either end, and two of one frame.
        let photos = [
            ("a1", one),
            ("a1-bw", one),
            ("a1-edit", None),
            ("a3", three),
            ("a3-edit", three),
        ];
        assert_eq!(named(&photos), ["a1 a1-bw+ a1-edit+ a3 a3-edit+"]);
        // One frame and its copy.
        assert!(named(&[("a1", one), ("a1-edit", one)]).is_empty());
    }

    #[test]
    fn a_photo_thats_no_copy_isnt_taken_for_one() {
        let [one, two, three] = [1, 2, 3].map(|number| frame(number, None));
        // A burst that was renamed.
        let renamed = [("a", one), ("a-1", two), ("a-2", three)];
        assert_eq!(named(&renamed), ["a a-1 a-2"]);
        // Another photo that sorts between two frames.
        for name in ["a20", "b"] {
            let photos = [("a1", one), ("a2", two), (name, None), ("c", three)];
            assert_eq!(named(&photos), ["a1 a2"], "{name}");
        }
        // The same number in another burst.
        let later = frame(2, Some(30));
        let photos = [
            ("a1", frame(1, Some(11))),
            ("a2", frame(2, Some(12))),
            ("a2-x", later),
        ];
        assert_eq!(named(&photos), ["a1 a2"]);
    }

    #[test]
    fn a_copy_is_of_the_nearest_photo_that_isnt_one() {
        let [one, two] = [1, 2].map(|number| frame(number, None));
        // "a-1-edit" is a copy of "a-1", which is a photo of its own, and not of "a".
        let photos = [("a", None), ("a-1", one), ("a-1-edit", one), ("a-2", two)];
        assert_eq!(named(&photos), ["a-1 a-1-edit+ a-2"]);
        // "a-bw" is a copy, and "a-edit" is still one of "a".
        let photos = [("a", one), ("a-bw", one), ("a-edit", one), ("b", two)];
        assert_eq!(named(&photos), ["a a-bw+ a-edit+ b"]);
    }

    /// Run with `cargo test -- --ignored`.
    #[test]
    #[ignore]
    fn the_bracketed_samples_form_bursts_and_single_shots_dont() {
        let photos = crate::details::tests::samples();
        let frame = |photo: &Photo| crate::shot_details(photo).unwrap().frame;
        let found: Vec<Vec<_>> = bursts(&photos, frame)
            .iter()
            .map(|burst| {
                burst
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
