//! Living pictures: Recap Forge's 3D move of a still (D-225).
//!
//! The author's reference films move a picture's near and far parts apart a
//! little over every shot — the characters slide against the room behind
//! them, and the near parts breathe — so a still reads like a camera move on
//! a real scene. Recap Forge does it with a depth map (Depth Anything V2,
//! read by the kit) and four numbers per shot. This module is those numbers,
//! from its `plan_living`, `depth_params` and `_depth_offsets`, and where the
//! camera they ride on is at each frame; drawing the frames is
//! `spoonstill-media`'s.
//!
//! Also here, because the frames are drawn by spoonstill rather than by
//! `zoompan` once a shot lives: Recap Forge's tilt — one shot in four turns
//! by under a degree across its length. Recap Forge lets a turned frame show
//! its reflected edge in the corners; here the shot is zoomed in by exactly
//! what the turn needs to keep the corners inside the picture.
//!
//! Pure. Fractions throughout: a shift is a fraction of the frame's width.

use crate::bubble::SceneEnergy;
use crate::geometry::Panel;
use crate::hash::fnv1a_fields;
use crate::shot::{Ease, Key, Shot, ShotKind};

/// How far a shot's near parts travel against its far ones, as a fraction of
/// the frame's width — Recap Forge's 0.0085 for a picture that fills the
/// frame.
pub const AMPLITUDE: f64 = 0.0085;

/// The same for a panel on a blurred background (D-240): Recap Forge's 0.006
/// for a picture that does not fill the frame.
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

/// What is left of the travel in a picture with words to read (D-249): the
/// words and what is behind them come apart by a pixel or two, not by sixteen.
pub const READING_FACTOR: f64 = 0.3;

/// The near parts' breathing, as Recap Forge sets it for every line but an
/// impact.
pub const BREATH: f64 = 0.0035;

/// How far from the subject's own depth a part must be before it moves the
/// most: depth differences are clipped here.
pub const DEPTH_CLIP: f64 = 0.55;

/// One shot's living move.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Living {
    /// Peak travel, a fraction of the frame's width.
    pub amp: f64,
    /// Which way the travel goes across: the pan's way, or a seeded side.
    pub dx: f64,
    /// How much of it goes down (or up, when negative).
    pub dy: f64,
    /// The depth that stays still: a little behind the subject, so the
    /// subject comes forward and the room goes back.
    pub focus: f64,
    /// Where the slow sway starts.
    pub phase: f64,
    /// How much the near parts grow and shrink about the middle.
    pub breath: f64,
    /// The turn across the shot, in degrees: `rot·(p−½)` at progress `p`.
    pub rot: f64,
}

/// What [`Living::at`] answers: this frame's depth travel.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Depth {
    /// Travel across, in output pixels.
    pub sx: f64,
    /// Travel down, in output pixels.
    pub sy: f64,
    /// The breath, a fraction.
    pub breath: f64,
}

/// Uniform draws from a seed, apart from the shot planner's so that turning
/// living pictures on changes no move.
struct Draws {
    seed: u64,
    n: u64,
}

impl Draws {
    fn next(&mut self) -> f64 {
        self.n += 1;
        let v = fnv1a_fields(&[
            b"living-v1",
            &self.seed.to_le_bytes(),
            &self.n.to_le_bytes(),
        ]);
        #[allow(clippy::cast_precision_loss)]
        let u = (v >> 11) as f64 / (1u64 << 53) as f64;
        u
    }
}

impl Living {
    /// Recap Forge's `plan_living` for one shot, plus its tilt from
    /// `plan_camera`.
    ///
    /// `subject` is the unprocessed depth at the picture's first point of
    /// interest (0 far, 1 near); `seconds` is the shot's estimated length.
    #[must_use]
    pub fn plan(seed: u64, shot: &Shot, subject: f64, seconds: f64) -> Living {
        Self::plan_with_energy(seed, shot, subject, seconds, SceneEnergy::Normal)
    }

    /// [`Living::plan`], suppressing the floaty foreground breath on an
    /// [`SceneEnergy::Impact`] shot just as Recap Forge's `plan_living` does.
    #[must_use]
    pub fn plan_with_energy(
        seed: u64,
        shot: &Shot,
        subject: f64,
        seconds: f64,
        energy: SceneEnergy,
    ) -> Living {
        let mut rng = Draws { seed, n: 0 };
        let keys = shot.keys();
        let pan = keys[keys.len() - 1].cx - keys[0].cx;
        let side = rng.next();
        let dx = if pan.abs() > 0.02 {
            pan.signum()
        } else if side < 0.5 {
            -1.0
        } else {
            1.0
        };
        let mut amp = AMPLITUDE;
        if seconds < SHORT_SECONDS {
            amp *= SHORT_FACTOR;
        }
        let dy = round_to(-0.35 + 0.7 * rng.next(), 3);
        // Recap Forge's own 6.28, not TAU: the phase is its number.
        #[allow(clippy::approx_constant)]
        let phase = round_to(6.28 * rng.next(), 3);
        // Recap Forge: one shot in four turns, by 0.3 to 0.9 degrees.
        let turns = rng.next() < 0.25;
        let way = if rng.next() < 0.5 { -1.0 } else { 1.0 };
        let by = 0.3 + 0.6 * rng.next();
        Living {
            amp: round_to(amp, 5),
            dx,
            dy,
            focus: round_to((subject - 0.12).max(0.0), 3),
            phase,
            breath: if energy == SceneEnergy::Impact {
                0.0
            } else {
                BREATH
            },
            // A blow landing is one thing happening, and stays one (D-249).
            rot: if turns && shot.kind != ShotKind::Settle {
                way * by
            } else {
                0.0
            },
        }
    }

    /// The same move for a picture with words in it (D-249): hardly any
    /// travel, no breath and no turn, so that they can be read.
    #[must_use]
    pub fn to_be_read(self) -> Living {
        Living {
            amp: round_to(self.amp * READING_FACTOR, 5),
            breath: 0.0,
            rot: 0.0,
            ..self
        }
    }

    /// The same move for a panel on a blurred background (D-240): less travel,
    /// and never turned, because a panel's edges would lean with the turn.
    #[must_use]
    pub fn on_a_panel(self, panel: Panel) -> Living {
        let room = (panel.width.min(panel.height) / PANEL_NARROW).min(1.0);
        Living {
            amp: round_to(self.amp * PANEL_AMPLITUDE / AMPLITUDE * room, 5),
            rot: 0.0,
            ..self
        }
    }

    /// This frame's depth travel: `depth_params` — an eased sweep from one
    /// side to the other over the shot, a slow sway on top, and the breath.
    /// The last frame is the same whatever the shot's length.
    #[must_use]
    pub fn at(&self, frame: u32, frames: u32, fps: u32, width: u32) -> Depth {
        let p = progress(frame, frames);
        let t = f64::from(frame) / f64::from(fps.max(1));
        let travel = 2.0 * ease(Ease::Soft, p) - 1.0;
        let amp = self.amp * f64::from(width);
        let tau = std::f64::consts::TAU;
        // Recap Forge's sway and breath run on the shot's clock, so its last
        // frame depends on how long the shot is — which the next scene, drawing
        // its cut from that frame, does not know (it may not be spoken yet).
        // Here they swell in and out over the shot instead: the same motion
        // in the middle, and every shot ends exactly on its sweep.
        let swell = (std::f64::consts::PI * p).sin();
        Depth {
            sx: amp * (self.dx * travel + swell * 0.18 * (tau * 0.13 * t + self.phase).sin()),
            sy: amp * (self.dy * travel + swell * 0.12 * (tau * 0.11 * t + 1.7 * self.phase).sin()),
            breath: swell * self.breath * (tau * 0.23 * t + self.phase).sin(),
        }
    }

    /// The turn at this frame, in degrees.
    #[must_use]
    pub fn angle(&self, frame: u32, frames: u32) -> f64 {
        self.rot * (progress(frame, frames) - 0.5)
    }

    /// A stable description, for the segment key and the log.
    #[must_use]
    pub fn descriptor(&self) -> String {
        format!(
            "living:{:.5}/{:+.0}/{:.3}/{:.3}/{:.3}/{:.4}/{:.3}",
            self.amp, self.dx, self.dy, self.focus, self.phase, self.breath, self.rot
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

/// Where the camera looks at progress `p`, before any clamp: the planned
/// shot's zoom and window middle, eased between its keys — exactly what
/// `motion::shot_exprs` hands `zoompan`.
#[must_use]
pub fn camera(shot: &Shot, p: f64) -> (f64, f64, f64) {
    let keys = shot.keys();
    let between = |leg: usize| {
        let (a, b): (Key, Key) = (keys[leg], keys[leg + 1]);
        let q = ((p - a.t) / (b.t - a.t).max(1e-6)).clamp(0.0, 1.0);
        let e = ease(shot.eases[leg], q);
        (
            a.z + (b.z - a.z) * e,
            a.cx + (b.cx - a.cx) * e,
            a.cy + (b.cy - a.cy) * e,
        )
    };
    between(usize::from(keys.len() == 3 && p >= keys[1].t))
}

/// The window's middle kept inside the picture at zoom `z`: Recap Forge's
/// `_clamp` for a picture that fills the frame, and `zoompan`'s `clip`.
#[must_use]
pub fn clamp(z: f64, cx: f64, cy: f64) -> (f64, f64) {
    let half = 0.5 / z.max(1.0);
    (cx.clamp(half, 1.0 - half), cy.clamp(half, 1.0 - half))
}

/// Progress through a shot of `frames` at `frame`, 0 to 1 inclusive.
#[must_use]
pub fn progress(frame: u32, frames: u32) -> f64 {
    if frames <= 1 {
        0.0
    } else {
        (f64::from(frame) / f64::from(frames - 1)).min(1.0)
    }
}

/// How far along a move is at `q` of its way: what
/// `motion::shot_exprs` writes for FFmpeg.
#[must_use]
pub fn ease(kind: Ease, q: f64) -> f64 {
    let q = q.clamp(0.0, 1.0);
    let soft = (1.0 - (std::f64::consts::PI * q).cos()) / 2.0;
    match kind {
        Ease::Even => 0.6 * q + 0.4 * soft,
        Ease::Soft => soft,
        Ease::Settle => 1.0 - (1.0 - q).powi(3),
    }
}

fn round_to(v: f64, places: i32) -> f64 {
    let k = 10f64.powi(places);
    (v * k).round() / k
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shot::ShotKind;

    fn shot(kind: ShotKind, from: (f64, f64), to: (f64, f64)) -> Shot {
        let a = Key {
            t: 0.0,
            z: 1.12,
            cx: from.0,
            cy: from.1,
        };
        let b = Key {
            t: 1.0,
            z: 1.14,
            cx: to.0,
            cy: to.1,
        };
        Shot {
            kind,
            keys: [a, b, b],
            count: 2,
            eases: [Ease::Even; 2],
            bubble: false,
        }
    }

    /// Recap Forge: a shot that pans carries its depth the pan's way; one
    /// that does not, either way by its seed.
    #[test]
    fn the_depth_travels_the_pans_way() {
        for seed in 0..50 {
            let right = Living::plan(seed, &shot(ShotKind::Pan, (0.2, 0.5), (0.8, 0.5)), 0.6, 4.0);
            let left = Living::plan(seed, &shot(ShotKind::Pan, (0.8, 0.5), (0.2, 0.5)), 0.6, 4.0);
            assert_eq!(right.dx, 1.0);
            assert_eq!(left.dx, -1.0);
        }
        let still = shot(ShotKind::Push, (0.5, 0.5), (0.51, 0.5));
        let sides: Vec<f64> = (0..50)
            .map(|s| Living::plan(s, &still, 0.6, 4.0).dx)
            .collect();
        assert!(sides.contains(&1.0) && sides.contains(&-1.0));
    }

    /// Its numbers: amplitude 0.0085, less on a short shot; the focus 0.12
    /// behind the subject and never below 0; dy within ±0.35; about one shot
    /// in four turned, by 0.3–0.9 degrees.
    #[test]
    fn the_numbers_are_recap_forges() {
        let s = shot(ShotKind::Drift, (0.45, 0.5), (0.55, 0.5));
        let mut turned = 0;
        for seed in 0..1000 {
            let l = Living::plan(seed, &s, 0.7, 4.0);
            assert!((l.amp - 0.0085).abs() < 1e-12);
            assert!((l.focus - 0.58).abs() < 1e-9);
            assert!((-0.35..=0.35).contains(&l.dy));
            #[allow(clippy::approx_constant)]
            let most = 6.28;
            assert!((0.0..=most).contains(&l.phase));
            if l.rot != 0.0 {
                turned += 1;
                assert!((0.3..=0.9).contains(&l.rot.abs()), "{l:?}");
            }
        }
        assert!((180..=320).contains(&turned), "{turned} of 1000 turned");
        assert!((Living::plan(1, &s, 0.7, 1.0).amp - 0.0051).abs() < 1e-12);
        assert_eq!(Living::plan(1, &s, 0.05, 4.0).focus, 0.0);
    }

    /// The sweep runs from one side to the other and is centred on the
    /// shot's middle; at 1080p the largest travel stays within Recap Forge's
    /// 16 pixels and a little sway.
    #[test]
    fn the_sweep_crosses_once_and_stays_small() {
        let l = Living {
            amp: AMPLITUDE,
            dx: 1.0,
            dy: 0.2,
            focus: 0.4,
            phase: 0.0,
            breath: BREATH,
            rot: 0.0,
        };
        let first = l.at(0, 121, 30, 1920);
        let last = l.at(120, 121, 30, 1920);
        assert!(first.sx < -14.0 && last.sx > 14.0, "{first:?} {last:?}");
        // The end of the sweep is the same however long the shot.
        for (frames, fps) in [(31, 30), (121, 30), (400, 30), (97, 24), (301, 60)] {
            let end = l.at(frames - 1, frames, fps, 1920);
            assert!((end.sx - 1920.0 * AMPLITUDE).abs() < 1e-9, "{end:?}");
            assert!((end.sy - 1920.0 * AMPLITUDE * 0.2).abs() < 1e-9 && end.breath.abs() < 1e-12);
        }
        for i in 0..121 {
            let d = l.at(i, 121, 30, 1920);
            assert!(d.sx.abs() <= 1920.0 * AMPLITUDE * 1.18 + 1e-9);
            assert!(d.breath.abs() <= BREATH + 1e-12);
        }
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

    /// The camera is `shot_exprs`'s: the ends of a shot are its keys, and a
    /// three-key shot passes its middle key.
    #[test]
    fn the_camera_lands_on_its_keys() {
        let s = shot(ShotKind::Pan, (0.2, 0.4), (0.8, 0.4));
        assert_eq!(camera(&s, 0.0), (1.12, 0.2, 0.4));
        let (z, cx, _) = camera(&s, 1.0);
        assert!((z - 1.14).abs() < 1e-12 && (cx - 0.8).abs() < 1e-12);
        let mid = Key {
            t: 0.3,
            z: 1.3,
            cx: 0.6,
            cy: 0.6,
        };
        let end = Key {
            t: 1.0,
            z: 1.01,
            cx: 0.5,
            cy: 0.5,
        };
        let three = Shot {
            kind: ShotKind::Reveal,
            keys: [
                Key {
                    t: 0.0,
                    z: 1.28,
                    cx: 0.6,
                    cy: 0.6,
                },
                mid,
                end,
            ],
            count: 3,
            eases: [Ease::Soft; 2],
            bubble: false,
        };
        let (z, ..) = camera(&three, 0.3);
        assert!((z - 1.3).abs() < 1e-12);
        assert_eq!(clamp(1.1, 0.99, 0.0), (1.0 - 0.5 / 1.1, 0.5 / 1.1));
    }

    #[test]
    fn impact_suppresses_breathing_without_altering_the_seeded_sweep() {
        let s = shot(ShotKind::Push, (0.5, 0.5), (0.62, 0.44));
        let normal = Living::plan_with_energy(42, &s, 0.65, 4.0, SceneEnergy::Normal);
        let impact = Living::plan_with_energy(42, &s, 0.65, 4.0, SceneEnergy::Impact);
        assert_eq!(normal.breath, BREATH);
        assert_eq!(impact.breath, 0.0);
        assert_eq!(normal.dx, impact.dx);
        assert_eq!(normal.dy, impact.dy);
        assert_eq!(normal.rot, impact.rot);
    }

    /// D-240. A panel moves its depth less and never leans; which way it goes,
    /// what stays still and when it sways are the shot's own.
    #[test]
    fn a_panel_moves_its_depth_less_and_never_turns() {
        let s = shot(ShotKind::Pan, (0.2, 0.5), (0.8, 0.5));
        let of_width = |width| Panel { width, height: 1.0 };
        let mut turned = 0;
        for seed in 0..100 {
            let full = Living::plan(seed, &s, 0.6, 4.0);
            let panel = full.on_a_panel(of_width(0.314));
            assert_eq!(panel.amp, PANEL_AMPLITUDE);
            assert_eq!(panel.rot, 0.0);
            assert_eq!(
                Living {
                    amp: full.amp,
                    rot: full.rot,
                    ..panel
                },
                full
            );
            turned += u32::from(full.rot != 0.0);
        }
        assert!(turned > 0, "a test where nothing turned shows nothing");
        // A short shot's is shortened from there, not set back to full.
        let short = Living::plan(1, &s, 0.6, 1.0).on_a_panel(of_width(0.314));
        assert!((short.amp - 0.0036).abs() < 1e-9, "{}", short.amp);
        // A webtoon strip of 800x12000 is 72 pixels wide in a 1080p film. The
        // steepest part of the fade is 1.5 over PANEL_HOLD, and depth is at
        // most 0.55 from what stays still: under 1, nothing folds.
        let full = Living::plan(1, &s, 0.6, 4.0);
        for width in [0.0375, 0.01, PANEL_NARROW, 0.314] {
            let amp = full.on_a_panel(of_width(width)).amp;
            let fold = 0.55 * amp * 1.5 / (PANEL_HOLD * width);
            assert!(fold < 0.6, "{width}: {fold}");
        }
    }
}
