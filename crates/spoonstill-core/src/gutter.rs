//! Whether a picture is panels one above another (D-249).
//!
//! A strip of panels is read down, and in a tall one the camera may read it
//! down too (D-246). A tall picture that is one drawing is not: the head, or
//! whatever else there is to see, is nearly always at the top, and a camera
//! that goes down from it ends on a hem and a pair of boots.
//!
//! What tells the two apart is the gutter: a straight band from one side of the
//! picture to the other, level or at a slant, nearly white or nearly black,
//! with drawing up against both its edges. A night sky has no edges, and a
//! border has nothing on its far side.
//!
//! Pure and in whole numbers, so the same pixels give the same answer on every
//! machine.

use crate::lettering::Grey;

/// How much a gutter's grey varies from end to end, of 255. A photograph's
/// compression does that much to a plain one.
const ONE_SHADE: u8 = 12;
/// The darkest a white gutter is, and the lightest a black one.
const WHITE: u8 = 228;
/// See [`WHITE`].
const BLACK: u8 = 28;
/// How many lines thick it is, at least, in a picture made small.
const THICK: usize = 2;
/// How far it may climb on its way across, in hundredths of the picture's
/// width: twenty degrees, either way.
const CLIMB: usize = 36;
/// The least there is over it and under it, in hundredths of the height.
const PANEL: usize = 15;
/// How close to its edge the drawing begins, in lines.
const NEAR: usize = 10;
/// How unlike the gutter a pixel of the drawing is, of 255. Half of a line's
/// pixels are, where a panel begins: sparks in the dark are not a panel.
const UNLIKE: u8 = 24;

/// Whether a gutter runs across `picture`, with a panel over it and a panel
/// under it.
///
/// A thin one at a slant is missed, which costs nothing: the picture is shown
/// whole, as one drawing is.
#[must_use]
pub fn runs_across(picture: Grey) -> bool {
    let Grey {
        width,
        height,
        luma,
    } = picture;
    if width < 2 || luma.len() != width * height {
        return false;
    }
    let most = i64::try_from(width * CLIMB / 100).unwrap_or(0);
    (0..=most)
        .step_by(2)
        .any(|climb| runs_at(picture, climb) || (climb > 0 && runs_at(picture, -climb)))
}

/// Whether one does that climbs `climb` pixels from the left side to the right.
fn runs_at(picture: Grey, climb: i64) -> bool {
    let Grey {
        width,
        height,
        luma,
    } = picture;
    // How far down each column the line is from where its middle is.
    #[allow(clippy::cast_possible_wrap)]
    let last = width as i64 - 1;
    let offs: Vec<i64> = (0..=last)
        .map(|x| climb * (2 * x - last) / (2 * last))
        .collect();
    let line = |middle: usize| {
        let row = move |off: i64| {
            i64::try_from(middle)
                .ok()
                .and_then(|middle| usize::try_from(middle + off).ok())
                .filter(|row| *row < height)
        };
        let inside = row(offs[0]).is_some() && row(offs[width - 1]).is_some();
        inside.then(|| {
            offs.iter()
                .enumerate()
                .filter_map(move |(x, off)| row(*off).map(|row| luma[row * width + x]))
        })
    };
    // The one shade a line is of, when it could be a gutter's.
    let shade = |middle: usize| -> Option<u8> {
        let mut line = line(middle)?;
        let first = line.next()?;
        if (BLACK + 1..WHITE).contains(&first) {
            return None;
        }
        let (mut low, mut high) = (first, first);
        for level in line {
            (low, high) = (low.min(level), high.max(level));
            if high - low > ONE_SHADE {
                return None;
            }
        }
        (low >= WHITE || high <= BLACK).then_some(u8::midpoint(low, high))
    };

    let panel = height * PANEL / 100;
    let mut middle = panel;
    while middle < height - panel {
        let Some(level) = shade(middle) else {
            middle += 1;
            continue;
        };
        let top = (0..middle)
            .rev()
            .take_while(|at| shade(*at).is_some())
            .last()
            .unwrap_or(middle);
        let end = (middle..height)
            .take_while(|at| shade(*at).is_some())
            .last()
            .map_or(middle + 1, |at| at + 1);
        let drawn = |at: usize| {
            line(at).is_some_and(|line| {
                2 * line.filter(|p| p.abs_diff(level) >= UNLIKE).count() >= width
            })
        };
        if end - top >= THICK
            && top >= panel
            && end <= height - panel
            && (top.saturating_sub(NEAR)..top).any(drawn)
            && (end..end + NEAR).any(drawn)
        {
            return true;
        }
        middle = end;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    const WIDE: usize = 405;
    const HIGH: usize = 720;

    /// A tall drawing: every shade there is, side by side.
    fn drawing() -> Vec<u8> {
        (0..WIDE * HIGH)
            .map(|at| {
                let (x, y) = (at % WIDE, at / WIDE);
                u8::try_from((x * 7 + y * 13 + x * y / 50) % 256).expect("a grey")
            })
            .collect()
    }

    /// `drawing`, with every pixel `paint` answers for painted over.
    fn painted(paint: impl Fn(usize, usize) -> Option<u8>) -> Vec<u8> {
        drawing()
            .into_iter()
            .enumerate()
            .map(|(at, level)| paint(at % WIDE, at / WIDE).unwrap_or(level))
            .collect()
    }

    fn found(luma: &[u8]) -> bool {
        runs_across(Grey {
            width: WIDE,
            height: HIGH,
            luma,
        })
    }

    /// White or black, thin or wide, level or climbing either way, with a
    /// little noise in it, and wherever a panel's height is left on both sides.
    #[test]
    fn panels_one_above_another_have_a_gutter_between_them() {
        for (level, noise) in [(255, 0), (244, 5), (0, 0), (9, 5)] {
            for (middle, thick) in [(360, 3), (360, 40), (150, 6), (590, 6)] {
                for climb in [0_i32, 60, -90, 130] {
                    let thick = if climb == 0 { thick } else { thick.max(6) };
                    let luma = painted(|x, y| {
                        let (x, y) = (i32::try_from(x).ok()?, i32::try_from(y).ok()?);
                        let at = middle + climb * (2 * x - 404) / 808;
                        (2 * (y - at)).abs().le(&thick).then(|| {
                            let off = u8::try_from((x * 5 + y * 3) % (noise + 1)).unwrap_or(0);
                            level + off
                        })
                    });
                    // Climbing, the ends of one near the top or the bottom are
                    // nearer still, and a panel is not that low.
                    let ends = 1 + climb.abs() / 2;
                    if (108 + ends..612 - ends).contains(&middle) {
                        assert!(found(&luma), "{level} at {middle}, {thick} thick, {climb}");
                    }
                }
            }
        }
    }

    /// What is in one drawing and runs across it is not a gutter.
    #[test]
    fn one_drawing_has_no_gutter() {
        assert!(!found(&drawing()));
        // A plain sky, a floor, and the two bars of a film.
        assert!(!found(&painted(|_, y| (y < 300).then_some(250))));
        assert!(!found(&painted(|_, y| (y > 420).then_some(5))));
        assert!(!found(&painted(
            |_, y| (!(130..590).contains(&y)).then_some(0)
        )));
        // A white border all round.
        assert!(!found(&painted(|x, y| {
            let inside = (20..WIDE - 20).contains(&x) && (20..HIGH - 20).contains(&y);
            (!inside).then_some(255)
        })));
        // A shelf that stops short of the far wall, and one of plain wood.
        assert!(!found(&painted(|x, y| ((350..360).contains(&y)
            && x < 380)
            .then_some(255))));
        assert!(!found(&painted(|_, y| (350..360)
            .contains(&y)
            .then_some(130))));
        // Sparks in the dark: lines of plain black, but nothing up against them.
        assert!(!found(&painted(|x, y| {
            let spark = y % 90 < 12 && (x + y) % 40 < 6;
            Some(if spark { 240 } else { 3 })
        })));
        // A line one pixel thick.
        assert!(!found(&painted(|_, y| (y == 360).then_some(255))));
        // Too near the top to have a panel over it.
        assert!(!found(&painted(|_, y| (60..70)
            .contains(&y)
            .then_some(255))));
    }

    #[test]
    fn a_picture_that_is_not_all_there_has_none() {
        let of = |width, height, luma: &[u8]| {
            runs_across(Grey {
                width,
                height,
                luma,
            })
        };
        assert!(!of(0, 0, &[]));
        assert!(!of(1, 4, &[255; 4]));
        assert!(!of(4, 1, &[255; 4]));
        assert!(!of(WIDE, HIGH, &drawing()[1..]));
    }
}
