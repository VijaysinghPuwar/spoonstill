//! Which part of a picture a film that crops keeps (D-255).
//!
//! A film with `fit: crop` cuts off what does not fit, and until now it cut the
//! same from both sides: a picture as wide as an old television lost the top
//! eighth of it, which is where people's heads are. Where somebody looked at the
//! picture, the part that stays is the one with the heads in it, and then the
//! writing, and no further from the middle than that takes.

use crate::geometry::{OutputSpec, SourceGeometry};
use crate::lettering::Area;

/// Room left beside a head, as a share of the picture: one that touches the edge
/// of the frame looks cut off.
const ROOM: f64 = 0.02;
/// What all the writing in a picture counts for, beside all of its heads.
const WRITING: f64 = 0.4;
/// What it costs to keep something other than the middle, beside everything there
/// is to keep. It decides only between places that keep the same.
const OFF_THE_MIDDLE: f64 = 0.01;

/// `source` with the part of it that `out` keeps chosen by who and what is in it,
/// all as shares of the picture. The middle, as always, where there is nobody and
/// nothing to read, or nothing is cut off.
#[must_use]
pub fn keeping(
    source: SourceGeometry,
    out: &OutputSpec,
    heads: &[Area],
    writing: &[Area],
) -> SourceGeometry {
    let (wide, high) = source.shares_kept(out);
    let across: fn(&Area) -> (f64, f64) = |area| (area.left, area.right);
    let down: fn(&Area) -> (f64, f64) = |area| (area.top, area.bottom);
    source.kept_at((
        along(wide, heads, writing, across),
        along(high, heads, writing, down),
    ))
}

/// Where the part that is kept lies along one side of the picture, `share` of it
/// long: 0 is one end, 1 is the other, and a half is the middle.
fn along(share: f64, heads: &[Area], writing: &[Area], side: fn(&Area) -> (f64, f64)) -> f64 {
    const MIDDLE: f64 = 0.5;
    let room = 1.0 - share;
    if room <= 0.0 {
        return MIDDLE;
    }
    // A big head counts for more than a small one, but not for as much more as it
    // is bigger: two people talking are both in the picture.
    let size = |area: &Area| area.height().max(0.0);
    let all = |areas: &[Area]| areas.iter().map(size).sum::<f64>();
    let (people, words) = (all(heads), all(writing));
    let of_words = if people > 0.0 { WRITING * people } else { 1.0 };
    let weighed: Vec<(f64, f64, f64)> = (heads.iter())
        .map(|head| (head, ROOM, size(head)))
        .chain((writing.iter()).map(|row| (row, 0.0, of_words * size(row) / words)))
        .map(|(area, beside, weight)| {
            let (from, to) = side(area);
            ((from - beside).max(0.0), (to + beside).min(1.0), weight)
        })
        .filter(|(from, to, weight)| to > from && *weight > 0.0)
        .collect();
    let everything: f64 = weighed.iter().map(|(_, _, weight)| weight).sum();
    let kept = |at: f64| {
        let start = at * room;
        let seen = weighed.iter().map(|(from, to, weight)| {
            let there = (to.min(start + share) - from.max(start)).max(0.0) / (to - from);
            // Half a head is worth less than half of one.
            weight * there * there
        });
        seen.sum::<f64>() - OFF_THE_MIDDLE * everything * (at - MIDDLE).abs()
    };
    // The best place has one of them against an edge of what is kept, or is the
    // middle: anywhere else, it could be moved a little without losing anything.
    let mut best = (MIDDLE, kept(MIDDLE));
    for (from, to, _) in &weighed {
        for start in [*from, to - share] {
            let at = (start / room).clamp(0.0, 1.0);
            let value = kept(at);
            if value > best.1 {
                best = (at, value);
            }
        }
    }
    best.0
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geometry::{Aspect, Fit};

    fn film(aspect: Aspect) -> OutputSpec {
        OutputSpec::new(aspect, 1080, 30).expect("a size it renders")
    }

    fn area(left: f64, top: f64, right: f64, bottom: f64) -> Area {
        Area {
            left,
            top,
            right,
            bottom,
        }
    }

    /// How far down the frame the top and the bottom of `it` are, in a film that
    /// crops, with what is kept chosen for `heads` and `writing`.
    fn on_the_frame(it: Area, heads: &[Area], writing: &[Area]) -> (f64, f64) {
        let out = film(Aspect::Landscape16x9);
        let old_television = SourceGeometry::new(1448, 1086, 1, 1).expect("a size");
        let source = keeping(old_television, &out, heads, writing);
        let at = |y| source.on_frame(&out, Fit::Crop, (0.5, y)).1;
        (at(it.top), at(it.bottom))
    }

    /// Somebody who stands with their head at the top of the picture. The middle
    /// of it has everything of them but the head.
    #[test]
    fn a_head_at_the_top_of_a_picture_is_not_cut_off() {
        let head = area(0.4, 0.05, 0.55, 0.3);
        let (top, bottom) = on_the_frame(head, &[], &[]);
        assert!(top < -0.05 && bottom > 0.2, "the middle cuts it: {top}");
        let (top, bottom) = on_the_frame(head, &[head], &[]);
        assert!(top > 0.02 && bottom < 1.0, "from {top} to {bottom}");
        // And no further up than that takes.
        assert!(top < 0.04, "moved {top} below the edge");
    }

    /// With nobody in it, or with everybody in the middle of it already, a picture
    /// is cropped where it always was, to the bit.
    #[test]
    fn a_picture_with_nothing_to_lose_is_cropped_in_the_middle() {
        let out = film(Aspect::Landscape16x9);
        let source = SourceGeometry::new(1448, 1086, 1, 1).expect("a size");
        assert_eq!(keeping(source, &out, &[], &[]), source);
        let middle = area(0.4, 0.3, 0.6, 0.6);
        assert_eq!(keeping(source, &out, &[middle], &[middle]), source);
        assert_eq!(source.kept(), (500, 500));
        // And one that is not cropped at all.
        let wide = SourceGeometry::new(1920, 1080, 1, 1).expect("a size");
        assert_eq!(keeping(wide, &out, &[area(0.0, 0.0, 0.2, 0.2)], &[]), wide);
    }

    /// Writing at the bottom does not take the head of somebody at the top, and
    /// with nobody there it is what is kept.
    #[test]
    fn a_head_is_kept_before_writing_is() {
        let head = area(0.1, 0.02, 0.3, 0.3);
        let sign = area(0.5, 0.88, 0.9, 0.97);
        assert!(on_the_frame(head, &[head], &[sign]).0 >= 0.0);
        assert!(on_the_frame(sign, &[], &[sign]).1 <= 1.001);
    }

    /// A wide picture in a tall film keeps whoever is in it, on either side.
    #[test]
    fn a_wide_picture_in_a_tall_film_keeps_the_people() {
        let out = film(Aspect::Portrait9x16);
        let wide = SourceGeometry::new(1376, 768, 1, 1).expect("a size");
        for (left, right) in [(0.08, 0.2), (0.45, 0.55), (0.8, 0.95)] {
            let head = area(left, 0.2, right, 0.45);
            let source = keeping(wide, &out, &[head], &[]);
            let at = |x| source.on_frame(&out, Fit::Crop, (x, 0.3)).0;
            assert!(at(left) >= 0.0 && at(right) <= 1.0, "{left}: {}", at(left));
            // What is drawn there is what is asked for there.
            let back = source.on_picture(&out, Fit::Crop, (at(left), 0.3)).0;
            assert!((back - left).abs() < 1e-9, "{left} came back as {back}");
        }
    }
}
