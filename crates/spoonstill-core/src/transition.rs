//! How one scene gives way to the next, under the Recap camera (D-221, D-249,
//! D-254).
//!
//! About seven cuts in ten are only cuts: the next picture is there, and the
//! story goes on. The others are drawn, and each has a reason that is in the
//! story or in the two shots:
//!
//! - time has passed, or the story is elsewhere — a slow dissolve, a dip to
//!   black, the people of one scene lingering in the next;
//! - the pictures say it is another place — an uneven wipe, one picture coming
//!   over the other;
//! - the camera was going somewhere, and the next shot goes on the same way —
//!   the pictures pass by like one long picture, or the camera goes on into
//!   the one and comes out in the other;
//! - it had stopped on what somebody thinks — the next scene opens out of the
//!   thought, and what somebody only says is followed by a cut;
//! - a blow lands — a flash that is over in a third of a second;
//! - it is quiet — a dissolve, or one picture going out of focus into another.
//!
//! An effect wears out: one that was just used counts for little, whatever the
//! reason for it, and a cut that follows a drawn one has to have a good reason
//! to be drawn too ([`plan`]).
//!
//! They are drawn by spoonstill from both scenes' own frames while both still
//! move, in the first moments of the incoming scene, so every segment stays its
//! own, the scenes still render in parallel, and the film is still joined by
//! copying. Two earlier sets are gone: FFmpeg's own, from held frames and with
//! hard edges (D-221), and a film with none, which was one straight cut after
//! another (D-249).
//!
//! Pure.

use crate::hash::lot;
use crate::lettering::Area;
use crate::look::SceneEnergy;
use crate::shot::{Shot, Travel};

/// Which way something goes across the screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Way {
    /// To the left, as when the camera goes right.
    Left,
    /// To the right.
    Right,
    /// Up, as when the camera goes down.
    Up,
    /// Down.
    Down,
}

impl Way {
    /// A short stable name.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Way::Left => "left",
            Way::Right => "right",
            Way::Up => "up",
            Way::Down => "down",
        }
    }

    /// Across and down, one of them 1 or -1 and the other 0.
    #[must_use]
    pub const fn step(self) -> (f64, f64) {
        match self {
            Way::Left => (-1.0, 0.0),
            Way::Right => (1.0, 0.0),
            Way::Up => (0.0, -1.0),
            Way::Down => (0.0, 1.0),
        }
    }
}

/// What a scene opens with, when it does not simply cut.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Transition {
    /// The film's first scene, out of black.
    FadeIn,
    /// One picture into the other, as light mixes.
    Dissolve,
    /// The same, the room first and whoever is in it last.
    Linger,
    /// The one goes out of focus and the other comes into it.
    Focus,
    /// Through black.
    Dip,
    /// The brightest parts bloom until they cover the change.
    Glow,
    /// The next picture is there at once, under a flash.
    Flash,
    /// Both pass by, side by side, and blurred as they do.
    Slide(Way),
    /// The same in half the time: the camera swings round.
    Whip(Way),
    /// The next one comes over the last, with its shadow before it.
    Cover(Way),
    /// The next one spreads over the last with a soft, uneven edge.
    Ink(Way),
    /// On into the one picture, and out in the other.
    Through,
    /// The next one opens out of a place in the last.
    Iris,
    /// Both go across together, quickly and then slowly, the next one coming
    /// through as it does: the Story camera's change of place (D-259).
    Glide,
    /// Out of black, after a scene that ended on it: the Story camera's change
    /// of day (D-259).
    Dawn,
}

impl Transition {
    /// A short stable name, for logs and the segment key.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Transition::FadeIn => "fade-in",
            Transition::Dissolve => "dissolve",
            Transition::Linger => "linger",
            Transition::Focus => "focus",
            Transition::Dip => "dip",
            Transition::Glow => "glow",
            Transition::Flash => "flash",
            Transition::Slide(_) => "slide",
            Transition::Whip(_) => "whip",
            Transition::Cover(_) => "cover",
            Transition::Ink(_) => "ink",
            Transition::Through => "through",
            Transition::Iris => "iris",
            Transition::Glide => "glide",
            Transition::Dawn => "dawn",
        }
    }

    /// Which way it goes, when it goes one way.
    #[must_use]
    pub const fn way(self) -> Option<Way> {
        match self {
            Transition::Slide(way)
            | Transition::Whip(way)
            | Transition::Cover(way)
            | Transition::Ink(way) => Some(way),
            _ => None,
        }
    }

    /// How long it lasts: long enough to be followed, and over before it is
    /// studied.
    #[must_use]
    pub const fn seconds(self) -> f64 {
        match self {
            Transition::FadeIn | Transition::Dissolve => 0.60,
            Transition::Linger => 1.05,
            Transition::Focus | Transition::Ink(_) => 0.95,
            Transition::Dip => 1.10,
            Transition::Glow => 0.85,
            Transition::Flash => 0.36,
            Transition::Slide(_) => 0.66,
            Transition::Whip(_) => 0.42,
            Transition::Cover(_) => 0.72,
            Transition::Through => 0.70,
            Transition::Iris => 0.80,
            // Ten frames of 30, and four of black and fifteen of light: as the
            // film they were measured on has them.
            Transition::Glide => 0.334,
            Transition::Dawn => 0.634,
        }
    }

    /// Whether the scene before is drawn on under it.
    #[must_use]
    pub const fn needs_previous(self) -> bool {
        !matches!(
            self,
            Transition::FadeIn | Transition::Flash | Transition::Dawn
        )
    }

    /// Whether it is seen as an effect rather than as a change of picture.
    const fn is_loud(self) -> bool {
        matches!(
            self,
            Transition::Whip(_)
                | Transition::Through
                | Transition::Iris
                | Transition::Flash
                | Transition::Glow
                | Transition::Dip
        )
    }
}

/// A transition as one cut has it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Drawn {
    /// Which.
    pub kind: Transition,
    /// How long, before the scene's own length caps it.
    pub seconds: f64,
    /// Why, for the log.
    pub because: &'static str,
}

/// The most of a scene that its opening may take.
const MOST_OF_A_SCENE: f64 = 0.30;

impl Drawn {
    /// How the film begins.
    pub const OPENING: Drawn = Drawn {
        kind: Transition::FadeIn,
        seconds: Transition::FadeIn.seconds(),
        because: "the film begins",
    };

    /// Its length in frames in a scene of `scene_frames`: never fewer than
    /// three and never more than [`MOST_OF_A_SCENE`], so a short shot is still
    /// mostly itself.
    #[must_use]
    pub fn frames(&self, fps: u32, scene_frames: u32) -> u32 {
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let wanted = (self.seconds * f64::from(fps)).round().max(3.0) as u32;
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let room = ((f64::from(scene_frames) * MOST_OF_A_SCENE).floor() as u32).max(3);
        wanted.min(room).min(scene_frames.saturating_sub(1)).max(1)
    }

    /// A stable description, for the segment key and the log.
    #[must_use]
    pub fn descriptor(&self) -> String {
        let way = self
            .kind
            .way()
            .map_or_else(String::new, |way| format!("-{}", way.as_str()));
        format!("{}{way}:{:.3}", self.kind.as_str(), self.seconds)
    }
}

/// What is known of a cut before either scene is rendered.
#[derive(Debug, Clone, Copy)]
pub struct Meeting<'a> {
    /// The narration of the scene that begins.
    pub text: &'a str,
    /// The shot that ends.
    pub before: &'a Shot,
    /// The shot that begins.
    pub after: &'a Shot,
    /// The energy of the two scenes.
    pub energies: (SceneEnergy, SceneEnergy),
    /// How strongly the line says that time has passed or the story is
    /// elsewhere ([`crate::accent`]); 0 when it does not.
    pub passage: f64,
    /// Whether the pictures say it is another place
    /// ([`crate::look::somewhere_else`]).
    pub moved: bool,
    /// Whether it is the same picture again. There is then nothing to go from
    /// one to the other, and it cuts.
    pub same: bool,
    /// Whether a blow lands on it.
    pub blow: bool,
    /// Whether the picture that begins is mostly something to read, which
    /// should not arrive in pieces.
    pub to_read: bool,
    /// What somebody is thinking in the picture that ends: its thought bubble.
    pub thought: Option<Area>,
    /// Whether something written can be seen both as the one shot ends and as
    /// the other begins. One over the other, neither could be read and both
    /// would be in the way.
    pub written: bool,
    /// Whether the depth of the picture that ends is known.
    pub lives: bool,
    /// A stable seed for the scene that begins.
    pub seed: u64,
}

/// What a good reason has to be worth, weighed against how many cuts away the
/// nearest transition is: a cut with less is a cut. The first is for the cut
/// next to a drawn one, the last for any that is further away than the list.
const ENOUGH: [f64; 5] = [2.0, 0.92, 0.68, 0.55, 0.45];

/// How many cuts to either side a kind is remembered, and how much of that is
/// left with every one between.
const MEMORY: usize = 24;
const FADES: f64 = 0.88;

/// The fewest scenes from one flash to the next.
const FLASHES_APART: usize = 6;

/// How every scene of a film but the first begins: `None` for a cut.
///
/// `film[k]` is the cut into scene `k + 1`. The cut with the best reason has
/// its transition first and the ones around it make do, so what one scene gets
/// hangs on its neighbours and not on everything before it.
#[must_use]
pub fn plan(film: &[Meeting]) -> Vec<Option<Drawn>> {
    let offers: Vec<Vec<Offer>> = film.iter().map(offered).collect();
    let best = |k: usize| offers[k].iter().map(|o| o.worth).fold(0.0, f64::max);
    let mut order: Vec<usize> = (0..film.len()).collect();
    order.sort_by(|a, b| best(*b).total_cmp(&best(*a)));

    let mut drawn: Vec<Option<Drawn>> = vec![None; film.len()];
    for k in order {
        drawn[k] = choose(k, &offers[k], &drawn);
    }
    drawn
}

/// A transition that a cut could have.
struct Offer {
    kind: Transition,
    /// How good the reason for it is, with a lot of the cut's own.
    worth: f64,
    /// See [`Drawn`].
    seconds: f64,
    because: &'static str,
}

fn offered(cut: &Meeting) -> Vec<Offer> {
    reasons(cut)
        .into_iter()
        .filter(|(kind, ..)| has_room(cut, *kind))
        .map(|(kind, suits, because)| {
            // Time that has passed is given some.
            let slower = cut.passage > 0.0 && kind == Transition::Dissolve;
            Offer {
                kind,
                worth: suits * (0.8 + 0.4 * share(cut.seed, kind.as_str())),
                seconds: kind.seconds() * if slower { 1.7 } else { 1.0 },
                because,
            }
        })
        .collect()
}

fn choose(at: usize, offers: &[Offer], drawn: &[Option<Drawn>]) -> Option<Drawn> {
    let from = at.saturating_sub(MEMORY);
    let around: Vec<(usize, Transition)> = (drawn[from..].iter().take(at - from + MEMORY + 1))
        .zip(from..)
        .filter_map(|(theirs, other)| Some((other.abs_diff(at), theirs.as_ref()?.kind)))
        .collect();
    let nearest = around.iter().map(|(away, _)| *away).min();
    let enough = ENOUGH[nearest.map_or(ENOUGH.len(), |away| away).min(ENOUGH.len()) - 1];
    let flash = |kind: Transition| kind == Transition::Flash;
    let too_soon = |(away, kind): &(usize, Transition)| flash(*kind) && *away < FLASHES_APART;
    let flashed = around.iter().any(too_soon);
    let (worth, best) = offers
        .iter()
        .filter(|offer| !(flash(offer.kind) && flashed))
        .map(|offer| (offer.worth * fresh(offer.kind, &around), offer))
        .max_by(|a, b| a.0.total_cmp(&b.0))?;
    (worth >= enough).then_some(Drawn {
        kind: best.kind,
        seconds: best.seconds,
        because: best.because,
    })
}

/// A number from 0 to 1 of the scene's own for each kind.
fn share(seed: u64, kind: &str) -> f64 {
    lot(&[b"cut-v2", &seed.to_le_bytes(), kind.as_bytes()])
}

/// How little a kind is used around, 0 to 1. Flashes have a rule of their own.
fn fresh(kind: Transition, around: &[(usize, Transition)]) -> f64 {
    if kind == Transition::Flash {
        return 1.0;
    }
    around
        .iter()
        .map(|(away, theirs)| {
            if theirs.as_str() == kind.as_str() {
                #[allow(clippy::cast_possible_truncation, clippy::cast_possible_wrap)]
                let between = *away as i32 - 1;
                1.0 - 0.95 * FADES.powi(between)
            } else if *away < 5 && theirs.is_loud() && kind.is_loud() {
                0.7
            } else {
                1.0
            }
        })
        .product()
}

/// Whether both scenes are long enough for it: the one that begins is mostly
/// itself, and the one that ends has been seen.
fn has_room(cut: &Meeting, kind: Transition) -> bool {
    cut.after.seconds() * MOST_OF_A_SCENE >= 0.8 * kind.seconds() && cut.before.seconds() >= 1.3
}

/// Which way the pictures go when the camera goes on as it was, or `None` when
/// it is not going anywhere.
fn going(travel: Travel) -> Option<Way> {
    let (x, y) = (travel.x, travel.y * 0.5625);
    if x.abs().max(y.abs()) < 0.022 {
        None
    } else if x.abs() >= y.abs() {
        Some(if x > 0.0 { Way::Left } else { Way::Right })
    } else {
        Some(if y > 0.0 { Way::Up } else { Way::Down })
    }
}

/// How a shot begins, as [`Shot::leaves`] is how it ends.
fn begins(shot: &Shot) -> Travel {
    let (a, b) = (shot.at(0.2), shot.at(0.5));
    Travel {
        x: (b.x - a.x) / (0.3 * b.w),
        y: (b.y - a.y) / (0.3 * b.w),
        z: (a.w / b.w).ln() / 0.3,
    }
}

/// Words of a line that is about light, for a cut that blooms.
const LIGHT: &str = "glow glowed glowing glows shone shine shining shines gleam gleamed gleaming \
    blinding radiant radiance lit light sunlight moonlight lightning aura flames";

fn is_about_light(text: &str) -> bool {
    text.split(|c: char| !c.is_alphabetic()).any(|word| {
        LIGHT
            .split_whitespace()
            .any(|own| own.eq_ignore_ascii_case(word))
    })
}

/// Everything there is a reason for on a cut, how good the reason is, and what
/// it is.
fn reasons(cut: &Meeting) -> Vec<(Transition, f64, &'static str)> {
    use Transition as T;
    if cut.same {
        return Vec::new();
    }
    if cut.blow {
        // The camera lands with it, and that is all that happens.
        return vec![(T::Flash, 3.0, "a blow lands")];
    }
    let mut all = Vec::new();
    let mut may = |why: &'static str, much: f64, these: &[(T, f64)]| {
        for (kind, suits) in these {
            // Whoever is in the picture lingers by how near they are.
            if *kind != T::Linger || cut.lives {
                all.push((*kind, suits * much, why));
            }
        }
    };
    let side = if share(cut.seed, "side") < 0.5 {
        Way::Left
    } else {
        Way::Right
    };
    if cut.passage > 0.0 {
        may(
            "time has passed or the story is elsewhere",
            1.0 + 0.5 * cut.passage,
            &[
                (T::Dip, 2.3),
                (T::Dissolve, 2.2),
                (T::Linger, 2.1),
                (T::Focus, 1.8),
                (T::Ink(side), 1.7),
            ],
        );
    }
    if cut.moved {
        may(
            "another place",
            1.0,
            &[
                (T::Ink(side), 2.9),
                (T::Cover(side), 2.6),
                (T::Linger, 2.3),
                (T::Dissolve, 2.0),
                (T::Through, 2.0),
            ],
        );
    }
    let leaves = cut.before.leaves();
    let either = |energy: SceneEnergy| cut.energies.0 == energy || cut.energies.1 == energy;
    let (hard, soft) = (either(SceneEnergy::Impact), either(SceneEnergy::Calm));
    let end = cut.before.at(cut.before.seconds());
    let on_it = |thought: Area| end.zoom() > 1.15 && end.shows(&thought) > 0.9;
    if cut.thought.is_some_and(on_it) {
        may(
            "out of a thought",
            1.0,
            &[(T::Iris, 2.6), (T::Through, 2.3), (T::Focus, 2.2)],
        );
    }
    if let Some(way) = going(leaves) {
        let same = going(begins(cut.after)) == Some(way);
        let much = if same { 1.75 } else { 1.0 };
        let why = "the camera goes on the same way";
        may(why, much, &[(T::Slide(way), 1.35), (T::Cover(way), 1.0)]);
        if hard {
            may(why, much, &[(T::Whip(way), 1.6)]);
        }
    }
    if leaves.z > 0.025 && cut.after.at(0.0).zoom() < 1.25 {
        let much = if hard { 1.9 } else { 1.55 };
        may("the camera goes on closer", much, &[(T::Through, 1.0)]);
    }
    if is_about_light(cut.text) {
        may("the line is about light", 1.0, &[(T::Glow, 1.75)]);
    }
    if soft {
        may(
            "it is quiet",
            1.0,
            &[(T::Dissolve, 1.5), (T::Focus, 1.45), (T::Linger, 1.4)],
        );
    }
    if hard {
        may(
            "it is loud",
            1.0,
            &[(T::Whip(side), 1.15), (T::Slide(side), 1.1)],
        );
    }
    may(
        "there has been none for a while",
        1.0,
        &[
            (T::Dissolve, 0.95),
            (T::Cover(side), 0.95),
            (T::Slide(side), 0.85),
            (T::Focus, 0.80),
        ],
    );
    if cut.written {
        // One line of writing over another is a smudge.
        all.retain(|(kind, ..)| !matches!(kind, T::Dissolve | T::Linger | T::Through));
    }
    if cut.to_read {
        // It is there to be read, whole and at once.
        all.retain(|(kind, ..)| matches!(kind, T::Dissolve | T::Cover(_) | T::Dip | T::Slide(_)));
    }
    all
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shot::{Key, ShotKind};
    use crate::window::Window;

    fn shot(kind: ShotKind, from: (f64, f64), to: (f64, f64), seconds: f64) -> Shot {
        let at = |t, (zoom, x)| Key {
            t,
            at: Window::close(zoom, (x, 0.5)),
        };
        Shot::new(kind, &[at(0.0, from), at(seconds, to)], 0.6)
    }

    fn still(seconds: f64) -> Shot {
        shot(ShotKind::Hold, (1.02, 0.5), (1.02, 0.5), seconds)
    }

    fn cut<'a>(before: &'a Shot, after: &'a Shot, seed: u64) -> Meeting<'a> {
        Meeting {
            text: "He went on down the road.",
            before,
            after,
            energies: (SceneEnergy::Normal, SceneEnergy::Normal),
            passage: 0.0,
            moved: false,
            same: false,
            blow: false,
            to_read: false,
            thought: None,
            written: false,
            lives: true,
            seed,
        }
    }

    fn of(kind: Transition) -> Drawn {
        Drawn {
            kind,
            seconds: kind.seconds(),
            because: "",
        }
    }

    #[test]
    fn a_short_scene_keeps_most_of_itself() {
        assert_eq!(of(Transition::Dissolve).frames(30, 300), 18);
        assert_eq!(of(Transition::Dissolve).frames(60, 300), 36);
        assert_eq!(of(Transition::Linger).frames(30, 90), 27);
        // Never fewer than three, and never the whole of a tiny scene.
        assert_eq!(of(Transition::Dissolve).frames(30, 4), 3);
        assert_eq!(of(Transition::Dissolve).frames(30, 2), 1);
        assert_eq!(Drawn::OPENING.frames(30, 300), 18);
    }

    /// A film in which nothing happens is still mostly cuts, and what is drawn
    /// is never the same twice running, nor two cuts running.
    #[test]
    fn most_quiet_cuts_are_cuts() {
        let (a, b) = (still(5.0), still(5.0));
        let film: Vec<Meeting> = (0..400).map(|seed| cut(&a, &b, seed)).collect();
        let plan = plan(&film);
        let some: Vec<Transition> = plan.iter().flatten().map(|d| d.kind).collect();
        assert!((40..=140).contains(&some.len()), "{}", some.len());
        for two in some.windows(2) {
            assert_ne!(two[0].as_str(), two[1].as_str());
        }
        for two in plan.windows(2) {
            assert!(two[0].is_none() || two[1].is_none(), "{two:?}");
        }
    }

    /// Whatever is a good reason is used, and says what it was.
    #[test]
    fn a_reason_in_the_story_is_drawn() {
        let (a, b) = (still(5.0), still(6.0));
        for seed in 0..40 {
            let one = |cut: Meeting| plan(&[cut])[0];
            let mut later = cut(&a, &b, seed);
            later.passage = 1.6;
            let drawn = one(later).expect("time has passed");
            assert!(
                matches!(
                    drawn.kind,
                    Transition::Dissolve
                        | Transition::Dip
                        | Transition::Linger
                        | Transition::Focus
                        | Transition::Ink(_)
                ),
                "{drawn:?}"
            );
            let mut moved = cut(&a, &b, seed);
            moved.moved = true;
            assert_eq!(one(moved).expect("it moved").because, "another place");
            let mut blow = cut(&a, &b, seed);
            blow.blow = true;
            assert_eq!(one(blow).map(|d| d.kind), Some(Transition::Flash));
            // From a picture to the same one there is no way to go.
            for mut again in [later, moved, blow] {
                again.same = true;
                assert_eq!(one(again), None);
            }
            // Words arrive whole.
            let mut read = later;
            read.to_read = true;
            assert!(matches!(
                one(read).map(|d| d.kind),
                Some(Transition::Dissolve | Transition::Dip)
            ));
        }
    }

    /// The pictures go the way the camera was going, and into the picture when
    /// it was going closer.
    #[test]
    fn a_transition_goes_on_as_the_camera_was_going() {
        let right = shot(ShotKind::Slide, (1.4, 0.38), (1.4, 0.62), 4.0);
        let left = shot(ShotKind::Slide, (1.4, 0.62), (1.4, 0.38), 4.0);
        let mut slid = 0;
        for seed in 0..60 {
            for (one, way) in [(&right, Way::Left), (&left, Way::Right)] {
                let drawn = plan(&[cut(one, one, seed)])[0].expect("both go the same way");
                assert_eq!(drawn.kind.way(), Some(way), "{drawn:?}");
                slid += usize::from(matches!(drawn.kind, Transition::Slide(_)));
            }
        }
        assert!(slid > 60, "{slid}");
        let closer = shot(ShotKind::Push, (1.0, 0.5), (1.4, 0.5), 4.0);
        let wide = still(5.0);
        let through = (0..60)
            .filter(|seed| {
                plan(&[cut(&closer, &wide, *seed)])[0].map(|d| d.kind) == Some(Transition::Through)
            })
            .count();
        assert!(through > 40, "{through} of 60");
    }

    /// The next scene opens out of what somebody was thinking, when the camera
    /// had stopped on it; out of what somebody said it does not, in a comic
    /// where every other shot ends on a balloon.
    #[test]
    fn a_thought_opens_and_a_speech_does_not() {
        let to_it = shot(ShotKind::Bubble, (1.0, 0.5), (1.6, 0.7), 5.0);
        let next = still(5.0);
        let thought = Area {
            left: 0.6,
            top: 0.4,
            right: 0.8,
            bottom: 0.6,
        };
        let film = |thought: Option<Area>| -> Vec<Option<Drawn>> {
            (0..80)
                .map(|seed| {
                    plan(&[Meeting {
                        thought,
                        ..cut(&to_it, &next, seed)
                    }])[0]
                })
                .collect()
        };
        let out = |drawn: &Option<Drawn>| drawn.is_some_and(|d| d.because == "out of a thought");
        assert!(film(Some(thought)).iter().filter(|d| out(d)).count() > 60);
        assert!(!film(None).iter().any(out));
        // Beside the frame when the shot ends, it is not what the shot was on.
        let elsewhere = Area {
            left: 0.0,
            right: 0.2,
            ..thought
        };
        assert!(!film(Some(elsewhere)).iter().any(out));
    }

    /// Two lines of writing are not laid one over the other.
    #[test]
    fn writing_is_not_mixed_with_writing() {
        let (a, b) = (still(6.0), still(6.0));
        let mut kinds = Vec::new();
        for seed in 0..200 {
            let written = Meeting {
                written: true,
                passage: if seed % 3 == 0 { 1.4 } else { 0.0 },
                moved: seed % 5 == 0,
                ..cut(&a, &b, seed)
            };
            let Some(drawn) = plan(&[written])[0] else {
                continue;
            };
            assert!(
                !matches!(
                    drawn.kind,
                    Transition::Dissolve | Transition::Linger | Transition::Through
                ),
                "{drawn:?}"
            );
            kinds.push(drawn.kind.as_str());
        }
        kinds.sort_unstable();
        kinds.dedup();
        assert!(kinds.len() >= 4, "{kinds:?}");
    }

    /// A scene with no time for one has none, and neither has a scene that
    /// follows one hardly seen.
    #[test]
    fn a_scene_too_short_for_one_cuts() {
        let (long, short) = (still(5.0), still(0.9));
        for seed in 0..30 {
            for (a, b) in [(&long, &short), (&short, &long)] {
                let mut moved = cut(a, b, seed);
                moved.moved = true;
                assert_eq!(plan(&[moved])[0], None);
            }
        }
    }

    #[test]
    fn flashes_are_far_apart() {
        let (a, b) = (still(3.0), still(3.0));
        let film: Vec<Meeting> = (0..60)
            .map(|seed| Meeting {
                blow: true,
                ..cut(&a, &b, seed)
            })
            .collect();
        let flashes: Vec<usize> = (plan(&film).iter().enumerate())
            .filter(|(_, d)| d.is_some())
            .map(|(at, _)| at)
            .collect();
        assert!(flashes.len() > 5);
        for two in flashes.windows(2) {
            assert!(two[1] - two[0] >= FLASHES_APART, "{flashes:?}");
        }
    }

    #[test]
    fn a_line_about_light_is_told_by_its_words() {
        assert!(is_about_light("The sword was glowing."));
        assert!(!is_about_light("He slighted the lighthouse keeper."));
    }

    #[test]
    fn its_description_says_all_that_is_drawn() {
        assert_eq!(
            of(Transition::Ink(Way::Right)).descriptor(),
            "ink-right:0.950"
        );
        assert_eq!(Drawn::OPENING.descriptor(), "fade-in:0.600");
    }
}
