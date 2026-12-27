//! Living pictures: a still filmed as if its near and far were apart (D-225,
//! D-254).
//!
//! The kit reads how near every part of a picture is (Depth Anything V2), and
//! while the camera moves the near parts move a little against the far ones, so
//! a still reads like a shot of a real place. What moves them is what the
//! camera is doing:
//!
//! - **going closer**, whatever is in front of the person it goes to grows a
//!   little faster than they do, and the room behind them a little slower;
//! - **going across**, the near parts go by a little faster than the far ones;
//! - **staying**, it drifts sideways round whoever is in the picture: they
//!   stay, and the room behind them slides by.
//!
//! Until D-254 the near parts lagged behind a pan, the wrong way round for a
//! camera, and between moves they swelled and shrank four times in seventeen
//! seconds, which is close to the pace that makes people seasick.
//!
//! One in four of the shots that make a single move, on a picture that fills
//! the frame, also turns by under a degree across its length, zoomed in by
//! exactly what the turn needs to keep the corners inside the picture.
//!
//! Drawing the frames is `spoonstill-media`'s. Pure; a shift is a fraction of
//! the frame's width.

use crate::geometry::Panel;
use crate::hash::fnv1a_fields;
use crate::shot::{Shot, ShotKind};
use crate::window::Window;

/// How far a shot's near parts travel against its far ones, to each side of
/// where they are, as a fraction of the frame's width.
pub const AMPLITUDE: f64 = 0.0085;

/// The same for a panel on a blurred background (D-240).
pub const PANEL_AMPLITUDE: f64 = 0.006;

/// How far in from a panel's edge its depth travel is at full strength, as a
/// share of the panel. At the edge itself it is nothing, so the edge stays
/// the straight line a panel has.
pub const PANEL_HOLD: f64 = 0.12;

/// A panel covering less of the canvas than this, one way, has its travel cut
/// in proportion. Travel is a share of the frame and the fade above a share of
/// the panel, so on a strip narrow enough the picture would fold over itself:
/// at 1080p from about 79 pixels wide. The cut begins at 154.
const PANEL_NARROW: f64 = 0.08;

/// A shot shorter than this moves its depth less, by [`SHORT_FACTOR`].
pub const SHORT_SECONDS: f64 = 1.4;
/// See [`SHORT_SECONDS`].
pub const SHORT_FACTOR: f64 = 0.6;

/// What is left of it in a picture with words to read (D-249): the words and
/// what is behind them come apart by a pixel or two, not by sixteen.
pub const READING_FACTOR: f64 = 0.3;

/// How much faster than the person it goes to the nearest things grow as the
/// camera gets closer, as a share of the logarithm of the zoom: a tenth of what
/// a real room would do, because there is nothing drawn behind them to show.
const DOLLY: f64 = 0.10;

/// The most of that there ever is, either way.
const DOLLY_MOST: f64 = 0.020;

/// How far from the subject's own depth a part must be before it moves the
/// most: depth differences are clipped here.
pub const DEPTH_CLIP: f64 = 0.55;

/// One shot's living move.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Living {
    /// Peak travel, a fraction of the frame's width.
    pub amp: f64,
    /// Which way the near parts go across.
    pub dx: f64,
    /// How much of it goes down (or up, when negative).
    pub dy: f64,
    /// The depth that stays still: a little behind the subject, so the
    /// subject comes forward and the room goes back.
    pub focus: f64,
    /// How much faster the near parts grow as the camera gets closer.
    pub dolly: f64,
    /// The zoom at which everything is where the picture has it: the middle of
    /// the shot's.
    pub level: f64,
    /// The turn across the shot, in degrees: `rot·(p−½)` at progress `p`.
    pub rot: f64,
}

/// What [`Living::at`] answers: where this frame's near parts are.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Depth {
    /// Travel across, in output pixels.
    pub sx: f64,
    /// Travel down, in output pixels.
    pub sy: f64,
    /// How much larger the nearest parts are than they would be, as a fraction.
    pub grow: f64,
}

/// Uniform draws from a seed, apart from the director's so that turning living
/// pictures on changes no move.
struct Draws {
    seed: u64,
    n: u64,
}

impl Draws {
    fn next(&mut self) -> f64 {
        self.n += 1;
        let v = fnv1a_fields(&[
            b"living-v2",
            &self.seed.to_le_bytes(),
            &self.n.to_le_bytes(),
        ]);
        #[allow(clippy::cast_precision_loss)]
        let u = (v >> 11) as f64 / (1u64 << 53) as f64;
        u
    }
}

impl Living {
    /// A picture whose near and far stay together: one whose depth nobody read.
    pub const FLAT: Living = Living {
        amp: 0.0,
        dx: 0.0,
        dy: 0.0,
        focus: 0.0,
        dolly: 0.0,
        level: 1.0,
        rot: 0.0,
    };

    /// How the depth of one shot moves.
    ///
    /// `subject` is the unprocessed depth of whoever the shot is about (0 far,
    /// 1 near); `seconds` is the shot's estimated length.
    #[must_use]
    pub fn plan(seed: u64, shot: &Shot, subject: f64, seconds: f64) -> Living {
        let mut rng = Draws { seed, n: 0 };
        let keys = shot.keys();
        let (first, last) = (keys[0].at, keys[keys.len() - 1].at);
        let side = if rng.next() < 0.5 { -1.0 } else { 1.0 };
        let lean = -0.35 + 0.7 * rng.next();
        // The camera goes right, and what is near goes left past what is far.
        let (across, down) = (last.x - first.x, last.y - first.y);
        let (dx, dy) = match shot.kind {
            ShotKind::Tilt | ShotKind::Scroll => (0.3 * side, -down.signum()),
            _ if across.abs() > 0.02 => (-across.signum(), lean),
            _ => (side, lean),
        };
        // Whatever is all sideways may have all of it; a shot that goes closer
        // moves its near parts by that, and the two together stay as small.
        let much = match shot.kind {
            ShotKind::Orbit => 1.2,
            ShotKind::Slide
            | ShotKind::Between
            | ShotKind::Drift
            | ShotKind::Hold
            | ShotKind::Close => 1.0,
            ShotKind::Tilt | ShotKind::Scroll => 0.7,
            _ => 0.6,
        };
        let short = if seconds < SHORT_SECONDS {
            SHORT_FACTOR
        } else {
            1.0
        };
        let zooms = || keys.iter().map(|k| k.at.zoom());
        let level = (zooms().fold(f64::INFINITY, f64::min) * zooms().fold(1.0, f64::max)).sqrt();
        let turns = rng.next() < 0.25;
        let way = if rng.next() < 0.5 { -1.0 } else { 1.0 };
        let by = 0.3 + 0.5 * rng.next();
        // A shot that goes to a place and stops there, or cuts, is not also
        // turned: that is one thing happening, and stays one (D-249).
        let may_turn = matches!(
            shot.kind,
            ShotKind::Push | ShotKind::Pull | ShotKind::Drift | ShotKind::Orbit | ShotKind::Hold
        );
        Living {
            amp: round_to(AMPLITUDE * much * short, 5),
            dx: round_to(dx, 3),
            dy: round_to(dy, 3),
            focus: round_to((subject - 0.12).max(0.0), 3),
            dolly: round_to(DOLLY * short, 4),
            level: round_to(level, 4),
            rot: if turns && may_turn {
                round_to(way * by, 3)
            } else {
                0.0
            },
        }
    }

    /// The same move for a picture with words in it (D-249): hardly any
    /// travel and no turn, so that they can be read.
    #[must_use]
    pub fn to_be_read(self) -> Living {
        Living {
            amp: round_to(self.amp * READING_FACTOR, 5),
            dolly: round_to(self.dolly * READING_FACTOR, 4),
            rot: 0.0,
            ..self
        }
    }

    /// The same move for a panel on a blurred background (D-240): less travel,
    /// and never turned, because a panel's edges would lean with the turn.
    #[must_use]
    pub fn on_a_panel(self, panel: Panel) -> Living {
        let room = (panel.width.min(panel.height) / PANEL_NARROW).min(1.0);
        let less = PANEL_AMPLITUDE / AMPLITUDE * room;
        Living {
            amp: round_to(self.amp * less, 5),
            dolly: round_to(self.dolly * less, 4),
            rot: 0.0,
            ..self
        }
    }

    /// Where the near parts are at `share` of the shot, with the camera at a
    /// window, in a frame `width` pixels wide.
    ///
    /// At the end of the shot they are at one place whatever its length, and
    /// after it they go on as they were going for another quarter of it, which
    /// is longer than a transition: the next scene draws both.
    #[must_use]
    pub fn at(&self, window: &Window, share: f64, width: f64) -> Depth {
        let travel = 2.0 * share.clamp(0.0, 1.25) - 1.0;
        let amp = self.amp * width;
        let closer = self.dolly * (window.zoom() / self.level).ln();
        Depth {
            sx: amp * self.dx * travel,
            sy: amp * self.dy * travel,
            grow: DOLLY_MOST * (closer / DOLLY_MOST).tanh(),
        }
    }

    /// The turn at `share` of the shot, in degrees.
    #[must_use]
    pub fn angle(&self, share: f64) -> f64 {
        self.rot * (share.clamp(0.0, 1.25) - 0.5)
    }

    /// The most it is ever turned, in degrees: a little past the end, for the
    /// scene after it to draw.
    #[must_use]
    pub fn most_turned(&self) -> f64 {
        0.75 * self.rot.abs()
    }

    /// A stable description, for the segment key and the log.
    #[must_use]
    pub fn descriptor(&self) -> String {
        format!(
            "living:{:.5}/{:+.3}/{:+.3}/{:.3}/{:.4}/{:.4}/{:.3}",
            self.amp, self.dx, self.dy, self.focus, self.dolly, self.level, self.rot
        )
    }
}

/// How much a frame turned by `degrees` must be enlarged for its corners to
/// stay inside the picture, for a frame `aspect` wide to 1 high.
#[must_use]
pub fn turn_cover(degrees: f64, aspect: f64) -> f64 {
    let a = degrees.abs().to_radians();
    let (s, c) = a.sin_cos();
    // The turned frame's bounding box, against the frame.
    (c + s / aspect).max(c + s * aspect)
}

fn round_to(v: f64, places: i32) -> f64 {
    let k = 10f64.powi(places);
    (v * k).round() / k
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shot::Key;

    fn shot(kind: ShotKind, from: (f64, f64, f64), to: (f64, f64, f64)) -> Shot {
        let at = |(zoom, x, y)| Window::close(zoom, (x, y));
        let keys = [
            Key {
                t: 0.0,
                at: at(from),
            },
            Key { t: 4.0, at: at(to) },
        ];
        Shot::new(kind, &keys, 0.6)
    }

    /// What is near goes by faster than what is far: the camera goes right, and
    /// they go left. The depth of a push goes either way, by its seed.
    #[test]
    fn what_is_near_goes_by_faster() {
        for seed in 0..50 {
            let slide = |a, b| shot(ShotKind::Slide, (1.4, a, 0.5), (1.4, b, 0.5));
            let right = Living::plan(seed, &slide(0.4, 0.6), 0.6, 4.0);
            let left = Living::plan(seed, &slide(0.6, 0.4), 0.6, 4.0);
            assert_eq!((right.dx, left.dx), (-1.0, 1.0));
            let at = Window::WHOLE;
            assert!(right.at(&at, 0.0, 1920.0).sx > right.at(&at, 1.0, 1920.0).sx);
            let up = shot(ShotKind::Tilt, (1.4, 0.5, 0.6), (1.4, 0.5, 0.4));
            assert_eq!(Living::plan(seed, &up, 0.6, 4.0).dy, 1.0);
        }
        let push = shot(ShotKind::Push, (1.0, 0.5, 0.5), (1.3, 0.5, 0.5));
        let ways: Vec<f64> = (0..50)
            .map(|s| Living::plan(s, &push, 0.6, 4.0).dx)
            .collect();
        assert!(ways.contains(&1.0) && ways.contains(&-1.0));
    }

    /// Going closer, what is near grows more than the picture does, and going
    /// back out less; in the middle of the shot everything is in its place.
    #[test]
    fn what_is_near_grows_faster_on_the_way_in() {
        let push = shot(ShotKind::Push, (1.0, 0.5, 0.5), (1.44, 0.5, 0.45));
        let living = Living::plan(3, &push, 0.6, 4.0);
        assert!((living.level - 1.2).abs() < 1e-4);
        let grown = |zoom| {
            living
                .at(&Window::close(zoom, (0.5, 0.5)), 0.5, 1920.0)
                .grow
        };
        assert!(grown(1.0) < -0.01 && grown(1.44) > 0.01);
        assert!(grown(living.level).abs() < 1e-9);
        // However close it goes, never so much that the picture folds.
        assert!(grown(20.0) < DOLLY_MOST);
    }

    /// Its numbers: small, smaller on a short shot; the focus 0.12 behind the
    /// subject and never below 0; about one shot in four turned, by under a
    /// degree, and none that goes somewhere and stops.
    #[test]
    fn its_numbers_stay_small() {
        let drift = shot(ShotKind::Drift, (1.2, 0.45, 0.5), (1.2, 0.55, 0.5));
        let thought = shot(ShotKind::Bubble, (1.0, 0.5, 0.5), (1.4, 0.6, 0.4));
        let mut turned = 0;
        for seed in 0..1000 {
            let l = Living::plan(seed, &drift, 0.7, 4.0);
            assert!((l.amp - 0.0085).abs() < 1e-12);
            assert!((l.focus - 0.58).abs() < 1e-9);
            assert!((-0.35..=0.35).contains(&l.dy));
            if l.rot != 0.0 {
                turned += 1;
                assert!((0.3..=0.8).contains(&l.rot.abs()), "{l:?}");
            }
            assert_eq!(Living::plan(seed, &thought, 0.7, 4.0).rot, 0.0);
        }
        assert!((180..=320).contains(&turned), "{turned} of 1000 turned");
        assert!((Living::plan(1, &drift, 0.7, 1.0).amp - 0.0051).abs() < 1e-12);
        assert_eq!(Living::plan(1, &drift, 0.05, 4.0).focus, 0.0);
    }

    /// At the end of the shot everything is where the next scene will draw it,
    /// and it is still going there.
    #[test]
    fn it_crosses_once_at_one_pace() {
        let l = Living {
            amp: AMPLITUDE,
            dx: 1.0,
            dy: 0.2,
            focus: 0.4,
            dolly: DOLLY,
            level: 1.0,
            rot: 0.6,
        };
        let at = |share| l.at(&Window::WHOLE, share, 1920.0);
        assert!((at(0.0).sx + 16.32).abs() < 1e-9 && (at(1.0).sx - 16.32).abs() < 1e-9);
        assert!((at(1.0).sy - 3.264).abs() < 1e-9 && at(0.5).sx.abs() < 1e-9);
        assert!(at(1.1).sx > at(1.0).sx && at(1.0).grow == 0.0);
        assert!((l.angle(1.0) - 0.3).abs() < 1e-12 && (l.angle(0.0) + 0.3).abs() < 1e-12);
        assert!(l.angle(9.0).abs() <= l.most_turned() + 1e-12);
        assert_eq!(Living::FLAT.at(&Window::WHOLE, 0.9, 1920.0).sx, 0.0);
    }

    /// A turned frame enlarged by `turn_cover` keeps its corners inside: the
    /// corner of a 16:9 frame turned by 0.45° lands within the original.
    #[test]
    fn a_turned_frame_keeps_its_corners_inside() {
        let aspect = 16.0 / 9.0;
        for deg in [0.0, 0.15, 0.45, 0.9] {
            let k = turn_cover(deg, aspect);
            let (s, c) = deg.to_radians().sin_cos();
            // A corner of the frame shrunk by k, turned, against the half-sizes.
            for (x, y) in [(aspect / 2.0, 0.5), (aspect / 2.0, -0.5)] {
                let (x, y) = (x / k, y / k);
                let (tx, ty) = (x * c - y * s, x * s + y * c);
                assert!(tx.abs() <= aspect / 2.0 + 1e-9 && ty.abs() <= 0.5 + 1e-9);
            }
        }
        assert!((turn_cover(0.45, aspect) - 1.0139).abs() < 1e-3);
    }

    /// D-240. A panel moves its depth less and never leans; which way it goes
    /// and what stays still are the shot's own.
    #[test]
    fn a_panel_moves_its_depth_less_and_never_turns() {
        let s = shot(ShotKind::Drift, (1.2, 0.45, 0.5), (1.2, 0.55, 0.5));
        let of_width = |width| Panel { width, height: 1.0 };
        let mut turned = 0;
        for seed in 0..100 {
            let full = Living::plan(seed, &s, 0.6, 4.0);
            let panel = full.on_a_panel(of_width(0.314));
            assert_eq!((panel.amp, panel.rot), (PANEL_AMPLITUDE, 0.0));
            assert_eq!((panel.dx, panel.focus), (full.dx, full.focus));
            turned += u32::from(full.rot != 0.0);
        }
        assert!(turned > 0, "a test where nothing turned shows nothing");
        // A webtoon strip of 800x12000 is 72 pixels wide in a 1080p film. The
        // steepest part of the fade is 1.5 over PANEL_HOLD, and depth is at
        // most 0.55 from what stays still: under 1, nothing folds.
        let full = Living::plan(1, &s, 0.6, 4.0);
        for width in [0.0375, 0.01, PANEL_NARROW, 0.314] {
            let amp = full.on_a_panel(of_width(width)).amp;
            let fold = 0.55 * amp * 1.5 / (PANEL_HOLD * width);
            assert!(fold < 0.6, "{width}: {fold}");
        }
        let read = full.to_be_read();
        assert!(read.amp < 0.31 * full.amp && read.dolly < 0.31 * full.dolly && read.rot == 0.0);
    }
}
