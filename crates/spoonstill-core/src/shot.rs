//! How a Recap shot moves: Recap Forge's camera, number for number (D-224).
//!
//! The author's reference film was measured frame by frame against its own
//! source pictures: twenty shots, zoom and window centre at five moments
//! each, every frame found in its picture at a correlation of 0.8 to 0.97.
//! Its camera is Recap Forge's `plan_camera`, and that is what is here — the
//! seven moves (push, pull, pan, tilt, travel, reveal, drift), their zooms
//! and their easing, a move never repeated by the next shot, and pushes,
//! pulls and travels aimed at the picture's two points of interest. Those
//! points come from Recap Forge's `saliency_points`, ported to the kit; for
//! the nine pushes and pulls of the reference they predict the measured
//! window to within 0.01 of the picture.
//!
//! Pure. Keys are fractions: `t` of the shot, `z` of the cover-fit frame
//! (1 is the whole picture), `cx`/`cy` of the picture. Each scene's visual and
//! spoken [`SceneEnergy`] shades the move weights and easing just as Recap
//! Forge's `plan_camera` does.

use crate::bubble::SceneEnergy;
use crate::geometry::Panel;
use crate::hash::fnv1a_fields;

/// The closest a planned move goes to a panel (D-240): film-maker's
/// `GENTLE_ZOOM`. Only the reveal, which opens at 1.28, is held back by it; the scroll,
/// whose point is to be closer, is not. A
/// punch on the cut still adds its own on top while it lasts.
pub const PANEL_CLOSEST: f64 = 1.25;

/// A panel covering this share of the canvas's width or less is tall enough to
/// be read down (D-246): 3:4 and narrower in a 16:9 film, not a square.
pub const TALL_PANEL: f64 = 0.45;

/// The shortest shot a panel is read down in, in estimated seconds.
const SCROLL_LEAST_SECONDS: f64 = 4.0;

/// How many estimated seconds a scroll takes, on average, to pass one whole
/// frame. The rule for a pan that does not judder is about seven, and a shot
/// is planned from its text before it is spoken: on the author's 381 lines
/// the quickest ran a quarter to a third shorter than planned for.
const SCROLL_SECONDS_A_FRAME: f64 = 10.0;

/// The closest a scroll goes, on top of the whole picture.
const SCROLL_CLOSEST: f64 = 0.6;

/// One key of a move.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Key {
    /// When, as a fraction of the shot.
    pub t: f64,
    /// How close: 1 is the whole picture.
    pub z: f64,
    /// Where the window's middle is, across.
    pub cx: f64,
    /// Where the window's middle is, down.
    pub cy: f64,
}

/// How a move speeds up and slows down between keys.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ease {
    /// Starts and ends still: `(1-cos πq)/2`.
    InOutSine,
    /// Fast, then settling: `1-(1-q)³`.
    OutCubic,
    /// Starts and ends still, harder in the middle.
    InOutCubic,
}

/// Which move.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShotKind {
    Push,
    Pull,
    Pan,
    Tilt,
    Travel,
    Reveal,
    Drift,
    /// Down a tall panel from its top edge to its bottom one, close enough
    /// that it covers about half the frame's width rather than a third: how a
    /// webtoon is read (D-246). Only for a tall panel, and spoonstill's own —
    /// the seven above are Recap Forge's.
    Scroll,
}

impl ShotKind {
    /// A short stable name, for logs and the segment key.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            ShotKind::Push => "push",
            ShotKind::Pull => "pull",
            ShotKind::Pan => "pan",
            ShotKind::Tilt => "tilt",
            ShotKind::Travel => "travel",
            ShotKind::Reveal => "reveal",
            ShotKind::Drift => "drift",
            ShotKind::Scroll => "scroll",
        }
    }
}

/// A whole move: two or three keys, and its easing.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Shot {
    /// Which move it is.
    pub kind: ShotKind,
    /// The keys, in time order; only the first [`Shot::count`] are used.
    pub keys: [Key; 3],
    /// How many keys: 2 or 3.
    pub count: usize,
    /// How it moves between them.
    pub ease: Ease,
    /// Whether it was aimed at a thought bubble (D-223).
    pub bubble: bool,
}

impl Shot {
    /// The keys in use.
    #[must_use]
    pub fn keys(&self) -> &[Key] {
        &self.keys[..self.count.clamp(2, 3)]
    }

    /// Where it ends.
    #[must_use]
    pub fn last(&self) -> Key {
        *self.keys().last().unwrap_or(&self.keys[0])
    }

    /// A stable description, for the segment key and the log.
    #[must_use]
    pub fn descriptor(&self) -> String {
        let keys: Vec<String> = self
            .keys()
            .iter()
            .map(|k| format!("{:.3}/{:.4}/{:.4}/{:.4}", k.t, k.z, k.cx, k.cy))
            .collect();
        let ease = match self.ease {
            Ease::InOutSine => "sine",
            Ease::OutCubic => "out-cubic",
            Ease::InOutCubic => "cubic",
        };
        format!(
            "{}{}:{}:{ease}",
            self.kind.as_str(),
            if self.bubble { "-bubble" } else { "" },
            keys.join(",")
        )
    }
}

/// What the planner knows about a scene before it is rendered.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ShotInput {
    /// How long the shot will be, estimated from its narration.
    pub seconds: f64,
    /// The picture's two points of interest, as fractions.
    pub points: [(f64, f64); 2],
    /// A trusted thought bubble, where it is (D-223).
    pub bubble: Option<(f64, f64)>,
    /// Combined visual + spoken energy of the scene.
    pub energy: SceneEnergy,
    /// Where the picture is on the canvas, when it does not fill it (D-240).
    /// The points and the bubble are places in the picture; the keys planned
    /// from them are places on the canvas.
    pub panel: Option<Panel>,
    /// A stable seed for the scene.
    pub seed: u64,
}

/// A stream of uniform numbers in [0, 1) from one seed: the scene's own, so
/// a scene's move does not change when another scene does.
struct Draws {
    seed: u64,
    n: u64,
}

impl Draws {
    fn next(&mut self) -> f64 {
        self.n += 1;
        let v = fnv1a_fields(&[b"shot-v1", &self.seed.to_le_bytes(), &self.n.to_le_bytes()]);
        #[allow(clippy::cast_precision_loss)]
        let u = (v >> 11) as f64 / (1u64 << 53) as f64;
        u
    }
}

/// Recap Forge's `plan_camera` for every scene of a film, in order.
///
/// Every scene chooses among the seven moves by Recap Forge's weights, and no
/// scene repeats the move before it. In a picture with a trusted thought
/// bubble, a push zooms toward the bubble and a travel slides across to it —
/// the zoom or the slide the author asked for.
#[must_use]
pub fn plan(scenes: &[ShotInput]) -> Vec<Shot> {
    let mut previous: Option<ShotKind> = None;
    scenes
        .iter()
        .map(|scene| {
            let shot = plan_one(scene, previous);
            previous = Some(shot.kind);
            shot
        })
        .collect()
}

fn plan_one(scene: &ShotInput, previous: Option<ShotKind>) -> Shot {
    let mut rng = Draws {
        seed: scene.seed,
        n: 0,
    };
    let dur = scene.seconds;
    let mut options: Vec<(ShotKind, f64)> = vec![
        (ShotKind::Push, 3.0),
        (ShotKind::Pull, 2.0),
        (ShotKind::Pan, 2.0),
        (ShotKind::Travel, 2.2),
        (ShotKind::Tilt, 1.0),
        (ShotKind::Drift, 1.0),
    ];
    if dur > 5.5 {
        options.push((ShotKind::Reveal, 2.5));
    }
    // Not to a trusted thought bubble, which has a move of its own, and not
    // over a system panel, whose words have to stay on screen (D-246).
    let tall = scene
        .panel
        .is_some_and(|panel| panel.height > 0.99 && panel.width <= TALL_PANEL);
    if tall
        && dur >= SCROLL_LEAST_SECONDS
        && scene.bubble.is_none()
        && scene.energy != SceneEnergy::System
    {
        options.push((ShotKind::Scroll, 6.0));
    }
    let set = |opts: &mut Vec<(ShotKind, f64)>, wanted: ShotKind, f: fn(f64) -> f64| {
        for (k, w) in opts.iter_mut() {
            if *k == wanted {
                *w = f(*w);
            }
        }
    };
    match scene.energy {
        SceneEnergy::Impact => {
            set(&mut options, ShotKind::Push, |w| w + 3.0);
            set(&mut options, ShotKind::Drift, |_| 0.3);
            set(&mut options, ShotKind::Pull, |_| 1.0);
        }
        SceneEnergy::Calm => {
            set(&mut options, ShotKind::Drift, |w| w + 2.0);
            set(&mut options, ShotKind::Pull, |w| w + 1.5);
            set(&mut options, ShotKind::Push, |_| 1.5);
        }
        SceneEnergy::System => {
            set(&mut options, ShotKind::Push, |w| w + 1.5);
            set(&mut options, ShotKind::Drift, |w| w + 1.5);
            set(&mut options, ShotKind::Pan, |_| 1.0);
            set(&mut options, ShotKind::Tilt, |_| 0.5);
        }
        SceneEnergy::Normal => {}
    }
    if dur < 2.2 {
        options.retain(|(k, _)| !matches!(k, ShotKind::Travel | ShotKind::Reveal));
    }
    if options.len() > 1 {
        options.retain(|(k, _)| Some(*k) != previous);
    }
    let total: f64 = options.iter().map(|(_, w)| w).sum();
    let mut aim = rng.next() * total;
    let mut kind = options[0].0;
    for (k, w) in &options {
        kind = *k;
        if aim < *w {
            break;
        }
        aim -= w;
    }

    // Recap Forge aims at the picture's two points of interest. A push or a
    // travel in a picture with a trusted thought bubble goes to the bubble
    // instead (D-223) — the zoom or the slide the author asked for — and
    // comes from the first point, which is the character more often than
    // not. The other moves stay Recap Forge's, so a chapter where nearly
    // every picture has a bubble keeps the reference's variety.
    let on_canvas = |at| scene.panel.map_or(at, |panel| panel.on_canvas(at));
    let points = scene.points.map(on_canvas);
    let to_bubble = scene
        .bubble
        .map(on_canvas)
        .filter(|_| matches!(kind, ShotKind::Push | ShotKind::Travel));
    let (f, g) = match to_bubble {
        Some(bubble) => (bubble, points[0]),
        None => (points[0], points[1]),
    };

    let zr = 0.08 + 0.06 * rng.next();
    let key = |t: f64, z: f64, cx: f64, cy: f64| Key { t, z, cx, cy };
    let two = |a: Key, b: Key| [a, b, b];
    let mut ease = Ease::InOutSine;
    let (mut keys, count) = match kind {
        ShotKind::Push => {
            if scene.energy == SceneEnergy::Impact {
                ease = Ease::OutCubic;
            }
            let z0 = 1.0 + 0.02 * rng.next();
            let z1 = 1.0 + zr + 0.04;
            (
                two(
                    key(0.0, z0, 0.5, 0.5),
                    key(1.0, z1, 0.5 + (f.0 - 0.5) * 0.8, 0.5 + (f.1 - 0.5) * 0.8),
                ),
                2,
            )
        }
        ShotKind::Pull => {
            if rng.next() < 0.5 {
                ease = Ease::OutCubic;
            }
            (
                two(
                    key(0.0, 1.0 + zr + 0.06, f.0, f.1),
                    key(1.0, 1.01, 0.5, 0.5),
                ),
                2,
            )
        }
        ShotKind::Pan => {
            let z = 1.10 + 0.05 * rng.next();
            let left_to_right = if rng.next() < 0.7 {
                f.0 > 0.5
            } else {
                rng.next() < 0.5
            };
            let (a, b) = if left_to_right {
                (0.2, 0.8)
            } else {
                (0.8, 0.2)
            };
            (two(key(0.0, z, a, f.1), key(1.0, z + 0.02, b, f.1)), 2)
        }
        ShotKind::Tilt => {
            let z = 1.12 + 0.04 * rng.next();
            let up = rng.next() < 0.5;
            let (a, b) = if up { (0.75, 0.25) } else { (0.25, 0.75) };
            (two(key(0.0, z, f.0, a), key(1.0, z + 0.02, f.0, b)), 2)
        }
        ShotKind::Travel => {
            let z = 1.16 + 0.06 * rng.next();
            // Recap Forge travels either way; to a bubble, it ends on it.
            let (from, to) = if to_bubble.is_none() && rng.next() < 0.5 {
                (f, g)
            } else {
                (g, f)
            };
            if dur > 4.5 && to_bubble.is_none() {
                (
                    [
                        key(0.0, z, from.0, from.1),
                        key(0.65, z + 0.02, to.0, to.1),
                        key(1.0, 1.02, 0.5, 0.5),
                    ],
                    3,
                )
            } else {
                (
                    two(key(0.0, z, from.0, from.1), key(1.0, z + 0.03, to.0, to.1)),
                    2,
                )
            }
        }
        ShotKind::Reveal => {
            ease = Ease::InOutCubic;
            let z = 1.22 + 0.06;
            (
                [
                    key(0.0, z, f.0, f.1),
                    key(0.3, z + 0.02, f.0, f.1),
                    key(1.0, 1.01, 0.5, 0.5),
                ],
                3,
            )
        }
        ShotKind::Drift => {
            let z = 1.04 + 0.03 * rng.next();
            let dx = if rng.next() < 0.5 { -0.06 } else { 0.06 };
            let dy = if rng.next() < 0.5 { -0.04 } else { 0.04 };
            (
                two(
                    key(0.0, z, 0.5 - dx, 0.5 - dy),
                    key(1.0, z + 0.035, 0.5 + dx, 0.5 + dy),
                ),
                2,
            )
        }
        ShotKind::Scroll => {
            // As close as the time allows at a speed the eye can follow: the
            // window is 1/z of the canvas high, so there are z - 1 frames of
            // picture to pass.
            let z = 1.0 + (dur / SCROLL_SECONDS_A_FRAME).min(SCROLL_CLOSEST);
            let half = 0.5 / z;
            (two(key(0.0, z, 0.5, half), key(1.0, z, 0.5, 1.0 - half)), 2)
        }
    };
    if scene.panel.is_some() && kind != ShotKind::Scroll {
        for key in &mut keys {
            key.z = key.z.min(PANEL_CLOSEST);
        }
    }
    Shot {
        kind,
        keys,
        count,
        ease,
        bubble: to_bubble.is_some(),
    }
}

/// A shot's length estimated from its narration, for the moves whose choice
/// depends on it, before anything is spoken: 2.6 words a second, Recap
/// Forge's Atlas at its own pace, and four seconds for a line with no words
/// to count.
#[must_use]
pub fn estimated_seconds(narration: Option<&str>) -> f64 {
    match narration.map(|t| t.split_whitespace().count()) {
        Some(words) if words > 0 => {
            #[allow(clippy::cast_precision_loss)]
            let w = words as f64;
            0.3 + w / 2.6
        }
        _ => 4.0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn input(seed: u64, seconds: f64, bubble: Option<(f64, f64)>) -> ShotInput {
        ShotInput {
            seconds,
            points: [(0.71, 0.45), (0.31, 0.43)],
            bubble,
            energy: SceneEnergy::Normal,
            panel: None,
            seed,
        }
    }

    /// D-240. A panel gets the move it would have had, aimed at the same
    /// place in the picture, which is another place on the canvas.
    #[test]
    fn a_panels_shot_is_aimed_at_the_panel_and_never_too_close() {
        let panel = Panel {
            width: 0.314,
            height: 1.0,
        };
        let bubble = Some((0.9, 0.2));
        for seconds in [2.0, 4.0, 7.0] {
            let scenes: Vec<ShotInput> = (0..300).map(|i| input(i, seconds, bubble)).collect();
            let as_panels: Vec<ShotInput> = scenes
                .iter()
                .map(|scene| ShotInput {
                    panel: Some(panel),
                    ..*scene
                })
                .collect();
            for (full, shot) in plan(&scenes).iter().zip(plan(&as_panels)) {
                assert_eq!((full.kind, full.bubble), (shot.kind, shot.bubble));
                for (a, b) in full.keys().iter().zip(shot.keys()) {
                    assert!((b.z - a.z.min(PANEL_CLOSEST)).abs() < 1e-12);
                }
                let (was, now) = (full.last(), shot.last());
                if shot.bubble && shot.kind == ShotKind::Travel {
                    assert_eq!((was.cx, was.cy), (0.9, 0.2));
                    assert!((now.cx - 0.6256).abs() < 1e-9, "{now:?}");
                    assert!((now.cy - 0.2).abs() < 1e-9, "{now:?}");
                }
                if shot.kind == ShotKind::Push {
                    // Looking at the panel, not at the blur beside it.
                    assert!((0.343..=0.657).contains(&now.cx), "{now:?}");
                }
            }
        }
        let reveals = |panel| {
            let scenes: Vec<ShotInput> = (0..300)
                .map(|i| ShotInput {
                    panel,
                    ..input(i, 7.0, None)
                })
                .collect();
            let shots = plan(&scenes);
            shots
                .iter()
                // The one move meant to be closer (D-246).
                .filter(|s| s.kind != ShotKind::Scroll)
                .flat_map(|s| s.keys().to_vec())
                .fold(0.0, |z: f64, k| z.max(k.z))
        };
        assert!((reveals(None) - 1.30).abs() < 1e-9);
        assert_eq!(reveals(Some(panel)), PANEL_CLOSEST);
    }

    #[test]
    fn no_shot_repeats_the_move_before_it_and_every_move_is_used() {
        let scenes: Vec<ShotInput> = (0..300).map(|i| input(i, 6.0, None)).collect();
        let shots = plan(&scenes);
        for pair in shots.windows(2) {
            assert_ne!(pair[0].kind, pair[1].kind);
        }
        for kind in [
            ShotKind::Push,
            ShotKind::Pull,
            ShotKind::Pan,
            ShotKind::Tilt,
            ShotKind::Travel,
            ShotKind::Reveal,
            ShotKind::Drift,
        ] {
            assert!(
                shots.iter().any(|s| s.kind == kind),
                "{kind:?} never chosen"
            );
        }
    }

    /// Recap Forge's numbers: a push ends 1.12–1.18 times close, 80% of the
    /// way to the point; a pull starts on the point and ends at 1.01 in the
    /// middle. The reference's shot 5 measured 1.14 at (0.56, 0.46) for
    /// points (0.71, 0.45) — which is this, before the window is clamped.
    #[test]
    fn a_push_and_a_pull_are_recap_forges() {
        let shots = plan(&(0..200).map(|i| input(i, 4.0, None)).collect::<Vec<_>>());
        for s in &shots {
            match s.kind {
                ShotKind::Push => {
                    let (a, b) = (s.keys[0], s.last());
                    assert!((1.0..=1.02).contains(&a.z), "{s:?}");
                    assert!((1.12..=1.18).contains(&b.z), "{s:?}");
                    assert!((b.cx - (0.5 + 0.21 * 0.8)).abs() < 1e-9);
                }
                ShotKind::Pull => {
                    assert!((s.keys[0].cx - 0.71).abs() < 1e-9);
                    assert!((s.last().z - 1.01).abs() < 1e-9 && s.last().cx == 0.5);
                }
                _ => {}
            }
        }
    }

    /// In a picture with a bubble, a push or a travel goes to it, and the
    /// other moves stay Recap Forge's — so both happen, and nothing but a
    /// push or a travel is ever aimed at the bubble.
    #[test]
    fn a_push_or_a_travel_goes_to_the_bubble_and_the_rest_stay_recap_forges() {
        let shots = plan(
            &(0..300)
                .map(|i| input(i, 4.0, Some((0.84, 0.18))))
                .collect::<Vec<_>>(),
        );
        let to_bubble = shots.iter().filter(|s| s.bubble).count();
        assert!(
            (90..=210).contains(&to_bubble),
            "{to_bubble} of 300 went to the bubble"
        );
        for s in &shots {
            let end = s.last();
            match (s.kind, s.bubble) {
                (ShotKind::Push, true) => {
                    assert!((end.cx - (0.5 + 0.34 * 0.8)).abs() < 1e-9, "{s:?}");
                }
                (ShotKind::Travel, true) => {
                    assert!(
                        (end.cx - 0.84).abs() < 1e-9 && (end.cy - 0.18).abs() < 1e-9,
                        "{s:?}"
                    );
                    assert_eq!(s.count, 2, "a travel to a bubble ends on it");
                }
                (ShotKind::Push | ShotKind::Travel, false) => {
                    panic!("a push or travel in a bubble picture missed the bubble: {s:?}")
                }
                (_, true) => panic!("only a push or a travel goes to the bubble: {s:?}"),
                (_, false) => {}
            }
        }
        assert!(
            shots.iter().any(|s| !s.bubble),
            "the other moves still happen"
        );
    }

    #[test]
    fn short_shots_neither_travel_nor_reveal_and_only_long_ones_reveal() {
        for s in plan(&(0..200).map(|i| input(i, 2.0, None)).collect::<Vec<_>>()) {
            assert!(!matches!(s.kind, ShotKind::Travel | ShotKind::Reveal));
        }
        for s in plan(&(0..200).map(|i| input(i, 5.0, None)).collect::<Vec<_>>()) {
            assert_ne!(s.kind, ShotKind::Reveal);
        }
    }

    #[test]
    fn the_same_scene_moves_the_same_way() {
        let a = plan(&[input(7, 4.0, None), input(8, 4.0, None)]);
        let b = plan(&[input(7, 4.0, None), input(8, 4.0, None)]);
        assert_eq!(a, b);
    }

    #[test]
    fn a_shot_is_estimated_from_its_words() {
        assert!(
            (estimated_seconds(Some("one two three four five six seven eight nine ten")) - 4.146)
                .abs()
                < 0.01
        );
        assert_eq!(estimated_seconds(None), 4.0);
        assert_eq!(estimated_seconds(Some("   ")), 4.0);
    }

    #[test]
    fn impact_pushes_harder_with_out_cubic_and_calm_drifts_or_pulls() {
        let with_energy = |energy: SceneEnergy| {
            plan(
                &(0..300)
                    .map(|i| ShotInput {
                        energy,
                        ..input(i, 4.0, None)
                    })
                    .collect::<Vec<_>>(),
            )
        };
        let impact = with_energy(SceneEnergy::Impact);
        let calm = with_energy(SceneEnergy::Calm);

        let impact_pushes = impact.iter().filter(|s| s.kind == ShotKind::Push).count();
        let calm_pushes = calm.iter().filter(|s| s.kind == ShotKind::Push).count();
        assert!(
            impact_pushes > calm_pushes + 40,
            "impact pushes ({impact_pushes}) should clearly exceed calm pushes ({calm_pushes})"
        );
        assert!(
            impact
                .iter()
                .filter(|s| s.kind == ShotKind::Push)
                .all(|s| s.ease == Ease::OutCubic),
            "every impact push snaps in with OutCubic"
        );

        let calm_gentle = calm
            .iter()
            .filter(|s| matches!(s.kind, ShotKind::Drift | ShotKind::Pull))
            .count();
        let impact_gentle = impact
            .iter()
            .filter(|s| matches!(s.kind, ShotKind::Drift | ShotKind::Pull))
            .count();
        assert!(
            calm_gentle > impact_gentle + 60,
            "calm drift+pull ({calm_gentle}) should clearly exceed impact ({impact_gentle})"
        );
    }

    fn tall(seed: u64, seconds: f64) -> ShotInput {
        ShotInput {
            panel: Some(Panel {
                width: 0.316,
                height: 1.0,
            }),
            ..input(seed, seconds, None)
        }
    }

    /// D-246. A tall panel is read from its top edge to its bottom one, never
    /// past either, no faster on average than a frame in ten planned seconds.
    #[test]
    fn a_scroll_reads_a_tall_panel_from_edge_to_edge_and_not_too_fast() {
        for seconds in [4.0, 5.0, 9.0] {
            let mut seen = 0;
            for seed in 0..400 {
                let shot = plan_one(&tall(seed, seconds), None);
                if shot.kind != ShotKind::Scroll {
                    continue;
                }
                seen += 1;
                let (a, b) = (shot.keys()[0], shot.last());
                assert!((a.cy - 0.5 / a.z).abs() < 1e-9, "starts at the top: {a:?}");
                assert!(
                    (b.cy + 0.5 / b.z - 1.0).abs() < 1e-9,
                    "ends at the bottom: {b:?}"
                );
                assert!((a.cx - 0.5).abs() < 1e-9 && (b.cx - 0.5).abs() < 1e-9);
                let frames_passed = (b.cy - a.cy) * a.z;
                assert!(frames_passed / seconds <= 1.0 / 10.0 + 1e-9);
                assert!(a.z > PANEL_CLOSEST, "closer than any other move: {}", a.z);
            }
            assert!((80..240).contains(&seen), "{seen} of 400 at {seconds} s");
        }
    }

    /// D-246. Nothing else scrolls: not a picture that fills the frame, not a
    /// square, not a shot too short to follow, not one with a bubble to go to
    /// or a system panel to read. And never two together.
    #[test]
    fn only_a_tall_panel_with_the_time_for_it_scrolls() {
        let scrolls = |make: &dyn Fn(u64) -> ShotInput| {
            (0..300).any(|seed| plan_one(&make(seed), None).kind == ShotKind::Scroll)
        };
        assert!(scrolls(&|s| tall(s, 5.0)));
        assert!(!scrolls(&|s| input(s, 5.0, None)));
        assert!(!scrolls(&|s| tall(s, 3.9)));
        assert!(!scrolls(&|s| ShotInput {
            panel: Some(Panel {
                width: 0.5625,
                height: 1.0
            }),
            ..tall(s, 5.0)
        }));
        assert!(!scrolls(&|s| ShotInput {
            bubble: Some((0.5, 0.2)),
            ..tall(s, 5.0)
        }));
        assert!(!scrolls(&|s| ShotInput {
            energy: SceneEnergy::System,
            ..tall(s, 5.0)
        }));
        let film: Vec<ShotInput> = (0..200).map(|s| tall(s, 5.0)).collect();
        for pair in plan(&film).windows(2) {
            assert!(pair[0].kind != pair[1].kind);
        }
    }
}
