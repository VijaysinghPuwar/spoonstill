//! How a Recap shot moves: slowly, and for a reason (D-249).
//!
//! A narrated still is looked at for five seconds, once. The camera's work is
//! to keep it from being a slide and to take the eye where the picture's
//! interest is — not to be noticed. So every move here has a speed limit
//! rather than a size: a shot gets a little under two hundredths closer in a
//! second and slides a fiftieth of the frame, which on a long shot adds up to a
//! tenth and on a short one is three hundredths. The camera this replaces
//! (D-224) went as close as 1.3 whatever the length, and a window that reached
//! the picture's edge halfway stopped dead there: measured over a real chapter,
//! pans stood still, crossed at up to 1 300 pixels a second, and stood still
//! again.
//!
//! What it keeps of D-224 is that a move is never repeated by the next shot,
//! that it goes to the picture's point of interest, and that a push or a pan
//! goes to a thought bubble instead when there is one (D-223).
//!
//! Three moves are only ever used for what they are for: a [`Reveal`] waits
//! until the line turns, a [`Context`] eases back out after a blow, and a
//! [`Steady`] picture has words in it to be read.
//!
//! Pure. Keys are fractions: `t` of the shot, `z` of the cover-fit frame
//! (1 is the whole picture), `cx`/`cy` of the picture. Every key's window lies
//! inside the canvas, and so does every window between two of them, so nothing
//! has to be stopped at an edge.
//!
//! [`Reveal`]: ShotKind::Reveal
//! [`Context`]: ShotKind::Context
//! [`Steady`]: ShotKind::Steady

use crate::bubble::SceneEnergy;
use crate::geometry::Panel;
use crate::hash::fnv1a_fields;
use crate::living::clamp;
use crate::phrase::inside_a_number;

/// How much closer a shot gets in a second, and the least and the most it does
/// over its length.
const CLOSER_A_SECOND: f64 = 0.017;
const CLOSER: (f64, f64) = (0.03, 0.10);

/// How far it slides in a second, as a share of the frame, and the least and
/// the most over its length.
const SLIDE_A_SECOND: f64 = 0.02;
const SLIDE: (f64, f64) = (0.04, 0.10);

/// The most of a picture that a move takes off its top; whatever else a closer
/// window leaves out comes off the bottom. The heads are at the top: on 532
/// pictures with a face in them, 4% cut none of the faces by a quarter and 10%
/// cut 54, while 10% off the bottom cut two.
const HEADROOM: f64 = 0.035;

/// How many times its usual speed a move may go to reach its least. A shot too
/// short for that goes less far.
const HURRIED: f64 = 1.25;

/// How close the camera settles when a blow lands, and how long it takes: a
/// push that is felt, a third of the punch it replaces and twice as slow.
const LANDING: f64 = 0.055;
/// See [`LANDING`].
pub const LANDING_SECONDS: f64 = 0.4;

/// The share of a line that may come before it turns, for the camera to wait
/// for the turn: enough to have looked, and not so much that going closer is
/// rushed.
const TURN: std::ops::RangeInclusive<f64> = 0.18..=0.55;

/// The shortest shots, in estimated seconds, that have time to wait and then
/// go somewhere; and, already close, to come back out.
const REVEAL_LEAST_SECONDS: f64 = 4.2;
/// See [`REVEAL_LEAST_SECONDS`].
const CONTEXT_LEAST_SECONDS: f64 = 3.0;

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

/// How a move travels from one key to the next.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ease {
    /// Moving when the shot begins and still moving when it ends, a little
    /// slower at both: its quickest is 1.23 times its average.
    Even,
    /// From still to still, for a move that starts after a wait.
    Soft,
    /// Quick, then coming to rest: a blow landing.
    Settle,
}

impl Ease {
    const fn as_str(self) -> &'static str {
        match self {
            Ease::Even => "even",
            Ease::Soft => "soft",
            Ease::Settle => "settle",
        }
    }
}

/// Which move.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShotKind {
    /// Closer, toward the point of interest.
    Push,
    /// From the point of interest out to the whole picture.
    Pull,
    /// Across, to the side the point of interest is on.
    Pan,
    /// Hardly anywhere: a quiet picture.
    Drift,
    /// The whole picture until the line turns, then closer.
    Reveal,
    /// Close for a moment, then out to the whole picture: what a blow did.
    Context,
    /// Down a tall panel from its top edge to its bottom one, close enough
    /// that it covers about half the frame's width rather than a third: how a
    /// webtoon is read (D-246). Only for a tall strip of panels (D-249).
    Scroll,
    /// As good as still, so that the words in the picture can be read.
    Steady,
    /// A blow lands: closer at once, and then barely.
    Settle,
}

impl ShotKind {
    /// A short stable name, for logs and the segment key.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            ShotKind::Push => "push",
            ShotKind::Pull => "pull",
            ShotKind::Pan => "pan",
            ShotKind::Drift => "drift",
            ShotKind::Reveal => "reveal",
            ShotKind::Context => "context",
            ShotKind::Scroll => "scroll",
            ShotKind::Steady => "steady",
            ShotKind::Settle => "settle",
        }
    }
}

/// A whole move: two or three keys, and how it travels between them.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Shot {
    /// Which move it is.
    pub kind: ShotKind,
    /// The keys, in time order; only the first [`Shot::count`] are used.
    pub keys: [Key; 3],
    /// How many keys: 2 or 3.
    pub count: usize,
    /// How it moves from the first key to the second, and to the third.
    pub eases: [Ease; 2],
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

    /// The shot, now that its narration has been measured. A landing takes the
    /// time it takes however long the picture stays; where any shot ends does
    /// not change, because the next scene may already be drawing it.
    #[must_use]
    pub fn lasting(mut self, seconds: f64) -> Shot {
        if self.kind == ShotKind::Settle {
            self.keys[1].t = (LANDING_SECONDS / seconds.max(0.1)).min(0.5);
        }
        self
    }

    /// A stable description, for the segment key and the log.
    #[must_use]
    pub fn descriptor(&self) -> String {
        let keys: Vec<String> = self
            .keys()
            .iter()
            .map(|k| format!("{:.3}/{:.4}/{:.4}/{:.4}", k.t, k.z, k.cx, k.cy))
            .collect();
        let eases: Vec<&str> = self.eases[..self.keys().len() - 1]
            .iter()
            .map(|ease| ease.as_str())
            .collect();
        format!(
            "{}{}:{}:{}",
            self.kind.as_str(),
            if self.bubble { "-bubble" } else { "" },
            keys.join(","),
            eases.join("+")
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
    /// Whether there are words in the picture.
    pub to_read: bool,
    /// Whether the picture is panels one above another ([`crate::gutter`]).
    pub stacked: bool,
    /// Where the line turns, as [`turn`] finds it.
    pub turn: Option<f64>,
    /// Whether a blow lands on the cut into it ([`crate::accent`]).
    pub settles: bool,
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
        let v = fnv1a_fields(&[b"shot-v2", &self.seed.to_le_bytes(), &self.n.to_le_bytes()]);
        #[allow(clippy::cast_precision_loss)]
        let u = (v >> 11) as f64 / (1u64 << 53) as f64;
        u
    }

    /// One of two, evenly.
    fn side(&mut self) -> f64 {
        if self.next() < 0.5 { -1.0 } else { 1.0 }
    }
}

/// The move of every scene of a film, in order.
///
/// No scene repeats the move before it, but for the pictures with words in
/// them, which are all held the same way.
#[must_use]
pub fn plan(scenes: &[ShotInput]) -> Vec<Shot> {
    let mut before: Option<(ShotKind, bool)> = None;
    scenes
        .iter()
        .map(|scene| {
            let (previous, after_a_blow) = before.map_or((None, false), |(k, b)| (Some(k), b));
            let shot = plan_one(scene, previous, after_a_blow);
            before = Some((
                shot.kind,
                scene.settles || scene.energy == SceneEnergy::Impact,
            ));
            shot
        })
        .collect()
}

/// Which move a scene makes.
fn choose(
    scene: &ShotInput,
    previous: Option<ShotKind>,
    after_a_blow: bool,
    rng: &mut Draws,
) -> ShotKind {
    if scene.to_read || scene.energy == SceneEnergy::System {
        return ShotKind::Steady;
    }
    if scene.settles {
        return ShotKind::Settle;
    }
    let free = |kind: ShotKind| previous != Some(kind);
    // Not while the blows are still coming.
    if after_a_blow
        && scene.energy != SceneEnergy::Impact
        && scene.seconds >= CONTEXT_LEAST_SECONDS
        && free(ShotKind::Context)
    {
        return ShotKind::Context;
    }
    if scene.turn.is_some() && scene.seconds >= REVEAL_LEAST_SECONDS && free(ShotKind::Reveal) {
        return ShotKind::Reveal;
    }

    let [push, pull, pan, drift] = match scene.energy {
        SceneEnergy::Impact => [5.0, 0.8, 0.8, 0.6],
        SceneEnergy::Calm => [1.2, 3.0, 1.0, 3.0],
        SceneEnergy::Normal | SceneEnergy::System => [3.0, 2.0, 1.6, 1.6],
    };
    let mut options = vec![
        (ShotKind::Push, push),
        (ShotKind::Pull, pull),
        (ShotKind::Drift, drift),
    ];
    // A panel is not slid sideways across its own blur. And nothing is slid up
    // or down: that takes its room from the top, where the heads are.
    let (across, down) = scene
        .panel
        .map_or((true, true), |p| (p.width > 0.99, p.height > 0.99));
    if across {
        options.push((ShotKind::Pan, pan));
    }
    // Not one drawing: its head is at the top, and this ends at the bottom. And
    // not to a trusted thought bubble, which has a move of its own.
    if !across
        && down
        && scene.stacked
        && scene.panel.is_some_and(|p| p.width <= TALL_PANEL)
        && scene.seconds >= SCROLL_LEAST_SECONDS
        && scene.bubble.is_none()
    {
        options.push((ShotKind::Scroll, 6.0));
    }
    options.retain(|(kind, _)| free(*kind));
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
    kind
}

fn plan_one(scene: &ShotInput, previous: Option<ShotKind>, after_a_blow: bool) -> Shot {
    let mut rng = Draws {
        seed: scene.seed,
        n: 0,
    };
    let kind = choose(scene, previous, after_a_blow, &mut rng);

    // A push or a pan in a picture with a trusted thought bubble goes to the
    // bubble (D-223) — the zoom or the slide the author asked for. The rest go
    // by the picture's first point of interest.
    let on_canvas = |at| scene.panel.map_or(at, |panel| panel.on_canvas(at));
    let to_bubble = scene
        .bubble
        .filter(|_| matches!(kind, ShotKind::Push | ShotKind::Pan));
    let point = on_canvas(to_bubble.unwrap_or(scene.points[0]));

    let dur = scene.seconds;
    let vary = 0.85 + 0.3 * rng.next();
    let far = |a_second: f64, (least, most): (f64, f64), seconds: f64| {
        let least = least.min(HURRIED * a_second * seconds);
        (a_second * seconds * vary).clamp(least, most)
    };
    let closer = |seconds: f64| far(CLOSER_A_SECOND, CLOSER, seconds);
    // The lowest that the middle of a window at `z` may be, with no more than
    // the headroom gone from the top of the picture.
    let height = scene.panel.map_or(1.0, |p| p.height);
    let lowest = |z: f64| (1.0 - height) / 2.0 + HEADROOM * height + 0.5 / z;
    // A window at `z` with its middle most of the way to a place, and inside
    // the picture.
    let toward = |t: f64, z: f64, (x, y): (f64, f64)| {
        let (cx, cy) = clamp(z, 0.5 + (x - 0.5) * 0.8, 0.5 + (y - 0.5) * 0.8);
        let cy = cy.min(lowest(z));
        Key { t, z, cx, cy }
    };
    let whole = |t: f64, z: f64| Key {
        t,
        z,
        cx: 0.5,
        cy: 0.5,
    };
    // A slide of `s` fills the room a zoom of 1/(1-s) makes for it.
    let slide = far(SLIDE_A_SECOND, SLIDE, dur);
    let room = 1.0 / (1.0 - slide);
    let toward_it = |at: f64, side: f64| {
        if (at - 0.5).abs() < 0.04 {
            side
        } else {
            (at - 0.5).signum()
        }
    };

    let two = |a: Key, b: Key| ([a, b, b], 2);
    let mut eases = [Ease::Even; 2];
    let (keys, count) = match kind {
        ShotKind::Push => two(whole(0.0, 1.0), toward(1.0, 1.0 + closer(dur), point)),
        ShotKind::Pull => two(toward(0.0, 1.0 + closer(dur), point), whole(1.0, 1.0)),
        ShotKind::Pan => {
            let way = toward_it(point.0, rng.side());
            let y = toward(0.0, room, point).cy;
            let at = |t: f64, way: f64| Key {
                t,
                z: room,
                cx: 0.5 + way * slide / 2.0,
                cy: y,
            };
            two(at(0.0, -way), at(1.0, way))
        }
        ShotKind::Drift => {
            // Mostly along the way the picture fills the frame.
            let across = scene.panel.is_none_or(|p| p.width > 0.99);
            let (far, little) = (HEADROOM / 2.0, 0.007);
            let length = 2.0 * f64::hypot(far, little);
            let part = (HURRIED * SLIDE_A_SECOND * dur / length).min(1.0);
            let (far, little) = (far * part, little * part);
            let (dx, dy) = if across { (far, little) } else { (little, far) };
            let (dx, dy) = (dx * rng.side(), dy * rng.side());
            let z = 1.05 + 0.015 * rng.next();
            let middle = lowest(z).min(0.5 + dy.abs()) - dy.abs();
            let at = |t: f64, way: f64| Key {
                t,
                z,
                cx: 0.5 + way * dx,
                cy: middle + way * dy,
            };
            two(at(0.0, -1.0), at(1.0, 1.0))
        }
        ShotKind::Reveal => {
            let turn = scene.turn.unwrap_or(0.3);
            eases = [Ease::Soft; 2];
            let near = 1.0 + closer(dur * (1.0 - turn)).max(0.045);
            (
                [whole(0.0, 1.0), whole(turn, 1.0), toward(1.0, near, point)],
                3,
            )
        }
        ShotKind::Context => {
            let wait = 0.18;
            eases = [Ease::Soft; 2];
            let near = 1.0 + closer(dur * (1.0 - wait)).max(0.05);
            (
                [
                    toward(0.0, near, point),
                    toward(wait, near, point),
                    whole(1.0, 1.0),
                ],
                3,
            )
        }
        ShotKind::Scroll => {
            // As close as the time allows at a speed the eye can follow: the
            // window is 1/z of the canvas high, so there are z - 1 frames of
            // picture to pass.
            let z = 1.0 + (dur / SCROLL_SECONDS_A_FRAME).min(SCROLL_CLOSEST);
            let half = 0.5 / z;
            let at = |t: f64, cy: f64| Key { t, z, cx: 0.5, cy };
            two(at(0.0, half), at(1.0, 1.0 - half))
        }
        ShotKind::Steady => {
            let (a, b) = if rng.side() < 0.0 {
                (1.0, 1.016)
            } else {
                (1.016, 1.0)
            };
            two(whole(0.0, a), whole(1.0, b))
        }
        ShotKind::Settle => {
            eases = [Ease::Settle, Ease::Soft];
            let near = 1.0 + LANDING;
            let rest = near + (0.006 * dur).min(0.03);
            // The landing is on the point, and what follows stays with it.
            let landed = toward(0.5, near, point);
            let landed = Key {
                cy: landed.cy.min(lowest(rest)),
                ..landed
            };
            (
                [
                    whole(0.0, 1.0),
                    landed,
                    Key {
                        t: 1.0,
                        z: rest,
                        ..landed
                    },
                ],
                3,
            )
        }
    };
    Shot {
        kind,
        keys,
        count,
        eases,
        bubble: to_bubble.is_some(),
    }
    .lasting(dur)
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

/// Where a line turns toward something, as a share of its words: *"He opened
/// the box — and it was empty."* `None` for a line that does not, or that does
/// too early to have looked or too late to go anywhere.
///
/// It is also where the voice waits, which is what makes it the moment to
/// move. A pair of dashes is a parenthesis, and turns nothing.
#[must_use]
pub fn turn(narration: &str) -> Option<f64> {
    let (mut words, mut inside) = (0_u32, false);
    let mut turns: Vec<u32> = Vec::new();
    // The dashes of the sentence being read.
    let mut dashes: Vec<u32> = Vec::new();
    for (at, c) in narration.char_indices() {
        let (before, after) = (&narration[..at], &narration[at + c.len_utf8()..]);
        let next = after.chars().next();
        let then_a_space = next.is_none_or(char::is_whitespace);
        // Not *7:30*, not *well-known* and not *1990–1995*.
        let long = matches!(c, '\u{2014}' | '\u{2013}') && !inside_a_number(before, after);
        let dash = long || (c == '-' && !inside && then_a_space);
        let waits =
            c == '\u{2026}' || (c == ':' && then_a_space) || (c == '.' && next == Some('.'));
        if dash {
            dashes.push(words);
        } else if waits {
            turns.push(words);
        }
        if dash || waits || c.is_whitespace() {
            inside = false;
        } else if c.is_alphanumeric() && !inside {
            inside = true;
            words += 1;
        }
        if next.is_none() || (matches!(c, '.' | '!' | '?' | '\u{0964}') && then_a_space) {
            if let [only] = dashes[..] {
                turns.push(only);
            }
            dashes.clear();
        }
    }
    turns.sort_unstable();
    turns
        .into_iter()
        .map(|said| f64::from(said) / f64::from(words.max(1)))
        .find(|share| TURN.contains(share))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::living::camera;

    fn input(seed: u64, seconds: f64, bubble: Option<(f64, f64)>) -> ShotInput {
        ShotInput {
            seconds,
            points: [(0.71, 0.65), (0.31, 0.43)],
            bubble,
            energy: SceneEnergy::Normal,
            panel: None,
            to_read: false,
            stacked: false,
            turn: None,
            settles: false,
            seed,
        }
    }

    const fn panel(width: f64, height: f64) -> Option<Panel> {
        Some(Panel { width, height })
    }

    /// Every sort of scene there is, at every length, `each` times over.
    fn every_sort(each: u64) -> Vec<ShotInput> {
        let mut scenes = Vec::new();
        for seconds in [0.7, 1.2, 2.0, 3.1, 3.4, 4.3, 5.0, 8.0, 14.0] {
            for panel in [None, panel(0.75, 1.0), panel(0.316, 1.0), panel(1.0, 0.42)] {
                for energy in [
                    SceneEnergy::Normal,
                    SceneEnergy::Impact,
                    SceneEnergy::Calm,
                    SceneEnergy::System,
                ] {
                    for (n, bubble) in (0..each).flat_map(|n| [(n, None), (n, Some((0.9, 0.1)))]) {
                        scenes.push(ShotInput {
                            energy,
                            panel,
                            turn: (n % 3 == 0).then_some(0.3),
                            settles: n % 7 == 0,
                            to_read: n % 11 == 0,
                            stacked: n % 2 == 1,
                            ..input(n * 7919 + scenes.len() as u64, seconds, bubble)
                        });
                    }
                }
            }
        }
        scenes
    }

    /// D-249. The camera before this aimed past the picture's edge and let the
    /// window be stopped there: a pan stood still, lurched, and stood still.
    /// No window here is ever outside the picture, so none is ever stopped.
    #[test]
    fn no_window_is_ever_stopped_at_an_edge() {
        let scenes = every_sort(24);
        for (scene, shot) in scenes.iter().zip(plan(&scenes)) {
            for step in 0..=100 {
                let (z, cx, cy) = camera(&shot, f64::from(step) / 100.0);
                let held = clamp(z, cx, cy);
                assert!(
                    (held.0 - cx).abs() < 1e-9 && (held.1 - cy).abs() < 1e-9,
                    "{shot:?} for {scene:?} at {step}%"
                );
                assert!(z >= 1.0);
            }
        }
    }

    /// D-249. A face is still there when its scene ends, and is there when it
    /// begins: no move takes more than the headroom off the top of a drawing,
    /// or more than a tenth off any other side, at any moment. One picture was
    /// read down past its speaker's face and another tilted down until the
    /// frame cut through the eyes.
    #[test]
    fn a_drawing_keeps_its_head() {
        let (mut most, mut highest) = (0.0_f64, 0.0_f64);
        let mut scenes = every_sort(24);
        for (n, scene) in scenes.iter_mut().enumerate() {
            scene.stacked = false;
            // Whatever it is about is at the bottom, which is what drew it down.
            scene.points[0].1 = if n % 2 == 0 { 0.65 } else { 1.0 };
        }
        for (scene, shot) in scenes.iter().zip(plan(&scenes)) {
            let height = scene.panel.map_or(1.0, |p| p.height);
            for step in 0..=20 {
                let (z, cx, cy) = camera(&shot, f64::from(step) / 20.0);
                let half = 0.5 / z;
                let above = (cy - half - (1.0 - height) / 2.0) / height;
                assert!(
                    above <= HEADROOM + 1e-9,
                    "{above} off the top: {shot:?} for {scene:?} at {step}"
                );
                let out = (cx - half).max(1.0 - cx - half).max(1.0 - cy - half);
                assert!(out <= 0.101, "{out}: {shot:?} for {scene:?} at {step}");
                (most, highest) = (most.max(out), highest.max(above));
            }
        }
        // And it does go close, and lower where there is something lower.
        assert!(most > 0.05 && highest > 0.03, "{most} {highest}");
    }

    /// D-249, the point of it. On screen nothing crosses more than a thirtieth
    /// of the frame in a second or grows by more than 4% — but for a tall
    /// strip read down, which has its own limit, and the moment a blow lands.
    #[test]
    fn no_move_is_quick() {
        let scenes = every_sort(24);
        let mut quickest: (f64, f64) = (0.0, 0.0);
        for (scene, shot) in scenes.iter().zip(plan(&scenes)) {
            if shot.kind == ShotKind::Scroll {
                continue;
            }
            let landed = if shot.kind == ShotKind::Settle {
                shot.keys[1].t
            } else {
                0.0
            };
            for step in 0..200 {
                let (from, to) = (f64::from(step) / 200.0, f64::from(step + 1) / 200.0);
                if from < landed {
                    continue;
                }
                let (a, b) = (camera(&shot, from), camera(&shot, to));
                let second = scene.seconds / 200.0;
                let slide = ((b.1 - a.1).hypot(b.2 - a.2)) * b.0 / second;
                let closer = (b.0 / a.0 - 1.0).abs() / second;
                assert!(slide <= 0.034, "{slide} a second: {shot:?} for {scene:?}");
                assert!(closer <= 0.040, "{closer} a second: {shot:?} for {scene:?}");
                quickest = (quickest.0.max(slide), quickest.1.max(closer));
            }
        }
        // And it does move.
        assert!(quickest.0 > 0.02 && quickest.1 > 0.02, "{quickest:?}");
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
            ShotKind::Drift,
        ] {
            assert!(
                shots.iter().any(|s| s.kind == kind),
                "{kind:?} never chosen"
            );
        }
        // The rest are for something, and nothing here called for them.
        for shot in &shots {
            assert!(
                !matches!(
                    shot.kind,
                    ShotKind::Reveal
                        | ShotKind::Context
                        | ShotKind::Scroll
                        | ShotKind::Steady
                        | ShotKind::Settle
                ),
                "{shot:?}"
            );
        }
    }

    /// A push goes to the point of interest and a pull comes from it; a pan
    /// ends on its side of the picture. For something low that is as far down
    /// as the headroom lets it go, and for something high it is the top edge.
    #[test]
    fn a_move_goes_to_what_the_picture_is_about() {
        let above = |k: Key| k.cy - 0.5 / k.z;
        for low in [true, false] {
            let film: Vec<ShotInput> = (0..300)
                .map(|i| ShotInput {
                    points: [(0.71, if low { 0.85 } else { 0.1 }), (0.31, 0.43)],
                    ..input(i, 5.0, None)
                })
                .collect();
            for shot in plan(&film) {
                let (a, b) = (shot.keys[0], shot.last());
                let close = match shot.kind {
                    ShotKind::Push => b,
                    ShotKind::Pull => a,
                    ShotKind::Pan => {
                        assert!(b.cx > a.cx && b.cy == a.cy && b.z == a.z, "{shot:?}");
                        b
                    }
                    _ => continue,
                };
                assert!(close.z > 1.0 && close.cx > 0.5, "{shot:?}");
                let aimed = if low { HEADROOM } else { 0.0 };
                assert!((above(close) - aimed).abs() < 1e-9, "{shot:?}");
            }
        }
    }

    /// D-223. In a picture with a bubble, a push or a pan goes to it, and the
    /// other moves do not.
    #[test]
    fn a_push_or_a_pan_goes_to_the_bubble() {
        let scenes: Vec<ShotInput> = (0..300).map(|i| input(i, 5.0, Some((0.2, 0.18)))).collect();
        let shots = plan(&scenes);
        for shot in &shots {
            let aimed = matches!(shot.kind, ShotKind::Push | ShotKind::Pan);
            assert_eq!(shot.bubble, aimed, "{shot:?}");
            if aimed {
                assert!(shot.last().cx < 0.5 && shot.last().cy < 0.5, "{shot:?}");
            }
        }
        let to_it = shots.iter().filter(|s| s.bubble).count();
        assert!((90..=220).contains(&to_it), "{to_it} of 300");
    }

    /// D-240. A panel's points are places in the panel, and it is never slid
    /// sideways across its own blur.
    #[test]
    fn a_panels_shot_is_aimed_at_the_panel_and_stays_on_it() {
        let narrow = |i| ShotInput {
            points: [(1.0, 0.5), (0.5, 0.5)],
            panel: panel(0.05, 1.0),
            ..input(i, 3.0, None)
        };
        for shot in plan(&(0..300).map(narrow).collect::<Vec<_>>()) {
            assert_ne!(shot.kind, ShotKind::Pan);
            for key in shot.keys() {
                // The point is the panel's right edge, a fortieth of the
                // canvas from its middle.
                assert!((key.cx - 0.5).abs() <= 0.0201, "{shot:?}");
            }
        }
        let wide = |i| ShotInput {
            panel: panel(1.0, 0.42),
            ..input(i, 5.0, None)
        };
        let shots = plan(&(0..300).map(wide).collect::<Vec<_>>());
        assert!(shots.iter().any(|s| s.kind == ShotKind::Pan));
    }

    /// D-249. Words in a picture are held still, whatever else the scene is.
    #[test]
    fn a_picture_with_words_in_it_is_held_still() {
        for energy in [
            SceneEnergy::Normal,
            SceneEnergy::Impact,
            SceneEnergy::System,
        ] {
            let film: Vec<ShotInput> = (0..60)
                .map(|i| ShotInput {
                    to_read: true,
                    settles: i % 2 == 0,
                    turn: Some(0.3),
                    energy,
                    panel: if i % 3 == 0 { panel(0.316, 1.0) } else { None },
                    ..input(i, 6.0, Some((0.8, 0.2)))
                })
                .collect();
            for shot in plan(&film) {
                assert_eq!(shot.kind, ShotKind::Steady);
                for key in shot.keys() {
                    assert!(key.z <= 1.02 && (key.cx, key.cy) == (0.5, 0.5), "{shot:?}");
                }
            }
        }
        // A status window is one whether or not its letters were made out.
        let window = ShotInput {
            energy: SceneEnergy::System,
            ..input(1, 6.0, None)
        };
        assert_eq!(plan(&[window])[0].kind, ShotKind::Steady);
    }

    /// D-249. The camera waits for the line to turn, on a shot with the time
    /// for it, and does not do so twice running.
    #[test]
    fn a_reveal_waits_for_the_line_to_turn() {
        let turning = |i, seconds| ShotInput {
            turn: Some(0.4),
            ..input(i, seconds, None)
        };
        let shots = plan(&(0..40).map(|i| turning(i, 6.0)).collect::<Vec<_>>());
        for (at, shot) in shots.iter().enumerate() {
            assert_eq!(shot.kind == ShotKind::Reveal, at % 2 == 0, "scene {at}");
            if shot.kind == ShotKind::Reveal {
                assert_eq!(camera(shot, 0.0), camera(shot, 0.4), "it moved early");
                assert!(camera(shot, 1.0).0 > 1.04, "{shot:?}");
            }
        }
        for shot in plan(&(0..40).map(|i| turning(i, 4.0)).collect::<Vec<_>>()) {
            assert_ne!(shot.kind, ShotKind::Reveal, "too short to wait");
        }
    }

    /// D-249. After a blow the camera comes back out to show what it did, and
    /// at no other time.
    #[test]
    fn the_shot_after_a_blow_comes_back_out() {
        let blow = ShotInput {
            settles: true,
            ..input(1, 4.0, None)
        };
        let action = ShotInput {
            energy: SceneEnergy::Impact,
            ..input(1, 4.0, None)
        };
        let quiet = input(1, 4.0, None);
        for seed in 0..100 {
            let after = |before: ShotInput, seconds| plan(&[before, input(seed, seconds, None)])[1];
            for before in [blow, action] {
                let shot = after(before, 5.0);
                assert_eq!(shot.kind, ShotKind::Context);
                assert_eq!(camera(&shot, 0.0), camera(&shot, 0.18), "a moment first");
                assert!(shot.keys[0].z >= 1.05 && shot.last().z == 1.0, "{shot:?}");
                assert_ne!(after(before, 2.5).kind, ShotKind::Context, "no time");
                let blows = plan(&[before, action]);
                assert_ne!(blows[1].kind, ShotKind::Context, "it is not over");
            }
            assert_ne!(after(quiet, 5.0).kind, ShotKind::Context);
        }
    }

    /// D-249. A blow lands in the same time whatever is said over it, and
    /// knowing the time changes nothing about where the shot ends.
    #[test]
    fn a_landing_takes_the_same_time_in_every_shot() {
        for seconds in [2.0, 3.7, 9.0] {
            let planned = plan(&[ShotInput {
                settles: true,
                ..input(5, 4.0, None)
            }])[0];
            let shot = planned.lasting(seconds);
            assert_eq!(shot.kind, ShotKind::Settle);
            assert!((shot.keys[1].t * seconds - LANDING_SECONDS).abs() < 1e-9);
            assert_eq!(shot.last(), planned.last());
            assert!((shot.keys[1].z - 1.055).abs() < 1e-9);
            assert!(shot.last().z - shot.keys[1].z <= 0.03 + 1e-9, "{shot:?}");
        }
        let push = plan(&[input(5, 4.0, None)])[0];
        assert_eq!(push.lasting(9.0), push, "nothing else depends on it");
    }

    #[test]
    fn the_same_scene_moves_the_same_way() {
        let film = [input(7, 4.0, None), input(8, 4.0, None)];
        assert_eq!(plan(&film), plan(&film));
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
    fn a_line_turns_where_it_says_so() {
        let near = |line: &str, share: f64| {
            let found = turn(line).unwrap_or_else(|| panic!("no turn in {line}"));
            assert!((found - share).abs() < 1e-9, "{found} in {line}");
        };
        near("He opened the box—and it was empty.", 0.5);
        near("She waited all night… and nobody ever came.", 0.5);
        near("She waited all night... and nobody ever came.", 0.5);
        near(
            "Three things were missing: the lamp, the rope and the map.",
            4.0 / 11.0,
        );
        near("The lamp was out - somebody had been here.", 0.5);
        near(
            "Nobody came. The lamp was out—somebody had been in the house.",
            0.5,
        );
        for line in [
            "The kettle sang while the snow came down outside.",
            // Too early to have looked at anything, and too late to go closer.
            "Empty—and it had been locked since the day she left it there.",
            "Nobody in the whole valley had ever seen it before—nobody.",
            "The 7:30 train left the well-known station on time.",
            "He ran the mill from 1990\u{2013}1995 and then sold it.",
            // An aside is not a turn.
            "The baker\u{2014}a man of few words\u{2014}closed his shop for the winter.",
            "The old well - dry for years - was full again.",
            "It ended there—",
            "",
        ] {
            assert_eq!(turn(line), None, "{line}");
        }
    }

    #[test]
    fn a_blow_is_pushed_into_and_a_quiet_scene_is_not() {
        let share = |energy: SceneEnergy, kinds: &[ShotKind]| {
            (0..400)
                .filter(|i| {
                    let scene = ShotInput {
                        energy,
                        ..input(*i, 5.0, None)
                    };
                    kinds.contains(&plan_one(&scene, None, false).kind)
                })
                .count()
        };
        let (push, out) = ([ShotKind::Push], [ShotKind::Pull, ShotKind::Drift]);
        assert!(share(SceneEnergy::Impact, &push) > 200);
        assert!(share(SceneEnergy::Calm, &push) < 90);
        assert!(share(SceneEnergy::Calm, &out) > 200);
        assert!(share(SceneEnergy::Impact, &out) < 90);
    }

    /// A tall strip of panels.
    fn tall(seed: u64, seconds: f64) -> ShotInput {
        ShotInput {
            panel: panel(0.316, 1.0),
            stacked: true,
            ..input(seed, seconds, None)
        }
    }

    /// D-246. A tall strip is read from its top edge to its bottom one, never
    /// past either, no faster on average than a frame in ten planned seconds.
    #[test]
    fn a_scroll_reads_a_tall_strip_from_edge_to_edge_and_not_too_fast() {
        for seconds in [4.0, 5.0, 9.0] {
            let mut seen = 0;
            for seed in 0..400 {
                let shot = plan_one(&tall(seed, seconds), None, false);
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
                assert!(a.z > 1.25, "closer than any other move: {}", a.z);
            }
            assert!((120..260).contains(&seen), "{seen} of 400 at {seconds} s");
        }
    }

    /// D-246. Nothing else scrolls: not a tall picture that is one drawing, not
    /// a picture that fills the frame, not a square, not a shot too short to
    /// follow, not one with a bubble to go to or words to read. And never two
    /// together.
    #[test]
    fn only_a_tall_strip_with_the_time_for_it_scrolls() {
        let scrolls = |make: &dyn Fn(u64) -> ShotInput| {
            (0..300).any(|seed| plan_one(&make(seed), None, false).kind == ShotKind::Scroll)
        };
        assert!(scrolls(&|s| tall(s, 5.0)));
        assert!(!scrolls(&|s| ShotInput {
            stacked: false,
            ..tall(s, 5.0)
        }));
        assert!(!scrolls(&|s| ShotInput {
            stacked: true,
            ..input(s, 5.0, None)
        }));
        assert!(!scrolls(&|s| tall(s, 3.9)));
        assert!(!scrolls(&|s| ShotInput {
            panel: panel(0.5625, 1.0),
            ..tall(s, 5.0)
        }));
        assert!(!scrolls(&|s| ShotInput {
            bubble: Some((0.5, 0.2)),
            ..tall(s, 5.0)
        }));
        assert!(!scrolls(&|s| ShotInput {
            to_read: true,
            ..tall(s, 5.0)
        }));
        let film: Vec<ShotInput> = (0..200).map(|s| tall(s, 5.0)).collect();
        for pair in plan(&film).windows(2) {
            assert!(pair[0].kind != pair[1].kind);
        }
    }
}
