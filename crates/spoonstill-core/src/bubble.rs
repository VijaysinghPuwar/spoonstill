//! Whether a picture's thought bubble is trusted enough to move the camera to
//! (D-223).
//!
//! The kit on this computer reads each picture with CLIP and answers four
//! numbers; this decides what they are worth. The thresholds were measured on
//! the 280 pictures of the author's Samir chapter, each labelled by eye — 267
//! with a thought bubble and 13 without:
//!
//! - **Sureness.** No picture without a bubble scored above 0.11; the lowest
//!   with one scored 0.29. At [`MIN_PRESENCE`] none of the 13 is moved to.
//! - **Agreement.** The large and the small windows each find the bubble on
//!   their own; when they land more than [`MAX_APART`] apart the place is not
//!   trusted. That turned away the two pictures whose place was wrong.
//!
//! With both, 227 of the 267 bubbles are moved to and the rest keep their
//! ordinary move — a missed bubble costs a plain shot, a wrong one a camera
//! diving into a corner, so the rule leans the safe way.

/// How sure the reading must be that the picture holds a thought bubble.
pub const MIN_PRESENCE: f64 = 0.55;

/// How far apart the two independent guesses at the bubble's place may land,
/// in heights of the picture.
pub const MAX_APART: f64 = 0.25;

/// What the kit read in one picture.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Reading {
    /// How sure it is that there is a thought bubble, 0 to 1. Negative when
    /// the picture could not be read.
    pub presence: f64,
    /// Where, across, 0 at the left.
    pub x: f64,
    /// Where, down, 0 at the top.
    pub y: f64,
    /// How far apart its two guesses at the place landed.
    pub apart: f64,
    /// The picture's two points of interest, Recap Forge's
    /// `saliency_points` (D-224), as fractions across and down.
    pub points: [(f64, f64); 2],
}

impl Reading {
    /// Where the bubble is, or `None` when the reading is not trusted.
    #[must_use]
    pub fn bubble(&self) -> Option<(f64, f64)> {
        let finite = [self.presence, self.x, self.y, self.apart]
            .iter()
            .all(|v| v.is_finite());
        let trusted = finite && self.presence >= MIN_PRESENCE && self.apart <= MAX_APART;
        trusted.then_some((self.x.clamp(0.0, 1.0), self.y.clamp(0.0, 1.0)))
    }

    /// The reading as one line of the cache: the eight numbers,
    /// tab-separated.
    #[must_use]
    pub fn line(&self) -> String {
        let [(ax, ay), (bx, by)] = self.points;
        format!(
            "{:.4}\t{:.4}\t{:.4}\t{:.4}\t{ax:.4}\t{ay:.4}\t{bx:.4}\t{by:.4}",
            self.presence, self.x, self.y, self.apart
        )
    }

    /// A line written by [`Reading::line`] or by the kit, or `None`.
    #[must_use]
    pub fn parse(fields: &[&str]) -> Option<Self> {
        let [presence, x, y, apart, ax, ay, bx, by] = fields else {
            return None;
        };
        let n = |s: &str| s.trim().parse::<f64>().ok();
        Some(Self {
            presence: n(presence)?,
            x: n(x)?,
            y: n(y)?,
            apart: n(apart)?,
            points: [(n(ax)?, n(ay)?), (n(bx)?, n(by)?)],
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reading(presence: f64, apart: f64) -> Reading {
        Reading {
            presence,
            x: 0.8,
            y: 0.25,
            apart,
            points: [(0.55, 0.40), (0.25, 0.43)],
        }
    }

    #[test]
    fn only_a_sure_and_agreed_bubble_moves_the_camera() {
        assert!(reading(0.55, 0.25).bubble().is_some());
        assert!(reading(0.549, 0.1).bubble().is_none(), "not sure enough");
        assert!(
            reading(0.9, 0.251).bubble().is_none(),
            "the guesses disagree"
        );
        assert!(reading(-1.0, 0.0).bubble().is_none(), "unreadable picture");
        assert!(reading(f64::NAN, 0.0).bubble().is_none());
        assert_eq!(reading(0.9, 0.1).bubble(), Some((0.8, 0.25)));
    }

    #[test]
    fn a_reading_survives_its_own_cache_line() {
        let r = Reading {
            presence: 0.8123,
            x: 0.6071,
            y: 0.144,
            apart: 0.0661,
            points: [(0.5474, 0.4151), (1.0, 0.3019)],
        };
        let line = r.line();
        let fields: Vec<&str> = line.split('\t').collect();
        assert_eq!(Reading::parse(&fields), Some(r));
        assert_eq!(
            Reading::parse(&["0.5", "x", "0", "0", "0", "0", "0", "0"]),
            None
        );
        assert_eq!(Reading::parse(&["0.5", "0.5"]), None);
    }
}
