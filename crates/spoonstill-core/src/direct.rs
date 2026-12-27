//! Which shot every scene of a Recap film gets (D-254).
//!
//! A picture is a scene to be filmed, not a slide to be zoomed. It holds a wide
//! shot, a face, another face, what one of them is thinking and the way from
//! any of these to the next, and a director picks among them by what the
//! picture has in it and what is being said.
//!
//! So this makes every shot that a scene's picture and line have room for —
//! [`ideas`] — says how well each one suits them, and takes the best. Two
//! things keep a film from looking like one shot made six hundred times:
//!
//! - **an idea wears out.** One used in the scenes around counts for little, and
//!   its relatives for less, so what each scene gets is something else that also
//!   suits its picture; it is never drawn from a hat.
//! - **a shot is timed by its line.** The camera leaves a face for the bubble
//!   where the sentence pauses, waits where the line waits, and cuts closer
//!   where a new sentence begins ([`crate::shot::breaks`]).
//!
//! It goes from one thing to another for a reason — from who talks to what they
//! say, from one person to the other, up a figure to its face — and a scene that
//! has the time for it also shows the whole picture: first, and then what is in
//! it; or last, when it has been to what the line is about. Three scenes in a
//! row that never do are three close pictures of nobody knows where, and two
//! neighbours that do it the same way are one habit.
//!
//! The scene with the most to gain chooses first, wherever it is, and its
//! neighbours find something else. Chosen from the first scene to the last,
//! every choice would hang on the one before it, and one line edited near the
//! start would have half the film filmed, and so rendered, again.
//!
//! It is never hurried. What it may do in a second has a limit (a slide of a
//! quarter of the frame, on the way from one thing to another), and a scene too
//! short for a shot does not get it.
//!
//! Pure, and decided for the whole film before anything is rendered.

use crate::geometry::Panel;
use crate::hash::lot;
use crate::lettering::{Area, SAID, Words};
use crate::look::SceneEnergy;
use crate::shot::{self, Key, Shot, ShotKind, Travel};
use crate::tour::{self, Tour};
use crate::window::Window;

/// What the director knows of a scene before it is rendered. Places are shares
/// of the canvas.
#[derive(Debug, Clone)]
pub struct Scene<'a> {
    /// Its narration.
    pub text: &'a str,
    /// How long it will be, estimated from its narration.
    pub seconds: f64,
    /// Its energy, from the line and the picture.
    pub energy: SceneEnergy,
    /// Every head in the picture, the most prominent first.
    pub heads: Vec<Area>,
    /// Its thought bubble.
    pub bubble: Option<Area>,
    /// What else is written in it, in the order it is read: what somebody says,
    /// and captions.
    pub words: Vec<Words>,
    /// Where to look when there is nobody.
    pub points: [(f64, f64); 2],
    /// Where the picture is on the canvas, when it does not fill it (D-240).
    pub panel: Option<Panel>,
    /// Whether the picture is mostly something to read: a status window, or a
    /// page of talk.
    pub to_read: bool,
    /// Whether the picture is panels one above another ([`crate::gutter`]).
    pub stacked: bool,
    /// Its panels, when it is a page of several, in the order they are read in;
    /// and then the same page in fewer, larger parts (D-255).
    pub page: Vec<Vec<Area>>,
    /// The smaller pictures laid over it ([`crate::inset`]).
    pub insets: Vec<Area>,
    /// The one of them the camera goes into, and the closest that one can be
    /// shown before it goes soft (D-256).
    pub aside: Option<(Area, f64)>,
    /// Whether a blow lands on the cut into it ([`crate::accent`]).
    pub blow: bool,
    /// The closest the picture can be shown before it goes soft, as a zoom.
    pub most: f64,
    /// Whether its near parts can be moved against its far ones (D-225).
    pub lives: bool,
    /// A stable seed for the scene.
    pub seed: u64,
}

/// How much closer the camera gets in a second when it moves for a whole shot,
/// as the logarithm of the zoom: 5% a second, less when it is quiet.
const PACE: f64 = 0.050;
const CALM: f64 = 0.036;
const QUICK: f64 = 0.066;

/// How far it slides in a second when it slides for a whole shot, in frames.
const SLIDE: f64 = 0.055;

/// The furthest it begins from a face it goes up to, in frames: from further
/// away there is nobody to look at for half of the scene.
const TILT: f64 = 0.42;

/// On the way from one thing to another, which is over in a second or two: how
/// far it may go in a second, in frames, and how much closer.
const TRAVEL: (f64, f64) = (0.27, 0.17);

/// And it takes at least this long.
const LEAST_TRAVEL: f64 = 0.95;

/// How close it goes to a place where nobody was seen. Something is there to
/// look at, and how large it is nobody knows.
const NOBODY: f64 = 1.5;

/// What it does when it has arrived: hardly anything, but not nothing. And no
/// more than this however long it stays: a minute of it would be a face that
/// fills the screen, and a speech with its ends cut off.
const CREEP: f64 = 0.012;
const CREPT: f64 = 0.09;

/// How much of the frame's height a head has in a close shot, and in a middle
/// one.
const CLOSE: f64 = 0.43;
const MIDDLE: f64 = 0.29;

/// How close the camera comes when a blow lands, and in how many seconds.
const LANDING: f64 = 1.12;
/// See [`LANDING`].
pub const LANDING_SECONDS: f64 = 0.36;

/// A panel covering this share of the canvas's width or less is tall enough to
/// be read down (D-246): 3:4 and narrower in a 16:9 film, not a square.
pub const TALL_PANEL: f64 = 0.45;

/// The shortest shot a panel is read down in, in estimated seconds; how many of
/// them a scroll takes to pass one whole frame; and the closest it goes, on top
/// of the whole picture (D-246).
const SCROLL_LEAST_SECONDS: f64 = 4.0;
const SCROLL_SECONDS_A_FRAME: f64 = 10.0;
const SCROLL_CLOSEST: f64 = 0.6;

/// How many scenes to either side an idea is remembered.
const MEMORY: usize = 9;

/// How many ways of looking at one scene are thought of: by what is said in it,
/// or by who is in it.
const LOOKS: usize = 3;

/// The closest that still is the whole picture to whoever looks at it, and for
/// how many seconds it has to be there to have been seen.
const ALL_OF_IT: f64 = 1.125;
const SEEN: f64 = 0.5;

/// How long one framing is looked at before it is long, in seconds, and how
/// much of a change of place or size makes it another one.
const LOOK: f64 = 5.5;
const ANOTHER: f64 = 0.30;

/// And how much for a cut from one to the other not to look like a slip: half
/// as close again, or that much further across.
const LEAST_CUT: f64 = 0.4;

/// With less than this between a face and what is written beside it they are
/// one thing to look at.
const BESIDE: f64 = 0.12;

/// How different two framings are: how far apart, in frames, and how much
/// closer the one is.
fn differ(a: &Window, b: &Window) -> f64 {
    a.apart(b) + (a.w / b.w).ln().abs()
}

/// How well a shot suits a scene by how much there is to look at in it: a long
/// line over a picture that hardly moves is a slide, and wants the camera to go
/// somewhere.
fn holds_up(shot: &Shot) -> f64 {
    let mut last = shot.at(0.0);
    let mut framings = 1.0;
    for key in shot.keys() {
        if differ(&key.at, &last) > ANOTHER {
            framings += 1.0;
            last = key.at;
        }
    }
    (LOOK * framings / shot.seconds()).min(1.0).powf(1.6)
}

/// How well a shot that never shows the whole picture suits a scene: as well as
/// any when there is no time for more, and less the longer the scene is.
fn only_close(seconds: f64) -> f64 {
    if seconds < 2.6 {
        1.0
    } else if seconds < 4.6 {
        0.62
    } else {
        0.42
    }
}

/// The shot of every scene of a film, in order.
#[must_use]
pub fn direct(film: &[Scene]) -> Vec<Shot> {
    let loud = |scene: &Scene| scene.blow || scene.energy == SceneEnergy::Impact;
    let offers: Vec<Vec<Idea>> = (film.iter().enumerate())
        .map(|(k, scene)| offered(scene, k > 0 && loud(&film[k - 1])))
        .collect();
    let gain = |k: usize| offers[k].iter().map(|idea| idea.worth).fold(0.0, f64::max);
    let mut order: Vec<usize> = (0..film.len()).collect();
    order.sort_by(|a, b| gain(*b).total_cmp(&gain(*a)));

    let mut taken: Vec<Option<&Idea>> = vec![None; film.len()];
    for k in order {
        let worth = |idea: &Idea| idea.worth * fresh(k, idea, &taken) * beside(k, idea, &taken);
        taken[k] = (offers[k].iter()).max_by(|a, b| worth(a).total_cmp(&worth(b)));
    }
    let still = Shot::new(
        ShotKind::Hold,
        &[key(0.0, Window::WHOLE), key(1.0, Window::WHOLE)],
        0.0,
    );
    (taken.into_iter())
        .map(|idea| idea.map_or(still, |idea| idea.shot))
        .collect()
}

/// A shot that a scene could have.
#[derive(Debug, Clone)]
struct Idea {
    shot: Shot,
    /// Which way of doing it: two pushes that are timed differently are not the
    /// same thing to look at.
    how: u8,
    /// How much the scene would gain by it, on its own: how well it suits the
    /// picture and the line, how cleanly it is framed, and a lot of the
    /// scene's own.
    worth: f64,
    /// How close it is as it begins and as it ends.
    zooms: (f64, f64),
    /// How far across the picture it goes, and on which side of it it ends.
    across: f64,
    side: f64,
    leaves: Travel,
    /// When it shows the whole picture.
    shows: Shows,
}

/// When a shot shows the whole picture, which a viewer has to see once to know
/// where they are.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Shows {
    /// First, and then it goes to something in it.
    First,
    /// Last, when it has been to something in it.
    Last,
    /// All the time.
    Always,
    Never,
}

impl Shows {
    fn of(shot: &Shot) -> Shows {
        const STEPS: u32 = 48;
        let step = shot.seconds() / f64::from(STEPS);
        let all = |k: &u32| shot.at(step * (f64::from(*k) + 0.5)).zoom() <= ALL_OF_IT;
        #[allow(clippy::cast_precision_loss)]
        let seconds = |steps: usize| steps as f64 * step;
        let first = seconds((0..STEPS).take_while(all).count());
        let seen = seconds((0..STEPS).filter(all).count());
        if shot.kind == ShotKind::Scroll {
            // From its top to its bottom: by its end all of it has been seen.
            Shows::Last
        } else if seen > 0.92 * shot.seconds() {
            Shows::Always
        } else if first >= SEEN.min(0.2 * shot.seconds()) {
            Shows::First
        } else if seen >= SEEN {
            Shows::Last
        } else {
            Shows::Never
        }
    }
}

/// Everything a scene could have, each with its worth.
fn offered(scene: &Scene, after_a_blow: bool) -> Vec<Idea> {
    let mut all = Vec::new();
    for look in 0..LOOKS {
        // A page is gone through one way, whoever is in it.
        if look > 0 && !scene.page.is_empty() {
            break;
        }
        let Some(set) = Set::of(scene, look, after_a_blow) else {
            continue;
        };
        for mut idea in ideas(&set) {
            #[allow(clippy::cast_possible_truncation)]
            let lot = drawn(scene.seed, idea.shot.kind, idea.how + 16 * look as u8);
            idea.worth *= set.clean(&idea) * holds_up(&idea.shot) * (0.7 + 0.6 * lot);
            // Read from its first word to its last, it has been seen.
            if idea.shows == Shows::Never && idea.shot.kind != ShotKind::Read {
                idea.worth *= only_close(set.d);
            }
            all.push(idea);
        }
    }
    all
}

/// A number from 0 to 1 of the scene's own for each thing it could do, so what
/// one scene is given does not hang on how many ideas another one had.
fn drawn(seed: u64, kind: ShotKind, how: u8) -> f64 {
    let seed = seed.to_le_bytes();
    lot(&[b"direct-v1", &seed, kind.as_str().as_bytes(), &[how]])
}

/// How little an idea is used in the scenes around, 0 to 1, among those that
/// have chosen.
fn fresh(k: usize, idea: &Idea, taken: &[Option<&Idea>]) -> f64 {
    let kind = idea.shot.kind;
    let around = k.saturating_sub(MEMORY)..(k + MEMORY + 1).min(taken.len());
    around
        .filter_map(|other| taken[other].map(|theirs| (other, theirs)))
        .map(|(other, theirs)| {
            #[allow(clippy::cast_possible_truncation, clippy::cast_possible_wrap)]
            let between = other.abs_diff(k) as i32 - 1;
            if theirs.shot.kind == kind && (theirs.how == idea.how || between == 0) {
                1.0 - 0.97 * 0.84_f64.powi(between)
            } else if theirs.shot.kind == kind {
                1.0 - 0.90 * 0.68_f64.powi(between)
            } else if family(theirs.shot.kind) == family(kind) {
                1.0 - 0.45 * 0.50_f64.powi(between)
            } else {
                1.0
            }
        })
        .product()
}

/// What a move looks like to somebody who does not know why it was made.
const fn family(kind: ShotKind) -> u8 {
    match kind {
        ShotKind::Push | ShotKind::Settle => 0,
        ShotKind::Pull | ShotKind::Reveal | ShotKind::Context => 1,
        ShotKind::Slide | ShotKind::Drift | ShotKind::Between => 2,
        ShotKind::Tilt | ShotKind::Scroll | ShotKind::Read => 3,
        ShotKind::Hold | ShotKind::Steady | ShotKind::Orbit => 4,
        ShotKind::Bubble => 5,
        ShotKind::CutIn | ShotKind::Close => 6,
        ShotKind::Speaker => 7,
        ShotKind::Page => 8,
        ShotKind::Inset => 9,
    }
}

/// How well an idea goes with the shots on either side of it, if they are
/// chosen.
fn beside(k: usize, idea: &Idea, taken: &[Option<&Idea>]) -> f64 {
    let before = k.checked_sub(1).and_then(|k| taken[k]);
    let after = taken.get(k + 1).copied().flatten();
    let mut good = before.map_or(1.0, |before| follows(before, idea))
        * after.map_or(1.0, |after| follows(idea, after));
    // A third in a row that looks at the picture the way the two beside it do.
    let same = |at: Option<usize>| {
        let there = at.and_then(|at| taken.get(at).copied().flatten());
        there.is_some_and(|there| there.shows == idea.shows)
    };
    let (back, on) = (|by| k.checked_sub(by), |by| Some(k + by));
    let third = [(back(1), back(2)), (back(1), on(1)), (on(1), on(2))];
    if third.iter().any(|(a, b)| same(*a) && same(*b)) {
        good *= if idea.shows == Shows::Never {
            0.08
        } else {
            0.4
        };
    }
    good
}

/// How well one shot goes after another.
fn follows(one: &Idea, next: &Idea) -> f64 {
    let mut good = 1.0;
    // Two shots of one size, one after the other, look like a slip.
    let (a, b) = (one.zooms.1 > 1.28, next.zooms.0 > 1.28);
    good *= if a && b {
        0.72
    } else if a != b {
        1.12
    } else {
        1.0
    };
    // It keeps going the way the last one went, or starts from rest.
    if one.leaves.x.abs() > 0.02 && next.across.abs() > 0.05 {
        good *= if one.leaves.x * next.across > 0.0 {
            1.10
        } else {
            0.85
        };
    }
    // And not always to the same side.
    if one.side * next.side > 0.015 {
        good *= 0.80;
    }
    if one.shows == next.shows {
        good *= 0.62;
    }
    good
}

/// What there is to point the camera at in one scene.
struct Set<'a> {
    scene: &'a Scene<'a>,
    /// How long it will be.
    d: f64,
    /// What else no frame should be cut through: whatever is written in it.
    others: Vec<Area>,
    /// Who the shot is about; with nobody there, the place to look at.
    who: Area,
    /// Whether that is somebody.
    face: bool,
    /// Somebody else as large, well apart from them.
    other: Option<Area>,
    /// What they say or think, or what is written there.
    said: Option<Said>,
    /// How fast the camera goes closer.
    pace: f64,
    /// How well the shots of it suit the scene, against the other person's.
    much: f64,
    /// When the line pauses, in seconds, and when it turns.
    pauses: Vec<f64>,
    turn: Option<f64>,
    /// Whether the scene before was a blow, or loud.
    after_a_blow: bool,
}

/// Something said, thought or written that the camera may go to.
#[derive(Debug, Clone, Copy)]
struct Said {
    area: Area,
    /// How long somebody looks at it who has the story told to them: a glance
    /// at a word, a second and a half at a speech.
    glance: f64,
    /// How much it is what the scene is about.
    much: f64,
}

/// What there is to go to in a scene, what it is about first: a thought, and
/// then whatever has the most to say.
fn said(scene: &Scene) -> Vec<Said> {
    let thought = scene.bubble.map(|area| Said {
        area,
        glance: 0.9,
        much: 2.4,
    });
    let mut words = speeches(scene);
    words.sort_by(|a, b| (b.letters.cmp(&a.letters)).then(a.area.top.total_cmp(&b.area.top)));
    let words = words.iter().zip([1.0, 0.86, 0.72]).map(|(words, much)| {
        #[allow(clippy::cast_precision_loss)]
        let glance = (0.45 + words.letters as f64 / 40.0).min(1.5);
        Said {
            area: words.area,
            glance,
            much,
        }
    });
    thought.into_iter().chain(words).collect()
}

/// What is written in a picture, in the order it is read, with balloons that
/// touch as the one speech they are, when they can be shown together nearly as
/// large as one by one.
fn speeches(scene: &Scene) -> Vec<Words> {
    /// The furthest apart two of them touch, in widths of the canvas, and how
    /// much smaller than by itself either may get.
    const TOUCH: f64 = 0.02;
    const SMALLER: f64 = 0.78;
    let mut all: Vec<Words> = Vec::new();
    for words in scene.words.iter().filter(|words| words.letters >= SAID) {
        let joined = all.last().and_then(|last| {
            let (a, b) = (last.area, words.area);
            let (dx, dy) = (
                (a.left - b.right).max(b.left - a.right).max(0.0),
                (a.top - b.bottom).max(b.top - a.bottom).max(0.0),
            );
            let zoom = |area: &Area| Window::holding(&[*area], scene.most).zoom();
            let both = Area::around(&[a, b])?;
            let fits = zoom(&both) >= SMALLER * zoom(&a).min(zoom(&b));
            (f64::hypot(dx, dy * 0.5625) < TOUCH && fits).then_some(Words {
                area: both,
                letters: last.letters + words.letters,
            })
        });
        match (joined, all.last_mut()) {
            (Some(joined), Some(last)) => *last = joined,
            _ => all.push(*words),
        }
    }
    all
}

/// Around a place where there is nobody: what is shown of it when it is looked
/// at as if it were a head.
fn around((x, y): (f64, f64)) -> Area {
    Area {
        left: (x - 0.09).max(0.0),
        top: (y - 0.13).max(0.0),
        right: (x + 0.09).min(1.0),
        bottom: (y + 0.13).min(1.0),
    }
}

/// How far apart two things are across, from middle to middle.
fn across(a: &Area, b: &Area) -> f64 {
    (a.middle().0 - b.middle().0).abs()
}

/// How far apart they are, in widths of the canvas.
fn apart(a: &Area, b: &Area) -> f64 {
    let (from, to) = (a.middle(), b.middle());
    f64::hypot(to.0 - from.0, (to.1 - from.1) * 0.5625)
}

/// How far it is from something written to somebody, from its edge: whoever is
/// beside it says it, however long it is.
fn away(words: &Area, head: &Area) -> f64 {
    let (x, y) = head.middle();
    let (dx, dy) = (
        (words.left - x).max(x - words.right).max(0.0),
        (words.top - y).max(y - words.bottom).max(0.0),
    );
    f64::hypot(dx, dy * 0.5625)
}

/// A window a little closer, as it is after creeping for some seconds.
fn crept(window: Window, seconds: f64) -> Window {
    window.closer((CREEP * seconds).min(CREPT).exp())
}

/// How long the camera takes from one window to another without hurrying.
fn takes(from: &Window, to: &Window) -> f64 {
    let closer = (from.w / to.w).ln().abs();
    (from.apart(to) / TRAVEL.0)
        .max(closer / TRAVEL.1)
        .max(LEAST_TRAVEL)
}

const fn key(t: f64, at: Window) -> Key {
    Key { t, at }
}

impl<'a> Set<'a> {
    /// What there is, looked at in one of [`LOOKS`] ways: with something that is
    /// said in it and whoever says it, or, when nobody says anything, with the
    /// most prominent person in the middle of it or the second one, when there
    /// are two alike and well apart. Which of them it is about goes by which
    /// side the shots around are on.
    fn of(scene: &'a Scene<'a>, look: usize, after_a_blow: bool) -> Option<Set<'a>> {
        let written = scene.words.iter().map(|words| words.area);
        let others: Vec<Area> = (scene.bubble.into_iter().chain(written))
            .chain(scene.insets.iter().copied())
            .collect();
        let heads = &scene.heads;
        let main = heads.first().copied();
        // Not a face on a screen or a card, with somebody else in the room.
        let largest = heads.iter().map(Area::height).fold(0.0, f64::max);
        let here = |head: &Area| head.height() >= 0.5 * largest;
        let beside = |one: &Area| {
            (heads.iter().copied()).find(|h| {
                let alike = 0.55 * one.height()..=one.height() / 0.55;
                alike.contains(&h.height()) && apart(h, one) > 0.2
            })
        };
        let said = said(scene);
        let saying = said.get(look).copied();
        let (who, other) = match (saying, look) {
            (Some(saying), _) => {
                let far = |head: &Area| away(&saying.area, head);
                let nearest =
                    (heads.iter().copied().filter(here)).min_by(|a, b| far(a).total_cmp(&far(b)));
                match nearest {
                    Some(who) => (who, beside(&who)),
                    None => (around(scene.points[0]), None),
                }
            }
            (None, _) if !said.is_empty() || look > 1 => return None,
            (None, 0) => match main {
                Some(who) => (who, beside(&who)),
                None => (around(scene.points[0]), None),
            },
            (None, _) => {
                let other = main.and_then(|main| beside(&main))?;
                // Not when that would leave somebody without a head.
                let near = Window::on(&other, 1.5, 1.5, heads, &others);
                if near.beheads(heads) >= 0.5 {
                    return None;
                }
                (other, main)
            }
        };
        let d = scene.seconds.max(0.5);
        Some(Set {
            scene,
            d,
            others,
            who,
            face: main.is_some(),
            other,
            said: saying,
            pace: match scene.energy {
                SceneEnergy::Impact => QUICK,
                SceneEnergy::Calm | SceneEnergy::System => CALM,
                SceneEnergy::Normal => PACE,
            },
            much: if look > 0 { 0.85 } else { 1.0 },
            pauses: shot::breaks(scene.text).iter().map(|b| b * d).collect(),
            turn: shot::turn(scene.text).map(|t| t * d),
            after_a_blow,
        })
    }

    /// How much of the canvas's height the head it is about has.
    fn size(&self) -> f64 {
        self.who.height()
    }

    /// The closest it goes to whom it is about.
    fn most(&self) -> f64 {
        if self.face {
            self.scene.most
        } else {
            self.scene.most.min(NOBODY)
        }
    }

    /// The zoom that gives a head this share of the frame's height.
    fn filling(&self, share: f64, least: f64) -> f64 {
        (share / self.size().max(0.05)).clamp(least, self.most().max(least))
    }

    fn close(&self) -> f64 {
        self.filling(CLOSE, 1.16)
    }

    fn middle(&self) -> f64 {
        self.filling(MIDDLE, 1.12).min(self.close())
    }

    /// A window on a thing, clear of everybody else, and clear of the blur
    /// beside a panel (D-240) as soon as it is close enough to be.
    fn on(&self, thing: &Area, zoom: f64) -> Window {
        self.within(thing, zoom, self.most())
    }

    /// The same, and no closer than there is time to go.
    fn within(&self, thing: &Area, zoom: f64, limit: f64) -> Window {
        let most = limit.max(1.06).min(self.most().max(1.12));
        let window = Window::on(thing, zoom, most, &self.scene.heads, &self.others);
        self.kept(window)
    }

    /// A window on whoever says something, on the way to it: what they say may
    /// be half in the frame, which is where the camera goes next.
    fn on_the_way(&self, said: &Area, zoom: f64) -> Window {
        let elsewhere = |other: &Area| {
            let (x, y) = other.middle();
            !((said.left..=said.right).contains(&x) && (said.top..=said.bottom).contains(&y))
        };
        let others: Vec<Area> = (self.others.iter().copied()).filter(elsewhere).collect();
        let window = Window::on(&self.who, zoom, zoom, &self.scene.heads, &others);
        self.kept(window)
    }

    fn kept(&self, window: Window) -> Window {
        let kept = self.clear_of_the_blur(window);
        // One tall drawing that nobody was seen in: whoever there is has their
        // head at the top of it, and the camera stays with that (D-249).
        let tall = self.scene.panel.is_some_and(|p| p.width <= TALL_PANEL);
        if tall && !self.face && !self.scene.stacked {
            return Window {
                y: kept.y.min(kept.w / 2.0),
                ..kept
            };
        }
        kept
    }

    /// The same window with as little as can be of the blur beside a panel.
    fn clear_of_the_blur(&self, window: Window) -> Window {
        tour::clear_of_the_blur(window, self.scene.panel)
    }

    /// A window on something written, close enough to read it, with as much of
    /// whoever says it as there is room for.
    fn on_words(&self, words: &Area) -> Window {
        // A tall panel is a third of the frame wide, and its writing as small.
        let narrow = self.scene.panel.is_some_and(|p| p.width <= TALL_PANEL);
        let most = self.scene.most.clamp(1.2, if narrow { 2.4 } else { 1.6 });
        let holding = Window::holding(&[*words], most);
        // A little above the middle, and what is under it is the captions'.
        let w = holding.w.max(words.height() / 0.66).min(1.0);
        let tight = Window {
            w,
            y: holding.y + 0.06 * w,
            ..holding
        };
        if !self.face {
            return self.clear_of_the_blur(tight.inside());
        }
        let toward = |at: f64, to: f64, (least, most): (f64, f64)| {
            if least > most {
                at
            } else {
                to.clamp(least, most)
            }
        };
        let (x, y) = self.who.middle();
        let mut best = (f64::INFINITY, tight);
        // From further back when that is what it takes to keep a face whole.
        for wider in [1.0, 1.12, 1.25, 1.4] {
            let w = tight.w * wider;
            if wider > 1.0 && w > 0.88 {
                break;
            }
            let with_them = (
                toward(tight.x, x, (words.right - 0.44 * w, words.left + 0.44 * w)),
                toward(tight.y, y, (words.bottom - 0.32 * w, words.top + 0.44 * w)),
            );
            for share in [1.0, 0.75, 0.5, 0.25, 0.0] {
                for down in [0.0, -0.05, 0.05, -0.1, 0.1] {
                    let window = Window {
                        x: tight.x + share * (with_them.0 - tight.x),
                        y: tight.y + share * (with_them.1 - tight.y) + down * w,
                        w,
                    };
                    let window = self.clear_of_the_blur(window.inside());
                    let own = window.area();
                    let edge = (words.top - own.top).min(own.bottom - words.bottom) / w;
                    let cost = window.cuts(&self.scene.heads)
                        + 1.3 * window.nearly_cuts(&self.others)
                        + 0.7 * (1.0 - window.shows(&self.who))
                        + 2.0 * f64::abs(down)
                        + 12.0 * (0.03 - edge).max(0.0)
                        + 1.6 * f64::ln(wider);
                    if cost < best.0 - 1e-9 {
                        best = (cost, window);
                    }
                }
            }
        }
        best.1
    }

    /// Whether something is in the picture laid over the drawing.
    fn is_in_the_aside(&self, thing: &Area) -> bool {
        let (x, y) = thing.middle();
        self.scene.aside.is_some_and(|(aside, _)| {
            (aside.left..=aside.right).contains(&x) && (aside.top..=aside.bottom).contains(&y)
        })
    }

    /// A window on a picture laid over the drawing: all of it, as large as it
    /// may be, over where the captions are when there is room for that; and from
    /// a little further back when that is what it takes not to cut through
    /// somebody's face beside it.
    fn into(&self, aside: &Area, most: f64) -> Window {
        const FILLS: (f64, f64) = (0.92, 0.74);
        let (wide, high) = (aside.right - aside.left, aside.height());
        let w = (wide / FILLS.0)
            .max(high / FILLS.1)
            .clamp(1.0 / most.max(1.0), 1.0);
        let (x, y) = aside.middle();
        let mut best = (f64::INFINITY, Window::WHOLE);
        for wider in [1.0, 1.08, 1.16, 1.25] {
            let w = (w * wider).min(1.0);
            for across in [0.0, -0.08, 0.08, -0.16, 0.16, -0.24, 0.24] {
                for down in [0.09, 0.0, 0.18] {
                    let window = Window {
                        w,
                        x: x + across * w,
                        y: y + down * w,
                    };
                    let window = self.clear_of_the_blur(window.inside());
                    let heads = &self.scene.heads;
                    let cost = window.cuts(heads)
                        + window.beheads(heads)
                        + 20.0 * (0.999 - window.shows(aside)).max(0.0)
                        + 0.8 * f64::abs(across)
                        + 1.5 * f64::abs(down - 0.09)
                        + 2.0 * f64::ln(wider);
                    if cost < best.0 - 1e-9 {
                        best = (cost, window);
                    }
                }
            }
        }
        best.1
    }

    /// The same window as it is after some seconds there: closer, and with the
    /// corner of it that the small picture is nearest to where it was, so that
    /// no edge of that goes out of the frame.
    fn crept_into(aside: &Area, window: Window, seconds: f64) -> Window {
        let w = crept(window, seconds).w;
        let (x, y) = aside.middle();
        let hold = |at: f64, of: f64| at + 0.5 * (window.w - w) * (of - at).signum();
        let near = Window {
            w,
            x: hold(window.x, x),
            y: hold(window.y, y),
        };
        if near.shows(aside) > 0.999 {
            near
        } else {
            window
        }
    }

    /// The pause in the line nearest to a share of the scene, or that moment
    /// itself when there is none within reach.
    fn when(&self, share: f64, least: f64, most: f64) -> f64 {
        let aim = share * self.d;
        let within = least * self.d..=most * self.d;
        let near = |t: &f64| (t - aim).abs();
        (self.turn.iter().chain(&self.pauses).copied())
            .filter(|t| within.contains(t))
            .min_by(|a, b| near(a).total_cmp(&near(b)))
            .unwrap_or(aim)
    }

    /// Over how long the camera changes its pace.
    fn soft(&self) -> f64 {
        match self.scene.energy {
            SceneEnergy::Impact => 0.65,
            _ => 0.95,
        }
    }

    fn idea(&self, kind: ShotKind, how: u8, suits: f64, keys: &[Key]) -> Idea {
        self.softly(kind, how, suits, keys, self.soft())
    }

    fn softly(&self, kind: ShotKind, how: u8, suits: f64, keys: &[Key], soft: f64) -> Idea {
        let bubble = self.said.filter(|_| kind == ShotKind::Bubble);
        let about = bubble.map_or(self.who, |said| said.area);
        let shot = Shot::new(kind, keys, soft).of(about.middle());
        self.of_shot(shot, how, suits)
    }

    fn of_shot(&self, shot: Shot, how: u8, suits: f64) -> Idea {
        let (start, end) = (shot.at(0.0), shot.at(shot.seconds()));
        Idea {
            shot,
            how,
            worth: suits * self.much,
            zooms: (start.zoom(), end.zoom()),
            across: end.x - start.x,
            side: end.x - 0.5,
            leaves: shot.leaves(),
            shows: Shows::of(&shot),
        }
    }

    /// One move that lasts the whole shot.
    fn one_way(&self, kind: ShotKind, how: u8, suits: f64, from: Window, to: Window) -> Idea {
        self.idea(kind, how, suits, &[key(0.0, from), key(self.d, to)])
    }

    /// For how little of the time people are cut by its edges or stand in it
    /// without their heads, and half of what is written is shown: 1 for none.
    /// Where it ends counts for more, because that is where it stays.
    fn clean(&self, idea: &Idea) -> f64 {
        const MOMENTS: u32 = 13;
        let heads = &self.scene.heads;
        let along = idea.shot.kind == ShotKind::Read;
        let path: Vec<Window> = (0..MOMENTS)
            .map(|k| idea.shot.at(self.d * f64::from(k) / f64::from(MOMENTS - 1)))
            .collect();
        let end = &path[path.len() - 1];
        let mean =
            |bad: &dyn Fn(&Window) -> f64| path.iter().map(bad).sum::<f64>() / f64::from(MOMENTS);
        let without = |window: &Window| window.cuts(heads) + 2.0 * window.beheads(heads);
        let people = 2.4 * mean(&without) + without(end);
        // It is on its way past them, to what is written there.
        let people = if along { 0.4 * people } else { people };
        if self.others.is_empty() {
            return (-0.7 * people).exp().max(0.12);
        }
        let cut = |window: &Window| window.cuts(&self.others);
        let last = cut(end);
        // What is read along the way comes in and goes out of the frame.
        let halves = if along {
            f64::midpoint(cut(&path[0]), last)
        } else {
            mean(&cut)
        };
        // And whatever there is to read can be read for some of the time, as
        // it is by a camera that goes from one word to the next.
        let read = along
            || self.said.is_none_or(|said| {
                let whole = path.iter().filter(|window| window.shows(&said.area) > 0.97);
                4 * whole.count() >= path.len()
            });
        let bad = 0.7 * people + 1.1 * halves + 0.6 * last;
        (-bad).exp().max(0.12) * if read { 1.0 } else { 0.6 }
    }

    /// How well a move that only goes closer, or only comes back, suits it: it
    /// is all there is to do with one thing in a picture, and with two there is
    /// somewhere to go.
    fn plainly(&self) -> f64 {
        if self.other.is_some() || self.said.is_some() {
            0.72
        } else {
            1.0
        }
    }

    /// How well a move suits it that ends on whom it is about. Where nobody
    /// was seen it ends on a guess; one that comes away from the guess ends on
    /// the whole picture.
    fn surely(&self) -> f64 {
        if self.face { 1.0 } else { 0.6 }
    }

    /// From one stop to the next, for as long at each as the scene has time
    /// for, or `None` when it has not. The camera leaves where the line pauses,
    /// when it does about then.
    fn tour(&self, stops: &[Stop]) -> Option<Vec<Key>> {
        const REACH: f64 = 0.55;
        let ways: Vec<f64> = (stops.windows(2))
            .map(|two| {
                let least = if two[1].at.w > two[0].at.w { 1.5 } else { 0.0 };
                (1.15 * takes(&two[0].at, &two[1].at))
                    .max(least)
                    .max(two[1].way)
            })
            .collect();
        let going: f64 = ways.iter().sum();
        let staying: f64 = stops.iter().map(|stop| stop.least).sum();
        let left = self.d - going - staying;
        if left < 0.0 {
            return None;
        }
        // Half of what is left goes to the ways, up to half as long again.
        let slower = 1.0 + (0.5 * left / going).min(0.5);
        let mut keys = Vec::with_capacity(2 * stops.len());
        let mut now = 0.0;
        for (k, stop) in stops.iter().enumerate() {
            keys.push(key(now, stop.at));
            if k + 1 == stops.len() {
                let end = if stop.at.w > 0.9 {
                    stop.at.toward(&Window::WHOLE, 0.5)
                } else {
                    crept(stop.at, self.d - now)
                };
                keys.push(key(self.d, end));
                break;
            }
            let later = &stops[k..];
            let needs = later.iter().map(|stop| stop.least).sum::<f64>()
                + slower * ways[k..].iter().sum::<f64>();
            let spare = (self.d - now - needs).max(0.0);
            let shares: f64 = later.iter().map(|stop| stop.more).sum();
            let (least, most) = (now + 0.75 * stop.least, now + stop.least + spare);
            let aim = now + stop.least + spare * stop.more / shares.max(1e-6);
            let near = |t: &f64| (t - aim).abs();
            let leave = (self.turn.iter().chain(&self.pauses).copied())
                .filter(|t| near(t) < REACH && (least..=most).contains(t))
                .min_by(|a, b| near(a).total_cmp(&near(b)))
                .unwrap_or(aim);
            keys.push(key(leave, crept(stop.at, leave - now)));
            now = leave + slower * ways[k];
        }
        Some(keys)
    }

    fn still(&self, suits: f64) -> Idea {
        let far = Window::WHOLE.closer((0.007 * self.d).min(CREPT).exp());
        self.one_way(ShotKind::Hold, 0, suits, Window::WHOLE, far)
    }

    /// The window that is nearly all of the picture and still has somewhere to
    /// go: the end of a move outward.
    fn nearly_all(&self, from: &Window) -> Window {
        let share = 1.0 - (0.035 / (1.0 - from.w).max(0.035)).min(0.6);
        self.kept(from.toward(&Window::WHOLE, share))
    }
}

/// A place the camera stops at on its way.
struct Stop {
    at: Window,
    /// How long it stays at the least, and its share of what time is left.
    least: f64,
    more: f64,
    /// How long it takes to get there at the least.
    way: f64,
}

const fn stop(at: Window, least: f64, more: f64) -> Stop {
    Stop {
        at,
        least,
        more,
        way: 0.0,
    }
}

/// Every shot that a scene has room for, and how well each one suits it.
fn ideas(set: &Set) -> Vec<Idea> {
    let scene = set.scene;
    if !scene.page.is_empty() {
        return page(set);
    }
    // The same goes for a picture laid over another: it is this picture's own,
    // so it does not wear out, and there is nothing else to go to first unless
    // somebody in the drawing thinks or says something.
    if !scene.blow && set.said.is_none_or(|said| set.is_in_the_aside(&said.area)) {
        let asides = asides(set);
        if !asides.is_empty() {
            return asides;
        }
    }
    if scene.to_read || scene.energy == SceneEnergy::System {
        let mut ideas = vec![steady(set)];
        bubbles(set, &mut ideas);
        speakers(set, &mut ideas);
        reads(set, &mut ideas);
        return ideas;
    }
    if scene.blow {
        return vec![landing(set)];
    }
    if let Some(strip) = read_down(set) {
        return vec![strip];
    }
    let mut ideas = Vec::new();
    // What somebody is thinking is what the scene is about: nothing else is
    // worth as much, unless there is no time for it.
    bubbles(set, &mut ideas);
    speakers(set, &mut ideas);
    reads(set, &mut ideas);
    pushes(set, &mut ideas);
    pulls(set, &mut ideas);
    slides(set, &mut ideas);
    pairs(set, &mut ideas);
    tilts(set, &mut ideas);
    cuts_inside(set, &mut ideas);
    close_ups(set, &mut ideas);
    quiet_ones(set, &mut ideas);
    // After a blow the camera comes back out, once, to show what it did.
    if set.after_a_blow && scene.energy != SceneEnergy::Impact {
        ideas.extend(what_it_did(set));
    }
    ideas
}

/// A page of several panels, from one to the next; or all of it, when there is
/// no time for that: nothing else that goes closer knows where a panel ends.
fn page(set: &Set) -> Vec<Idea> {
    let scene = set.scene;
    let partings = shot::partings(scene.text);
    let tour = Tour {
        parts: &scene.page,
        heads: &scene.heads,
        others: &set.others,
        words: &scene.words,
        panel: scene.panel,
        most: scene.most,
        seconds: set.d,
        partings: &partings,
    };
    let mut ideas: Vec<Idea> = (tour.ways().into_iter())
        .map(|way| set.of_shot(way.shot, way.how, way.suits))
        .collect();
    if ideas.is_empty() {
        // More panels than there is time for: a long strip is read down, and
        // any other page is shown whole.
        ideas.push(read_down(set).unwrap_or_else(|| set.still(1.0)));
    }
    ideas
}

/// All of the drawing, and then into the smaller picture laid over it, as the
/// line goes on to what is in that; and with the time for it out again (D-256).
///
/// It is where a comic shows a hand, a face or what is being talked about, and
/// it is small: a camera that stays outside tells of what nobody can see.
fn asides(set: &Set) -> Vec<Idea> {
    /// How fast the way in is, as the logarithm of the zoom in a second and in
    /// frames; and the least of it. It is one quick look closer, not a journey.
    const IN: (f64, f64) = (0.95, 0.75);
    const LEAST_IN: f64 = 0.6;
    /// How long the drawing is there first, and the picture in it after.
    const FIRST: f64 = 0.8;
    const THERE: f64 = 1.1;
    /// From how long a line on the camera comes out again, and how much longer
    /// than the way in that takes.
    const OUT: f64 = 7.0;
    const SLOWER: f64 = 1.8;
    let Some((aside, most)) = set.scene.aside else {
        return Vec::new();
    };
    let d = set.d;
    let whole = Window::WHOLE;
    let there = set.into(&aside, most);
    let way = ((whole.w / there.w).ln() / IN.0)
        .max(whole.apart(&there) / IN.1)
        .max(LEAST_IN);
    if d < FIRST + way + THERE {
        return Vec::new();
    }
    // It is there as the next thing is said, like at a panel of a page.
    let arrive = |share: f64| {
        let least = FIRST + way;
        set.when(share, 0.3, 0.68).clamp(least, d - THERE)
    };
    let at = arrive(0.5);
    let keys = [
        key(0.0, whole),
        key(at - way, crept(whole, at - way)),
        key(at, there),
        key(d, Set::crept_into(&aside, there, d - at)),
    ];
    let shot = |keys: &[Key]| Shot::new(ShotKind::Inset, keys, 0.5).of(aside.middle());
    let mut ideas = vec![set.of_shot(shot(&keys), 0, 1.0)];
    if d >= OUT {
        let at = arrive(0.4);
        let out = set.nearly_all(&there);
        let back = SLOWER * way;
        let leave = set.when(0.74, 0.6, 0.85).min(d - back - 0.3);
        if leave - at >= THERE {
            let keys = [
                key(0.0, whole),
                key(at - way, crept(whole, at - way)),
                key(at, there),
                key(leave, Set::crept_into(&aside, there, leave - at)),
                key(leave + back, out),
                key(d, out.toward(&Window::WHOLE, 0.5)),
            ];
            ideas.push(set.of_shot(shot(&keys), 1, 1.3));
        }
    }
    ideas
}

/// To whoever is thinking or talking, and from them to the bubble (D-223).
fn bubbles(set: &Set, ideas: &mut Vec<Idea>) {
    let Some(said) = set.said else {
        return;
    };
    let d = set.d;
    let there = set.on_words(&said.area);
    let whole = Window::WHOLE;
    let kind = ShotKind::Bubble;
    let mut may = |how, suits: f64, keys: &[Key]| {
        ideas.push(set.idea(kind, how, suits * said.much, keys));
    };
    let face = set.on(&set.who, set.filling(0.35, 1.18).min(1.75));
    if set.face && differ(&face, &there) > BESIDE {
        // The thought is there as it is spoken: a little after the pause.
        let spoken = set.when(0.55, 0.40, 0.68);
        let arrive = (spoken + 0.2).min(d - 0.9);
        // Closer to the thinker, a moment with them, and over to the thought.
        // As close as there is time for; and when the pause comes too early to
        // be there by then, it is when the camera leaves them.
        let by_way_of_them = || {
            let zooms = (0..12).map(|step| 0.94_f64.powi(step) / face.w);
            zooms.take_while(|zoom| *zoom >= 1.18).find_map(|zoom| {
                let near = set.on_the_way(&said.area, zoom);
                let come = takes(&whole, &near).max(1.1);
                let go = takes(&near, &there);
                [arrive, spoken + go]
                    .into_iter()
                    .find(|arrive| arrive - go - come >= 0.35 && *arrive <= d - 0.9)
                    .map(|arrive| (near, come, arrive - go, arrive))
            })
        };
        if let Some((near, come, leave, arrive)) = by_way_of_them() {
            let stay = (leave - come).min(0.8);
            let keys = [
                key(0.0, whole),
                key(leave - stay, near),
                key(leave, crept(near, stay)),
                key(arrive, there),
                key(d, crept(there, d - arrive)),
            ];
            may(0, 5.8, &keys);
        }
        let leave = arrive - takes(&face, &there);
        if leave >= 0.6 {
            let keys = [
                key(0.0, face),
                key(leave, crept(face, leave)),
                key(arrive, there),
                key(d, crept(there, d - arrive)),
            ];
            may(1, 5.0, &keys);
        }
        if d >= 3.2 && differ(&face, &there) >= LEAST_CUT {
            let at = set.when(0.48, 0.34, 0.62);
            let keys = [
                key(0.0, face),
                key(at, crept(face, at)),
                key(at, there),
                key(d, crept(there, d - at)),
            ];
            may(3, 3.0, &keys);
        }
        // And from the bubble out, to see where that was.
        let stops = [
            stop(face, 0.6, 0.8),
            stop(there, said.glance, 1.2),
            stop(set.nearly_all(&there), 0.8, 0.5),
        ];
        if let Some(keys) = set.tour(&stops) {
            may(4, 5.6, &keys);
        }
    }
    if d >= 2.0 {
        // No closer than there is time for.
        let least = (-TRAVEL.1 * (d - 0.5)).exp();
        let near = if there.w < least {
            set.clear_of_the_blur(Window { w: least, ..there }.inside())
        } else {
            there
        };
        let go = takes(&whole, &near).max(1.3);
        let arrive = set.when(0.6, 0.45, 0.75).max(go).min(d - 0.5);
        let keys = [
            key(0.0, whole),
            key(arrive, near),
            key(d, crept(near, d - arrive)),
        ];
        may(2, 4.6, &keys);
    }
}

/// Out of a bubble: to whoever says it, or to the whole picture, or both.
fn speakers(set: &Set, ideas: &mut Vec<Idea>) {
    let Some(said) = set.said else {
        return;
    };
    let d = set.d;
    let kind = ShotKind::Speaker;
    let there = set.on_words(&said.area);
    let out = set.nearly_all(&there);
    let mut may = |how, suits: f64, keys: &[Key]| {
        ideas.push(set.idea(kind, how, suits * said.much, keys));
    };
    let go = takes(&there, &out).max(1.6);
    if d >= go + 0.9 {
        let leave = set.when(0.36, 0.25, 0.5).min(d - go);
        let keys = [
            key(0.0, there),
            key(leave, crept(there, leave)),
            key(d, out),
        ];
        may(0, 4.2, &keys);
    }
    let face = set.on(&set.who, set.filling(0.38, 1.25).min(1.8));
    if !set.face || differ(&face, &there) < BESIDE {
        return;
    }
    let words = |more| stop(there, said.glance, more);
    let tours = [
        // Read, and then who says it, and then where they are.
        (
            1,
            5.4,
            vec![
                words(1.0),
                stop(face, 0.7, 0.8),
                stop(set.nearly_all(&face), 0.8, 0.5),
            ],
        ),
        (2, 4.4, vec![words(1.0), stop(face, 0.8, 1.1)]),
        (
            3,
            5.2,
            vec![
                stop(Window::WHOLE, 0.5, 0.5),
                words(1.0),
                stop(face, 0.8, 1.0),
            ],
        ),
    ];
    for (how, suits, stops) in tours {
        if let Some(keys) = set.tour(&stops) {
            may(how, suits, &keys);
        }
    }
}

/// From the first thing that is said to the last, past whoever is between.
fn reads(set: &Set, ideas: &mut Vec<Idea>) {
    /// How far it goes in a second, in frames: slowly enough to read along.
    const ALONG: f64 = 0.15;
    let words = speeches(set.scene);
    let (Some(first), Some(last)) = (words.first(), words.last()) else {
        return;
    };
    // One look at the scene is enough for this: it is about no one of them.
    if set.said.is_none_or(|said| said.much < 1.0) {
        return;
    }
    let glance = |letters: usize| {
        #[allow(clippy::cast_precision_loss)]
        let letters = letters as f64;
        (0.4 + letters / 45.0).min(1.3)
    };
    let (near_one, near_other) = (set.on_words(&first.area), set.on_words(&last.area));
    // Reading is what a page of talk is for.
    let much = if set.scene.to_read { 1.3 } else { 1.0 };
    // As close as there is time for: from further back it is not as far.
    let mut left: Vec<(u8, f64)> = vec![(0, 5.0), (1, 6.0), (2, 5.4)];
    for wider in [1.0, 1.15, 1.32, 1.52] {
        let back = |window: Window| {
            let w = (window.w * wider).min(1.0);
            set.clear_of_the_blur(Window { w, ..window }.inside())
        };
        let (from, to) = (back(near_one), back(near_other));
        let far = from.apart(&to);
        if far < 0.15 || from.zoom().min(to.zoom()) < 1.2 {
            return;
        }
        left.retain(|(how, suits)| {
            let one = stop(from, glance(first.letters), 0.8);
            let other = Stop {
                way: far / ALONG,
                ..stop(to, glance(last.letters), 1.0)
            };
            let stops = match how {
                0 => vec![one, other],
                1 => vec![one, other, stop(set.nearly_all(&to), 0.8, 0.5)],
                _ => vec![stop(Window::WHOLE, 0.5, 0.4), one, other],
            };
            let Some(keys) = set.tour(&stops) else {
                return true;
            };
            ideas.push(set.idea(ShotKind::Read, *how, much * suits / wider, &keys));
            false
        });
    }
}

/// Closer to somebody, in five ways.
fn pushes(set: &Set, ideas: &mut Vec<Idea>) {
    let (d, pace) = (set.d, set.pace);
    let whole = Window::WHOLE;
    let kind = ShotKind::Push;
    let suits = match (set.scene.energy, set.size() > 0.38) {
        (_, true) => 1.7,
        (SceneEnergy::Impact, _) => 3.4,
        (SceneEnergy::Calm, _) => 2.0,
        _ => 2.6,
    } * set.plainly()
        * set.surely();
    let by = |seconds: f64, times: f64| (pace * times * seconds).exp();
    let near = set.within(&set.who, set.close(), by(d, 1.0));
    ideas.push(set.one_way(kind, 0, suits, whole, near));
    // Already with them, and closer still.
    let (from, to) = (set.middle(), set.close());
    if to / from > 1.12 && from > 1.2 {
        let (from, to) = (from.max(to / by(d, 1.0)), to.min(from * by(d, 1.0)));
        let (from, to) = (set.on(&set.who, from), set.on(&set.who, to));
        if from.w / to.w > 1.09 {
            ideas.push(set.one_way(kind, 1, suits * 1.05, from, to));
        }
    }
    // Waiting for the line to turn, and then closer.
    if d >= 3.4 {
        let at = set.when(0.38, 0.2, 0.55);
        let to = set.within(&set.who, set.close(), by(d - at, 1.9));
        let heard = set.turn.is_some_and(|t| (t - at).abs() < 1e-6);
        let suits = suits * if heard { 1.7 } else { 0.9 };
        let keys = [key(0.0, whole), key(at, crept(whole, at)), key(d, to)];
        ideas.push(set.idea(kind, 2, suits, &keys));
    }
    // There by the middle, and staying.
    if d >= 3.0 {
        let at = set.when(0.52, 0.42, 0.66);
        let to = set.within(&set.who, set.close(), by(at, 1.9));
        let keys = [key(0.0, whole), key(at, to), key(d, crept(to, d - at))];
        ideas.push(set.idea(kind, 3, suits * 0.95, &keys));
    }
    // In two steps, for a line with the time for it.
    let (a, b) = (
        set.on(&set.who, set.middle().min(1.45)),
        set.on(&set.who, set.close()),
    );
    // Each step takes its time: there are two of them.
    let (one, two) = (
        1.2 * takes(&whole, &a).max(1.5),
        1.2 * takes(&a, &b).max(1.2),
    );
    if a.w / b.w > 1.22 && d >= one + two + 1.8 {
        let at = set.when(0.5, 0.35, 0.66).max(one + 0.5).min(d - two - 0.6);
        let keys = [
            key(0.0, whole),
            key(one, a),
            key(at, crept(a, at - one)),
            key(at + two, b),
            key(d, crept(b, d - at - two)),
        ];
        ideas.push(set.idea(kind, 4, suits * 1.2, &keys));
    }
}

/// From somebody, or from a detail, out to the whole picture.
fn pulls(set: &Set, ideas: &mut Vec<Idea>) {
    let (d, pace) = (set.d, set.pace);
    if d < 1.8 {
        return;
    }
    let suits = match (set.scene.energy, set.size() > 0.38) {
        (SceneEnergy::Impact, _) => 1.2,
        (_, true) => 2.4,
        (SceneEnergy::Calm, _) => 2.5,
        _ => 2.1,
    } * set.plainly();
    let by = |seconds: f64, times: f64| (pace * times * seconds).exp();
    let near = set.within(&set.who, set.close(), 1.04 * by(d, 1.05));
    ideas.push(set.one_way(ShotKind::Pull, 0, suits, near, set.nearly_all(&near)));
    if d >= 3.2 {
        let at = set.when(0.34, 0.2, 0.5);
        let near = set.within(&set.who, set.close(), 1.04 * by(d - at, 2.0));
        let keys = [
            key(0.0, near),
            key(at, crept(near, at)),
            key(d, set.nearly_all(&near)),
        ];
        ideas.push(set.idea(ShotKind::Pull, 1, suits * 1.05, &keys));
    }
    // What is seen first is not what the picture turns out to be.
    let detail = if set.face {
        set.other
    } else {
        Some(around(set.scene.points[1])).filter(|p| across(p, &set.who) > 0.2)
    };
    if let Some(detail) = detail
        && d >= 3.0
    {
        let at = set.when(0.32, 0.2, 0.48);
        let zoom = 1.9_f64.min(set.most());
        let near = set.within(&detail, zoom, (1.04 * by(d - at, 2.3)).max(1.25));
        let keys = [
            key(0.0, near),
            key(at, crept(near, at)),
            key(d, set.nearly_all(&near)),
        ];
        let suits = if set.face { 1.7 } else { 2.4 };
        ideas.push(set.idea(ShotKind::Reveal, 0, suits, &keys));
    }
}

/// Across the picture, to whom it is about.
fn slides(set: &Set, ideas: &mut Vec<Idea>) {
    let (d, scene) = (set.d, set.scene);
    if scene.panel.is_some_and(|p| p.width < 0.75) || d < 2.0 {
        return;
    }
    let much = match scene.energy {
        SceneEnergy::Impact => 1.35,
        SceneEnergy::Calm => 0.75,
        _ => 1.0,
    };
    let kind = ShotKind::Slide;
    let suits = if set.size() > 0.38 { 1.0 } else { 2.1 };
    let zoom = 1.26 + 0.16 * drawn(scene.seed, kind, 9);
    let to = set.on(&set.who, zoom);
    // From the side with the most to see on the way.
    let edge = scene.panel.map_or(1.0, |p| p.width) / 2.0;
    let left = to.x - to.w / 2.0 - (0.5 - edge);
    let right = (0.5 + edge) - to.x - to.w / 2.0;
    let from_left = match set.other {
        Some(other) => other.middle().0 < set.who.middle().0,
        None => left > right,
    };
    let room = if from_left { left } else { right }.max(0.0) / to.w;
    let far = |seconds: f64, times: f64| (SLIDE * much * times * seconds).min(room);
    let back = |to: &Window, far: f64| Window {
        x: to.x + if from_left { -far } else { far } * to.w,
        ..*to
    };
    let whole_shot = far(d, 1.0);
    if whole_shot >= 0.12 {
        ideas.push(set.one_way(kind, 0, suits, back(&to, whole_shot), to));
        // The same, and closer on the way.
        let near = set.on(&set.who, zoom * (0.6 * set.pace * d).exp().min(1.3));
        let from = back(&to, whole_shot);
        ideas.push(set.one_way(kind, 1, suits * 1.1, from, near));
    }
    // A look at the one side first, which is not half of whoever it goes to.
    let at = set.when(0.38, 0.25, 0.52);
    let later = far(d - at, 2.0);
    let from = back(&to, later);
    let halved = (0.12..0.95).contains(&from.shows(&set.who));
    if d >= 3.6 && later >= 0.16 && !halved {
        let keys = [key(0.0, from), key(at, crept(from, at)), key(d, to)];
        ideas.push(set.idea(kind, 2, suits, &keys));
    }
    // To them, a moment there, and then all of it.
    let out = set.nearly_all(&to);
    let rest = 0.35 + 0.7 + 1.15 * takes(&to, &out).max(1.6) + 0.8;
    let first = far(d - rest, 1.9);
    let from = back(&to, first);
    let halved = (0.12..0.95).contains(&from.shows(&set.who));
    if first >= 0.15 && !halved {
        let stops = [
            stop(from, 0.35, 0.4),
            Stop {
                way: first / (1.9 * SLIDE * much),
                ..stop(to, 0.7, 1.0)
            },
            stop(out, 0.8, 0.5),
        ];
        if let Some(keys) = set.tour(&stops) {
            ideas.push(set.idea(kind, 3, suits * 1.5, &keys));
        }
    }
}

/// From one of two people to the other.
fn pairs(set: &Set, ideas: &mut Vec<Idea>) {
    let (Some(other), d) = (set.other, set.d) else {
        return;
    };
    let smaller = other.height().min(set.size());
    let zoom = (0.33 / smaller).clamp(1.3, set.scene.most.max(1.3));
    let (a, b) = (set.on(&other, zoom), set.on(&set.who, zoom));
    // Each of them by themselves, or it is one shot of both.
    if a.shows(&set.who) > 0.45 || b.shows(&other) > 0.45 {
        return;
    }
    let kind = ShotKind::Between;
    let go = takes(&a, &b);
    if d >= go + 1.7 {
        let arrive = (set.when(0.55, 0.4, 0.7) + 0.3 * go)
            .min(d - 0.8)
            .max(go + 0.7);
        let leave = arrive - go;
        let keys = [
            key(0.0, a),
            key(leave, crept(a, leave)),
            key(arrive, b),
            key(d, crept(b, d - arrive)),
        ];
        ideas.push(set.idea(kind, 0, 2.8, &keys));
    }
    if d >= 3.0 && differ(&a, &b) >= LEAST_CUT {
        let at = set.when(0.48, 0.32, 0.64);
        let keys = [
            key(0.0, a),
            key(at, crept(a, at)),
            key(at, b),
            key(d, crept(b, d - at)),
        ];
        ideas.push(set.idea(kind, 1, 2.2, &keys));
    }
    let tours = [
        (
            2,
            vec![
                stop(a, 0.6, 0.8),
                stop(b, 0.7, 1.0),
                stop(set.nearly_all(&b), 0.8, 0.5),
            ],
        ),
        (
            3,
            vec![
                stop(Window::WHOLE, 0.6, 0.5),
                stop(a, 0.6, 0.8),
                stop(b, 0.8, 1.0),
            ],
        ),
    ];
    for (how, stops) in tours {
        if let Some(keys) = set.tour(&stops) {
            ideas.push(set.idea(kind, how, 3.4, &keys));
        }
    }
}

/// Up a figure to its face, or down to it out of the sky.
fn tilts(set: &Set, ideas: &mut Vec<Idea>) {
    let (d, scene) = (set.d, set.scene);
    if d < 2.4 || scene.panel.is_some_and(|p| p.height < 0.75) {
        return;
    }
    let zoom = set
        .filling(0.34, 1.32)
        .min(1.7)
        .max(1.32 + 0.12 * drawn(scene.seed, ShotKind::Tilt, 9))
        .min(scene.most.max(1.32));
    let to = set.on(&set.who, zoom);
    // The picture ends before the frame does when it is wider than that.
    let edge = scene.panel.map_or(1.0, |p| p.height) / 2.0;
    let above = to.y - to.w / 2.0 - (0.5 - edge);
    let below = (0.5 + edge) - to.y - to.w / 2.0;
    let speed = 0.095 * set.pace / PACE;
    let far = |room: f64, seconds: f64| (speed * seconds).min(room / to.w).min(TILT);
    let suits = if set.size() > 0.38 { 0.9 } else { 2.0 };
    for (how, room, way) in [(0, below, 1.0), (1, above, -1.0)] {
        let far = far(room.max(0.0), d * 0.8);
        let from = Window {
            y: to.y + way * far * to.w,
            ..to
        };
        // It starts below their face or with all of it, not on half of it.
        let halved = (0.25..0.9).contains(&from.shows(&set.who));
        if far >= 0.16 && !halved {
            // It is there a little before the end, to look; and earlier when
            // there is not that far to go, so that a long line is spent with
            // the face and not on the way to it.
            let arrive = (far / speed).clamp(d * 0.5, d * 0.8);
            let keys = [
                key(0.0, from),
                key(arrive, to),
                key(d, crept(to, d - arrive)),
            ];
            ideas.push(set.idea(ShotKind::Tilt, how, suits, &keys));
            // A moment with them, and then all of it.
            let stops = [
                stop(from, 0.3, 0.3),
                Stop {
                    way: 0.85 * far / speed,
                    ..stop(to, 0.7, 1.0)
                },
                stop(set.nearly_all(&to), 0.8, 0.5),
            ];
            if let Some(keys) = set.tour(&stops) {
                ideas.push(set.idea(ShotKind::Tilt, how + 2, suits * 1.4, &keys));
            }
        }
    }
}

/// Two or three shots of one picture, cut where the line pauses.
fn cuts_inside(set: &Set, ideas: &mut Vec<Idea>) {
    let d = set.d;
    let whole = Window::WHOLE;
    let zoom = set.close().min(1.9);
    let close = set.on(&set.who, zoom);
    if differ(&whole, &close) < LEAST_CUT || d < 2.8 {
        return;
    }
    let kind = ShotKind::CutIn;
    let heard = |at: f64| set.pauses.iter().any(|t| (t - at).abs() < 1e-6);
    let suits = |at: f64| {
        let line = if heard(at) { 2.0 } else { 0.8 };
        match set.scene.energy {
            SceneEnergy::Impact => line * 1.4,
            SceneEnergy::Calm => line * 0.6,
            _ => line,
        }
    };
    let at = set.when(0.45, 0.3, 0.62);
    let keys = [
        key(0.0, whole),
        key(at, crept(whole, at)),
        key(at, close),
        key(d, crept(close, 1.5 * (d - at))),
    ];
    ideas.push(set.idea(kind, 0, suits(at) * set.surely(), &keys));
    let at = set.when(0.42, 0.28, 0.58);
    let keys = [
        key(0.0, close),
        key(at, crept(close, at)),
        key(at, whole),
        key(d, set.kept(crept(whole, 1.5 * (d - at)))),
    ];
    ideas.push(set.idea(kind, 1, suits(at) * 0.85, &keys));
    if let Some(other) = set.other
        && d >= 6.0
    {
        let first = set.on(&other, zoom);
        if first.shows(&set.who) < 0.45 && close.shows(&other) < 0.45 {
            let one = set.when(0.33, 0.22, 0.44);
            let two = set.when(0.67, 0.56, 0.78);
            let keys = [
                key(0.0, whole),
                key(one, crept(whole, one)),
                key(one, first),
                key(two, crept(first, two - one)),
                key(two, close),
                key(d, crept(close, d - two)),
            ];
            ideas.push(set.idea(kind, 2, suits(one) * 1.3, &keys));
        }
    }
}

/// A face, for a line of a word or two: there is no time to go anywhere.
fn close_ups(set: &Set, ideas: &mut Vec<Idea>) {
    /// The longest one, in seconds.
    const OVER: f64 = 4.0;
    let (d, close, middle) = (set.d, set.close(), set.middle());
    // With nobody there, closer is a wall, or half of a face too large to have
    // been found.
    if !set.face || d > OVER || close < 1.35 {
        return;
    }
    let suits = match set.scene.energy {
        SceneEnergy::Impact => 3.0,
        SceneEnergy::Calm => 1.7,
        _ => 2.3,
    };
    let creep = (0.02 * d).exp();
    for (how, zoom) in [(0, close), (1, middle)] {
        // The second is one of the first when there is little between them.
        if how == 0 || (middle >= 1.25 && close / middle > 1.15) {
            let near = set.on(&set.who, zoom);
            ideas.push(set.one_way(ShotKind::Close, how, suits, near, near.closer(creep)));
        }
    }
}

/// The ones that hardly move, for a picture or a line that is quiet.
fn quiet_ones(set: &Set, ideas: &mut Vec<Idea>) {
    let (d, scene) = (set.d, set.scene);
    let quiet = match scene.energy {
        SceneEnergy::Calm => 1.6,
        SceneEnergy::Impact => 0.45,
        _ => 1.0,
    };
    let large = if set.size() > 0.38 { 1.5 } else { 1.0 };
    if scene.lives && scene.panel.is_none() {
        // The camera goes round them: they stay, and the room behind them
        // slides past.
        let near = set.within(&set.who, 1.06, 1.08);
        let to = near.closer((0.006 * d).min(0.035).exp());
        ideas.push(set.one_way(ShotKind::Orbit, 0, 1.5 * quiet * large, near, to));
    }
    // Along the way the picture fills the frame, and a little off it.
    let lot = drawn(scene.seed, ShotKind::Drift, 9);
    let along = scene.panel.is_none_or(|p| p.width > 0.99);
    let near = set.within(&set.who, 1.10 + 0.02 * lot, 1.12);
    let far = (0.024 * d).clamp(0.03, 0.13) * near.w;
    let (dx, dy) = if along { (far, 0.28 * far) } else { (0.0, far) };
    let way = |lot: f64| if lot < 0.5 { -1.0 } else { 1.0 };
    let (dx, dy) = (dx * way(lot), dy * way((lot * 7.0).fract()));
    // Placed so that whoever it is about is whole from its one end to the other.
    let clear = |at: f64, by: f64, from: f64, to: f64| {
        let room = near.w / 2.0 - by.abs() / 2.0 - 0.01;
        let (least, most) = (to - room, from + room);
        if least > most {
            at
        } else {
            at.clamp(least, most)
        }
    };
    let (x, y) = (
        clear(near.x, dx, set.who.left, set.who.right),
        clear(near.y, dy, set.who.top, set.who.bottom),
    );
    let part = |k: f64| {
        let moved = Window {
            x: x + k * dx,
            y: y + k * dy,
            ..near
        };
        set.kept(moved.inside())
    };
    let (from, to) = (part(-0.5), part(0.5));
    // At the edge of the picture there may be nowhere to drift to.
    if from.apart(&to) > 0.02 {
        ideas.push(set.one_way(ShotKind::Drift, 0, 1.25 * quiet * large, from, to));
    }
    ideas.push(set.still(0.8 * quiet * large));
}

/// A blow lands: closer at once, and then barely.
fn landing(set: &Set) -> Idea {
    let near = set.within(&set.who, LANDING, LANDING);
    let at = LANDING_SECONDS.min(set.d / 2.0);
    let rest = near.closer((0.016 * (set.d - at)).min(CREPT).exp());
    let keys = [key(0.0, Window::WHOLE), key(at, near), key(set.d, rest)];
    set.softly(ShotKind::Settle, 0, 1.0, &keys, 0.16)
}

/// Close for a moment, and out to all of it; and when there is time after that,
/// slowly back to them. `None` when there is not the time to come out.
fn what_it_did(set: &Set) -> Option<Idea> {
    let near = set.on(&set.who, set.close().clamp(1.3, 1.5));
    let out = set.nearly_all(&near);
    let leave = 0.45;
    let arrive = leave + takes(&near, &out).max(1.4);
    if arrive + 0.3 > set.d {
        return None;
    }
    let mut keys = vec![
        key(0.0, near),
        key(leave, crept(near, leave)),
        key(arrive, out),
    ];
    let left = set.d - arrive;
    if left > 2.6 {
        let looked = arrive + (0.25 * left).min(1.0);
        let to = set.other.unwrap_or(set.who);
        let zoom = (1.1 * set.pace * (set.d - looked)).exp();
        let back = set.on(&to, zoom.clamp(1.1, 1.4));
        keys.extend([
            key(looked, out.toward(&Window::WHOLE, 0.3)),
            key(set.d, back),
        ]);
    } else {
        keys.push(key(set.d, out.toward(&Window::WHOLE, 0.5)));
    }
    Some(set.idea(ShotKind::Context, 0, 5.0, &keys))
}

/// As good as still, so that what is written in the picture can be read.
fn steady(set: &Set) -> Idea {
    let near = Window::WHOLE.closer(1.016);
    let inward = drawn(set.scene.seed, ShotKind::Steady, 0) < 0.6;
    let (from, to) = if inward {
        (Window::WHOLE, near)
    } else {
        (near, Window::WHOLE)
    };
    set.one_way(ShotKind::Steady, u8::from(inward), 1.0, from, to)
}

/// Down a tall strip of panels, close enough to read it (D-246). Not one
/// drawing: its head is at the top, and this ends at the bottom.
fn read_down(set: &Set) -> Option<Idea> {
    let scene = set.scene;
    let tall = scene.panel.is_some_and(|p| p.width <= TALL_PANEL);
    if !(tall && scene.stacked && set.d >= SCROLL_LEAST_SECONDS && scene.bubble.is_none()) {
        return None;
    }
    // As close as the time allows at a speed the eye can follow: the window is
    // 1/z of the canvas high, so there are z - 1 frames of picture to pass.
    let zoom = 1.0 + (set.d / SCROLL_SECONDS_A_FRAME).min(SCROLL_CLOSEST);
    let (from, to) = (
        Window::close(zoom, (0.5, 0.0)),
        Window::close(zoom, (0.5, 1.0)),
    );
    Some(set.one_way(ShotKind::Scroll, 0, 1.0, from, to))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    const QUIET: &str = "The old man looked at the river, and then he picked up his hat.";

    fn head(x: f64, y: f64, height: f64) -> Area {
        let half = height * 0.28;
        Area {
            left: x - half,
            top: y - height / 2.0,
            right: x + half,
            bottom: y + height / 2.0,
        }
    }

    fn scene<'a>(seed: u64) -> Scene<'a> {
        Scene {
            text: QUIET,
            seconds: shot::estimated_seconds(Some(QUIET)),
            energy: SceneEnergy::Normal,
            heads: vec![head(0.35, 0.35, 0.2)],
            bubble: None,
            words: Vec::new(),
            points: [(0.4, 0.4), (0.7, 0.5)],
            panel: None,
            to_read: false,
            stacked: false,
            page: Vec::new(),
            insets: Vec::new(),
            aside: None,
            blow: false,
            most: 2.0,
            lives: true,
            seed,
        }
    }

    /// Numbers from 0 to 1 that are always the same.
    struct Lots(u64);

    impl Lots {
        fn next(&mut self) -> f64 {
            self.0 += 1;
            lot(&[&self.0.to_le_bytes()])
        }
    }

    /// A film like the ones people make: mostly one or two people, a thought
    /// now and then, lines of every length.
    fn film<'a>(scenes: u64, salt: u64) -> Vec<Scene<'a>> {
        const LINES: [&str; 6] = [
            QUIET,
            "\"You came back.\" She put the lamp down. \"I had stopped counting the days.\"",
            "No.",
            "He opened the box, and it was empty.",
            "He thought about the harbour, the long road down to it and the boat that was not his.",
            "The gate gave way. They ran.",
        ];
        let mut lots = Lots(salt * 100_000);
        (0..scenes)
            .map(|k| {
                let line = LINES[(lots.next() * 6.0) as usize];
                let many = (lots.next() * 3.3) as usize;
                let heads: Vec<Area> = (0..many)
                    .map(|n| {
                        let x = 0.12 + 0.76 * lots.next();
                        head(
                            x,
                            0.2 + 0.3 * lots.next(),
                            (0.13 + 0.2 * lots.next()) * 0.9_f64.powi(n as i32),
                        )
                    })
                    .collect();
                let thinks = many > 0 && lots.next() < 0.15;
                let left = if lots.next() < 0.5 { 0.04 } else { 0.66 };
                Scene {
                    text: line,
                    seconds: shot::estimated_seconds(Some(line)),
                    energy: match (lots.next() * 10.0) as usize {
                        0 => SceneEnergy::Impact,
                        1 => SceneEnergy::Calm,
                        _ => SceneEnergy::Normal,
                    },
                    heads,
                    bubble: thinks.then_some(Area {
                        left,
                        top: 0.05,
                        right: left + 0.29,
                        bottom: 0.42,
                    }),
                    points: [
                        (0.2 + 0.6 * lots.next(), 0.3 + 0.4 * lots.next()),
                        (0.2 + 0.6 * lots.next(), 0.3 + 0.4 * lots.next()),
                    ],
                    blow: lots.next() < 0.03,
                    ..scene(salt * 1009 + k)
                }
            })
            .collect()
    }

    /// The other kind: pages of a comic, cut into panels of every shape, each
    /// shown whole on a blurred copy of itself, most of them with somebody
    /// talking.
    fn comic<'a>(scenes: u64, salt: u64) -> Vec<Scene<'a>> {
        let mut lots = Lots(salt * 100_000 + 50_000);
        (film(scenes, salt).into_iter())
            .map(|plain| {
                let width = 0.18 + 0.75 * lots.next().powi(2);
                let within = |x: f64| 0.5 + (x - 0.5) * width;
                let heads: Vec<Area> = (plain.heads.iter())
                    .map(|h| {
                        let (x, _) = h.middle();
                        head(within(x), 0.12 + 0.7 * lots.next(), 0.9 * h.height())
                    })
                    .collect();
                let many = (lots.next() * 4.0) as usize;
                let mut words: Vec<Words> = (0..many)
                    .map(|n| {
                        let top = 0.02 + (0.9 / many as f64) * (n as f64 + 0.4 * lots.next());
                        let half = width * (0.12 + 0.12 * lots.next());
                        let x = within(0.3 + 0.4 * lots.next());
                        Words {
                            area: Area {
                                left: x - half,
                                top,
                                right: x + half,
                                bottom: (top + 0.07 + 0.08 * lots.next()).min(0.99),
                            },
                            letters: 4 + (60.0 * lots.next()) as usize,
                        }
                    })
                    .collect();
                words.sort_by(|a, b| a.area.top.total_cmp(&b.area.top));
                Scene {
                    heads,
                    words,
                    bubble: None,
                    panel: Some(Panel { width, height: 1.0 }),
                    to_read: lots.next() < 0.12,
                    stacked: lots.next() < 0.06,
                    most: if width <= TALL_PANEL { 2.4 } else { 2.0 },
                    ..plain
                }
            })
            .collect()
    }

    /// Both kinds of film, six of each.
    fn films<'a>(scenes: u64) -> impl Iterator<Item = Vec<Scene<'a>>> {
        (0..6).flat_map(move |salt| [film(scenes, salt), comic(scenes, salt)])
    }

    /// Every sixtieth of a second of a shot, and one second after its end.
    fn moments(shot: &Shot) -> impl Iterator<Item = (f64, Window)> + '_ {
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let frames = ((shot.seconds() + 1.0) * 60.0) as u32;
        (0..=frames).map(|i| (f64::from(i) / 60.0, shot.at(f64::from(i) / 60.0)))
    }

    /// Whatever it is asked for, there is picture on the whole of the screen,
    /// and still when the next scene draws the end of it going on.
    #[test]
    fn there_is_picture_everywhere_at_every_moment() {
        for film in films(150) {
            for (scene, shot) in film.iter().zip(direct(&film)) {
                for (t, w) in moments(&shot) {
                    let half = w.w / 2.0 - 1e-9;
                    let inside = |at: f64| at - half >= 0.0 && at + half <= 1.0;
                    assert!(
                        w.w <= 1.0 && inside(w.x) && inside(w.y),
                        "{t}: {w:?} {shot:?}"
                    );
                    assert!(w.zoom() <= scene.most * 1.14, "{t}: {w:?} {shot:?}");
                }
            }
        }
    }

    /// The most a shot slides in a second, in frames, and the most it comes
    /// closer or goes back. A cut inside the picture is not a move.
    fn fastest(shot: &Shot) -> (f64, f64) {
        let path: Vec<(f64, Window)> = moments(shot).collect();
        let cuts: Vec<f64> = (shot.keys().windows(2))
            .filter(|two| two[0].t >= two[1].t)
            .map(|two| two[1].t)
            .collect();
        let steps = path.windows(2).filter(|two| {
            let cut = |t: &f64| (two[0].0..=two[1].0).contains(t);
            !cuts.iter().any(cut)
        });
        steps.fold((0.0, 0.0), |most, two| {
            let across = two[0].1.apart(&two[1].1) * 60.0;
            let closer = (two[0].1.w / two[1].1.w).ln().abs() * 60.0;
            (f64::max(most.0, across), f64::max(most.1, closer))
        })
    }

    /// Nothing is whipped past anybody: a third of the frame in a second at
    /// most, and a blow is the only thing that comes closer faster than a
    /// fifth. A voice that says a line in four fifths of the time it was
    /// thought to take makes a shot that much faster, and no more.
    #[test]
    fn nothing_is_hurried() {
        let (mut slow, mut all) = (0, 0);
        for film in films(150) {
            for (scene, shot) in film.iter().zip(direct(&film)) {
                let (across, closer) = fastest(&shot);
                assert!(across < 0.30, "{across}: {shot:?}");
                assert!(scene.blow || closer < 0.20, "{closer}: {shot:?}");
                all += 1;
                slow += u32::from(across < 0.15);
                if shot.seconds() < 2.0 {
                    continue;
                }
                let sooner = shot.lasting(0.8 * shot.seconds());
                let (across, closer) = fastest(&sooner);
                assert!(across < 0.40, "{across}: {sooner:?}");
                assert!(scene.blow || closer < 0.27, "{closer}: {sooner:?}");
            }
        }
        // And most of them take their time.
        assert!(slow * 100 >= all * 85, "{slow} of {all}");
    }

    /// However long a scene is it is never closer than the picture allows, nor
    /// hurried, and what there is to read is not grown out of the frame.
    #[test]
    fn a_scene_of_minutes_ends_no_closer_than_one_of_seconds() {
        let mut read = 0;
        for seconds in [12.0, 20.0, 45.0, 120.0] {
            for film in [film(60, 1), comic(60, 2), film(60, 3)] {
                let film: Vec<Scene> = (film.into_iter()).map(|s| Scene { seconds, ..s }).collect();
                for (scene, shot) in film.iter().zip(direct(&film)) {
                    let (across, closer) = fastest(&shot);
                    assert!(shot.closest() <= scene.most * 1.12, "{shot:?}");
                    assert!(
                        across < 0.30 && (scene.blow || closer < 0.20),
                        "{across} {closer}: {shot:?}"
                    );
                    if scene.blow {
                        assert!(shot.closest() < 1.3, "{shot:?}");
                    }
                    // Whole to the end, where it is what the shot is about.
                    let about = (speeches(scene).iter().map(|words| words.area))
                        .chain(scene.bubble)
                        .find(|area| shot.subject() == area.middle());
                    if let Some(area) = about.filter(|_| shot.kind == ShotKind::Bubble) {
                        let end = shot.at(seconds);
                        assert!(end.shows(&area) > 0.97, "{end:?} {area:?}");
                        read += 1;
                    }
                }
            }
        }
        assert!(read > 40, "only {read}");
    }

    /// The scene after a blow comes back out when there is time to, and not
    /// faster than anything else.
    #[test]
    fn it_comes_back_from_a_blow_when_there_is_time() {
        let mut came = [0, 0];
        for k in 0..400 {
            let mut lots = Lots(9_000 + 7 * k);
            let struck = Scene {
                blow: true,
                ..scene(k)
            };
            let seconds = 2.4 + 1.2 * lots.next();
            let after = Scene {
                seconds,
                heads: vec![head(
                    0.1 + 0.8 * lots.next(),
                    0.15 + 0.5 * lots.next(),
                    0.12 + 0.2 * lots.next(),
                )],
                ..scene(k + 1_000)
            };
            let shot = direct(&[struck, after])[1];
            let (across, closer) = fastest(&shot);
            assert!(across < 0.30 && closer < 0.20, "{closer}: {shot:?}");
            came[usize::from(seconds > 3.0)] += u32::from(shot.kind == ShotKind::Context);
        }
        assert!(came[1] > 100, "{came:?}");
    }

    /// The complaint this was written for: one move after another that looks
    /// the same.
    #[test]
    fn no_shot_is_made_twice_running() {
        for film in films(300) {
            let shots = direct(&film);
            let kinds: Vec<ShotKind> = shots.iter().map(|s| s.kind).collect();
            for (at, two) in kinds.windows(2).enumerate() {
                // A blow is where the story puts it, and a strip of panels or a
                // page to read where the comic does; and in half a second
                // nobody can tell what a camera did.
                use ShotKind::{Scroll, Settle, Steady};
                let given = matches!(two[0], Settle | Scroll | Steady)
                    || shots[at].seconds().min(shots[at + 1].seconds()) < 0.7;
                assert!(given || two[0] != two[1], "{at}: {two:?}");
            }
            let varied = |six: &[ShotKind]| {
                six.iter()
                    .map(|k| k.as_str())
                    .collect::<BTreeSet<_>>()
                    .len()
            };
            let six: Vec<usize> = kinds.windows(6).map(varied).collect();
            assert!(six.iter().all(|n| *n >= 3), "{:?}", six.iter().min());
            assert!(six.iter().sum::<usize>() * 10 >= six.len() * 50);
            let most = kinds
                .iter()
                .map(|k| kinds.iter().filter(|o| *o == k).count())
                .max();
            assert!(most.unwrap() * 100 <= 300 * 30, "{most:?} of 300");
        }
    }

    /// For how many seconds of a shot this can be seen whole.
    fn whole_for(shot: &Shot, thing: &Area) -> f64 {
        let all = (moments(shot)).filter(|(t, w)| *t <= shot.seconds() && w.shows(thing) > 0.999);
        all.count() as f64 / 60.0
    }

    /// What was asked for by name: closer, and then over to the bubble; or from
    /// the bubble to whoever is thinking it. Either way it is whole on the
    /// screen for long enough to be looked at.
    #[test]
    fn a_thought_is_gone_to() {
        let line = "He looked at the empty bowl. Somewhere out there was a very large dinner.";
        let bubble = head(0.78, 0.24, 0.4);
        let mut ways = BTreeSet::new();
        for seed in 0..60 {
            let thinking = Scene {
                text: line,
                seconds: shot::estimated_seconds(Some(line)),
                bubble: Some(bubble),
                ..scene(seed)
            };
            let shot = direct(&[thinking])[0];
            assert!(whole_for(&shot, &bubble) > 1.0, "{shot:?}");
            let (start, end) = (shot.at(0.0), shot.at(shot.seconds()));
            if shot.kind == ShotKind::Speaker {
                ways.insert("out of it");
                continue;
            }
            assert_eq!(shot.kind, ShotKind::Bubble);
            assert_eq!(shot.subject(), bubble.middle());
            assert!(end.shows(&bubble) > 0.999, "{end:?}");
            let from_the_thinker = start.zoom() > 1.1 && start.x < 0.5;
            assert!(start.zoom() < 1.05 || from_the_thinker, "{shot:?}");
            // From the face it goes *across* to the bubble.
            let far = shot.keys().iter().map(|k| k.at.x).fold(1.0, f64::min);
            let near = shot.keys().iter().map(|k| k.at.x).fold(0.0, f64::max);
            ways.insert(if near - far > 0.15 { "across" } else { "in" });
        }
        // Not always the same way, and by way of the face as a rule.
        assert!(ways.len() >= 2 && ways.contains("across"), "{ways:?}");
    }

    /// What is said in a picture is what its scene is about: the camera goes
    /// there, or begins there, close enough to read it.
    #[test]
    fn what_is_said_is_gone_to() {
        let line = "She put the letter down on the table. \"You could have told me,\" she said, \
                    and she did not look at him again.";
        let said = Words {
            area: Area {
                left: 0.60,
                top: 0.06,
                right: 0.86,
                bottom: 0.24,
            },
            letters: 40,
        };
        let film: Vec<Scene> = (0..80)
            .map(|seed| Scene {
                text: line,
                seconds: shot::estimated_seconds(Some(line)),
                words: vec![said],
                ..scene(seed)
            })
            .collect();
        let mut read = 0;
        for shot in direct(&film) {
            let close = moments(&shot).any(|(_, w)| w.zoom() > 1.25 && w.shows(&said.area) > 0.999);
            read += usize::from(close && whole_for(&shot, &said.area) > 1.0);
        }
        assert!(read >= 40, "{read} of 80");
        // By itself it is, always.
        for scene in film {
            let kind = direct(&[scene])[0].kind;
            assert!(
                matches!(kind, ShotKind::Bubble | ShotKind::Speaker),
                "{kind:?}"
            );
        }
    }

    /// Two balloons that touch are one speech; two at either end of a tall
    /// panel are read from the one to the other.
    #[test]
    fn a_page_is_read_from_its_first_word_to_its_last() {
        let words = |top: f64, bottom: f64| Words {
            area: Area {
                left: 0.40,
                top,
                right: 0.60,
                bottom,
            },
            letters: 30,
        };
        let page = |all: Vec<Words>, seed| Scene {
            heads: vec![head(0.5, 0.5, 0.12)],
            words: all,
            panel: Some(Panel {
                width: 0.34,
                height: 1.0,
            }),
            to_read: true,
            seconds: 7.0,
            most: 2.4,
            ..scene(seed)
        };
        let touching = page(vec![words(0.05, 0.15), words(0.16, 0.26)], 1);
        let speeches = speeches(&touching);
        assert_eq!(speeches.len(), 1);
        assert_eq!(
            (speeches[0].area.top, speeches[0].area.bottom),
            (0.05, 0.26)
        );
        assert_eq!(speeches[0].letters, 60);

        let mut down = 0;
        for seed in 0..40 {
            let (one, two) = (words(0.05, 0.15), words(0.80, 0.92));
            let shot = direct(&[page(vec![one, two], seed)])[0];
            if shot.kind != ShotKind::Read {
                continue;
            }
            down += 1;
            // Each of them is there to be read, and they come one by one.
            assert!(whole_for(&shot, &one.area) > 0.7, "{shot:?}");
            assert!(whole_for(&shot, &two.area) > 0.7, "{shot:?}");
            let first = |thing: &Area| {
                let seen = |w: &Window| w.zoom() > 1.2 && w.shows(thing) > 0.999;
                moments(&shot).find(|(_, w)| seen(w)).map(|(t, _)| t)
            };
            assert!(first(&one.area) < first(&two.area), "{shot:?}");
        }
        assert!(down >= 8, "{down} of 40");
    }

    /// Nobody watches one thing for nine seconds: a long line has more than one
    /// framing, or a picture that is worth a long look.
    #[test]
    fn a_long_scene_is_not_one_small_move() {
        let mut small = 0;
        for salt in 0..4 {
            let film: Vec<Scene> = (film(150, salt).into_iter())
                .map(|s| Scene {
                    seconds: 9.0,
                    blow: false,
                    ..s
                })
                .collect();
            for shot in direct(&film) {
                let at: Vec<Window> = moments(&shot).map(|(_, w)| w).collect();
                let most = |by: fn(&Window) -> f64| at.iter().map(by).fold(0.0, f64::max);
                let least = |by: fn(&Window) -> f64| at.iter().map(by).fold(9.0, f64::min);
                let closer = (most(|w| w.w) / least(|w| w.w)).ln();
                let further = (most(|w| w.x) - least(|w| w.x)).max(most(|w| w.y) - least(|w| w.y));
                small += usize::from(closer < 0.15 && further < 0.12);
            }
        }
        assert!(small * 100 <= 600 * 15, "{small} of 600");
    }

    /// The whole of a picture is seen in three scenes of four that have the time
    /// for it, at once or by going from its first word to its last, and it is
    /// never missing from three in a row.
    #[test]
    fn a_viewer_knows_where_they_are() {
        for film in films(300) {
            let shots = direct(&film);
            let never = |shot: &Shot| Shows::of(shot) == Shows::Never;
            let long: Vec<&Shot> = shots.iter().filter(|s| s.seconds() >= 2.5).collect();
            let seen = |s: &&&Shot| !never(s) || s.kind == ShotKind::Read;
            let seen = long.iter().filter(seen).count();
            assert!(seen * 100 >= long.len() * 75, "{seen} of {}", long.len());
            assert!(!shots.windows(3).any(|three| three.iter().all(never)));
        }
    }

    /// Nobody is left without half a face for the last thing seen of a scene,
    /// or stands in it with no head.
    #[test]
    fn it_stops_on_whole_people() {
        let (mut cut, mut all) = (0, 0);
        for film in films(150) {
            for (scene, shot) in film.iter().zip(direct(&film)) {
                let end = shot.at(shot.seconds());
                all += 1;
                cut += u32::from(end.cuts(&scene.heads) + end.beheads(&scene.heads) > 0.6);
            }
        }
        assert!(cut * 100 <= all * 6, "{cut} of {all}");
    }

    /// D-249: words in a picture are there to be read. With nothing known of
    /// where they are it is held still, and otherwise it is only gone to them.
    #[test]
    fn a_picture_that_is_mostly_writing_is_held_or_read() {
        for seed in 0..40 {
            let written = Scene {
                to_read: true,
                ..scene(seed)
            };
            let system = Scene {
                energy: SceneEnergy::System,
                ..scene(seed)
            };
            for shot in direct(&[written.clone(), system]) {
                assert_eq!(shot.kind, ShotKind::Steady);
                assert!(moments(&shot).all(|(_, w)| w.zoom() < 1.03), "{shot:?}");
            }
            let said = Words {
                area: head(0.7, 0.2, 0.3),
                letters: 40,
            };
            let shot = direct(&[Scene {
                words: vec![said],
                ..written
            }])[0];
            use ShotKind::{Bubble, Read, Speaker, Steady};
            assert!(
                matches!(shot.kind, Bubble | Read | Speaker | Steady),
                "{shot:?}"
            );
        }
    }

    /// A blow lands at once, on whom it lands, and the scene after it comes
    /// back out.
    #[test]
    fn a_blow_lands_and_is_then_seen() {
        for seed in 0..40 {
            let struck = Scene {
                blow: true,
                ..scene(seed)
            };
            let shots = direct(&[scene(seed + 100), struck, scene(seed + 200)]);
            assert_eq!(shots[1].kind, ShotKind::Settle);
            let landed = shots[1].at(LANDING_SECONDS + 0.1).zoom();
            assert!(landed > 1.1 && shots[1].at(0.0).zoom() < 1.02);
            // Barely: under 2% in a second.
            let crept = shots[1].at(shots[1].seconds()).zoom() / landed;
            assert!(crept < 1.0 + 0.02 * shots[1].seconds(), "{crept}");
            assert_eq!(shots[2].kind, ShotKind::Context);
            assert!(shots[2].at(0.0).zoom() > 1.25);
            let widest = moments(&shots[2]).map(|(_, w)| w.w).fold(0.0, f64::max);
            assert!(widest > 0.9);
        }
    }

    /// A picture that does not fill the frame has blur beside it (D-240),
    /// which is not looked at; and a strip of panels is read down (D-246).
    #[test]
    fn a_panel_is_looked_at_and_not_its_blur() {
        let panel = Panel {
            width: 0.6,
            height: 1.0,
        };
        for seed in 0..60 {
            let shot = direct(&[Scene {
                panel: Some(panel),
                heads: vec![head(0.32, 0.3, 0.2)],
                ..scene(seed)
            }])[0];
            for (_, w) in moments(&shot) {
                let past = |edge: f64| (edge - 0.3).max(0.0);
                let (left, right) = (0.5 - (w.x - w.w / 2.0), w.x + w.w / 2.0 - 0.5);
                // Either side shows as much blur as the other, or none.
                assert!((past(left) - past(right)).abs() < 0.06, "{w:?} {shot:?}");
            }
        }
        let strip = |stacked, seconds, width| {
            direct(&[Scene {
                panel: Some(Panel { width, height: 1.0 }),
                stacked,
                seconds,
                ..scene(3)
            }])[0]
        };
        let shot = strip(true, 6.0, 0.4);
        assert_eq!(shot.kind, ShotKind::Scroll);
        let (top, bottom) = (shot.at(0.0), shot.at(6.0));
        assert!(top.y - top.w / 2.0 < 0.03 && bottom.y + bottom.w / 2.0 > 0.97);
        // A tenth of the frame in a second.
        assert!((top.apart(&bottom) / 0.5625 / 6.0 - 0.1).abs() < 0.02);
        for other in [
            strip(false, 6.0, 0.4),
            strip(true, 3.0, 0.4),
            strip(true, 6.0, 0.6),
        ] {
            assert_ne!(other.kind, ShotKind::Scroll);
        }
    }

    /// A picture wider than the frame has its blur above and below it, and no
    /// shot begins or ends on that.
    #[test]
    fn a_wide_picture_is_not_tilted_into_its_blur() {
        let mut tilts = 0;
        for (height, y) in [(0.76, 0.36), (0.85, 0.3), (0.76, 0.6)] {
            let panel = Panel { width: 1.0, height };
            let film: Vec<Scene> = (0..300)
                .map(|seed| Scene {
                    panel: Some(panel),
                    heads: vec![head(0.4, y, 0.22)],
                    seconds: 5.0,
                    ..scene(seed)
                })
                .collect();
            for shot in direct(&film) {
                tilts += u32::from(shot.kind == ShotKind::Tilt);
                for (_, w) in moments(&shot) {
                    let past = |edge: f64| (edge - height / 2.0).max(0.0);
                    let (above, below) = (0.5 - (w.y - w.w / 2.0), w.y + w.w / 2.0 - 0.5);
                    assert!((past(above) - past(below)).abs() < 0.06, "{w:?} {shot:?}");
                }
            }
        }
        assert!(tilts >= 30, "only {tilts}");
    }

    /// The camera goes no closer than half as close again to where nobody was
    /// seen, whatever it does there: it is a guess.
    #[test]
    fn a_place_where_nobody_was_seen_is_not_gone_right_up_to() {
        let mut lots = Lots(77_000);
        let film: Vec<Scene> = (0..600)
            .map(|seed| Scene {
                heads: Vec::new(),
                points: [
                    (0.2 + 0.6 * lots.next(), 0.3 + 0.4 * lots.next()),
                    (0.2 + 0.6 * lots.next(), 0.3 + 0.4 * lots.next()),
                ],
                seconds: 1.5 + 6.0 * lots.next(),
                most: 2.4,
                ..scene(seed)
            })
            .collect();
        for shot in direct(&film) {
            assert!(shot.closest() <= NOBODY * CREPT.exp(), "{shot:?}");
        }
    }

    /// A cut inside a picture goes to another framing, or it looks like a slip
    /// of the hand; and it comes where the line pauses.
    #[test]
    fn a_cut_inside_a_picture_is_worth_making_and_on_the_pause() {
        let (mut cuts, mut heard) = (0, 0);
        for film in films(300) {
            for (scene, shot) in film.iter().zip(direct(&film)) {
                let twos = shot.keys().windows(2);
                for two in twos.filter(|two| two[0].t >= two[1].t) {
                    let change = differ(&two[0].at, &two[1].at);
                    assert!(change >= 0.8 * LEAST_CUT, "{change}: {shot:?}");
                }
                let pauses = shot::breaks(scene.text);
                if let Some(at) = shot.cuts_at().filter(|_| !pauses.is_empty()) {
                    let near = |pause: &f64| (pause * scene.seconds - at).abs() < 0.05;
                    cuts += 1;
                    heard += u32::from(pauses.iter().any(near));
                }
            }
        }
        assert!(cuts > 100 && heard * 10 >= cuts * 8, "{heard} of {cuts}");
    }

    /// D-249: a tall drawing nobody was found in has whoever is in it at the
    /// top, and is not shown from below.
    #[test]
    fn a_tall_drawing_nobody_was_seen_in_keeps_its_top() {
        let tall = Panel {
            width: 0.32,
            height: 1.0,
        };
        let film: Vec<Scene> = (0..300)
            .map(|seed| Scene {
                heads: vec![],
                panel: Some(tall),
                points: [(0.5, 0.95), (0.5, 0.8)],
                seconds: 2.0 + (seed % 7) as f64,
                ..scene(seed)
            })
            .collect();
        let mut kinds = BTreeSet::new();
        for shot in direct(&film) {
            kinds.insert(shot.kind.as_str());
            // A tilt comes up to it; anything else has it all the time.
            let tilts = shot.kind == ShotKind::Tilt;
            let from = if tilts { 0.97 } else { 0.0 };
            for k in 0..=40 {
                let share = from + (1.0 - from) * f64::from(k) / 40.0;
                let at = shot.at(share * shot.seconds());
                let top = at.y - at.w / 2.0;
                assert!(
                    top < 0.035,
                    "{top:.3} of it is cut off at {share:.2}: {shot:?}"
                );
            }
        }
        assert!(kinds.len() >= 5, "only {kinds:?}");
    }

    /// In a scene of a second or two one thing happens.
    #[test]
    fn a_short_scene_is_one_thing() {
        for seed in 0..80 {
            let short = Scene {
                seconds: 1.5,
                text: "He ran.",
                heads: vec![head(0.3, 0.4, 0.2), head(0.75, 0.4, 0.2)],
                bubble: (seed % 2 == 0).then(|| head(0.8, 0.2, 0.3)),
                ..scene(seed)
            };
            let shot = direct(&[short])[0];
            assert!(shot.cuts_at().is_none(), "{shot:?}");
            assert!(
                !matches!(shot.kind, ShotKind::Between | ShotKind::Bubble),
                "{shot:?}"
            );
        }
    }

    /// With nobody in the picture and nothing known of it, there is still
    /// somewhere to look, and more than one way to.
    #[test]
    fn an_empty_picture_is_filmed_too() {
        let empty: Vec<Scene> = (0..60)
            .map(|seed| Scene {
                heads: Vec::new(),
                lives: false,
                ..scene(seed)
            })
            .collect();
        let kinds: BTreeSet<&str> = direct(&empty).iter().map(|s| s.kind.as_str()).collect();
        assert!(kinds.len() >= 6, "{kinds:?}");
        assert!(
            !kinds.contains("orbit") && !kinds.contains("between"),
            "{kinds:?}"
        );
        assert!(direct(&[]).is_empty());
    }

    /// Shown closer than its pixels allow, a picture is soft: never.
    #[test]
    fn a_small_picture_is_not_gone_into() {
        let film: Vec<Scene> = (film(200, 3).into_iter())
            .map(|s| Scene { most: 1.35, ..s })
            .collect();
        for shot in direct(&film) {
            assert!(shot.closest() < 1.35 * 1.10, "{shot:?}");
        }
    }

    /// One line edited is a few scenes filmed again, not the rest of the film:
    /// each of them has to be rendered.
    #[test]
    fn an_edit_stays_where_it_was_made() {
        let film = film(400, 9);
        let before = direct(&film);
        assert_eq!(before, direct(&film));
        let mut changed = Vec::new();
        for at in (20..380).step_by(12) {
            let mut edited = film.clone();
            edited[at] = Scene {
                text: "He laughed, and then he looked at the door.",
                seconds: 4.0,
                heads: vec![head(0.7, 0.3, 0.25)],
                bubble: None,
                blow: false,
                ..scene(edited[at].seed)
            };
            let after = direct(&edited);
            changed.push((0..400).filter(|k| before[*k] != after[*k]).count());
        }
        changed.sort_unstable();
        let (median, most) = (changed[changed.len() / 2], changed[changed.len() - 1]);
        assert!(median <= 6 && most <= 45, "{changed:?}");
    }

    fn area(left: f64, top: f64, right: f64, bottom: f64) -> Area {
        Area {
            left,
            top,
            right,
            bottom,
        }
    }

    const LONGER: &str = "The bell rang once more over the harbour and nobody on the quay looked up \
                          from the nets that the storm had left them to mend before the evening tide.";
    const TWO: &str = "Succeed, and you sit at the high table. Fail, and you sweep under it.";

    /// A square page in a wide film: it has `rows` of panels, each with so many
    /// in it.
    fn page<'a>(text: &'a str, rows: &[usize], seed: u64) -> Scene<'a> {
        let (from, to) = (0.21875, 0.78125);
        #[allow(clippy::cast_precision_loss)]
        let high = 1.0 / rows.len() as f64;
        let mut panels = Vec::new();
        for (row, many) in rows.iter().enumerate() {
            #[allow(clippy::cast_precision_loss)]
            let (top, wide) = (high * row as f64, (to - from) / *many as f64);
            for at in 0..*many {
                #[allow(clippy::cast_precision_loss)]
                let left = from + wide * at as f64;
                panels.push(area(left, top, left + wide, top + high));
            }
        }
        let mut parts = vec![panels];
        if rows.len() > 1 && rows.iter().any(|many| *many > 1) {
            #[allow(clippy::cast_precision_loss)]
            let row = |row: usize| area(from, high * row as f64, to, high * (row + 1) as f64);
            parts.push((0..rows.len()).map(row).collect());
        }
        Scene {
            text,
            seconds: shot::estimated_seconds(Some(text)),
            heads: Vec::new(),
            panel: Some(Panel {
                width: to - from,
                height: 1.0,
            }),
            page: parts,
            lives: false,
            ..scene(seed)
        }
    }

    /// The parts of a page in the order they are gone to, 0 for all of it, and
    /// for each when the camera is there and when it sets off again.
    fn told(shot: &Shot) -> Vec<(usize, f64, f64)> {
        let mut told: Vec<(usize, f64, f64)> = Vec::new();
        for key in shot.keys() {
            let look = shot.light(key.t).from;
            let cut = shot.cuts_within(key.t - 1e-6, key.t);
            match told.last_mut() {
                Some((last, _, leaves)) if *last == look || (cut && *leaves < key.t) => {
                    *leaves = key.t;
                }
                _ => told.push((look, key.t, key.t)),
            }
        }
        told
    }

    /// Pages of every kind, with lines from the shortest to the longest.
    fn pages<'a>() -> Vec<Scene<'a>> {
        const LINES: [&str; 7] = [
            "No.",
            "Run! Now!",
            TWO,
            QUIET,
            "First the salt, then the flour, then the water, and then he waits for an hour.",
            "\"You came back.\" She put the lamp down. \"I had stopped counting the days.\" He \
             said nothing. The rain went on, and the boats knocked against each other in the dark.",
            "wordsthathavenospacesinthemanywherebutgoonandonforalongtimeallthesame",
        ];
        const ROWS: [&[usize]; 9] = [
            &[2],
            &[1, 1],
            &[3],
            &[1, 2],
            &[2, 1],
            &[1, 1, 1],
            &[2, 2],
            &[3, 3, 3],
            &[1, 1, 1, 1, 1, 1, 1, 1],
        ];
        let mut all = Vec::new();
        for (l, line) in LINES.into_iter().enumerate() {
            for (r, rows) in ROWS.into_iter().enumerate() {
                all.push(page(line, rows, (l * 100 + r) as u64));
            }
        }
        all
    }

    /// Each panel is told in its turn, all of it on the screen, and nothing on
    /// the screen is not picture.
    #[test]
    fn a_page_is_gone_through_in_the_order_it_is_read_in() {
        let all = pages();
        let mut tours = 0;
        for (scene, shot) in all.iter().zip(direct(&all)) {
            for (t, window) in moments(&shot) {
                let half = window.w / 2.0;
                assert!(
                    window.x - half > -1e-9 && window.x + half < 1.0 + 1e-9,
                    "{t}"
                );
                assert!(
                    window.y - half > -1e-9 && window.y + half < 1.0 + 1e-9,
                    "{t}"
                );
            }
            if shot.kind != ShotKind::Page {
                assert_eq!(shot.parts(), 0);
                continue;
            }
            tours += 1;
            let parts = (scene.page.iter())
                .find(|parts| parts.len() == shot.parts())
                .expect("the panels, or the same page in fewer parts");
            let told = told(&shot);
            let order: Vec<usize> = told.iter().map(|(look, ..)| *look).collect();
            let all: Vec<usize> = (1..=parts.len()).collect();
            let first = usize::from(order[0] == 0);
            assert_eq!(order[first..], all, "{:?}", scene.text);
            for (at, (look, from, leaves)) in told.iter().enumerate().skip(first) {
                let to = told.get(at + 1).map_or(shot.seconds(), |next| next.1);
                for t in [*from, leaves - 0.05] {
                    let shown = shot.at(t).shows(&parts[look - 1]);
                    assert!(shown > 0.93, "{look} of {:?} at {t}: {shown}", scene.text);
                }
                assert!(leaves - from > 0.45, "{look} of {:?}: {told:?}", scene.text);
                assert!(
                    to - from > 0.85,
                    "{look} of {:?}: {from} to {to}",
                    scene.text
                );
            }
        }
        assert!(tours > 30, "{tours}");
    }

    /// Two sentences and two panels: when the second begins the camera is on the
    /// second panel and it is lit, and until just before that the first one is.
    #[test]
    fn the_camera_is_at_a_panel_when_its_sentence_begins() {
        for rows in [&[2][..], &[1, 1]] {
            let scene = page(TWO, rows, 7);
            let shot = direct(std::slice::from_ref(&scene))[0];
            let pause = shot::breaks(TWO)[0] * scene.seconds;
            let (look, from, _) = *told(&shot).last().unwrap();
            assert_eq!(look, 2);
            assert!((from - pause).abs() < 0.05, "{from} for {pause}");
            let lit = shot.light(pause + 0.05);
            assert!(lit.to == 2 && lit.share > 0.99, "{lit:?}");
            assert!(shot.at(pause).shows(&scene.page[0][1]) > 0.95);
            let before = shot.light(pause - 0.5);
            assert!(before.from == 1 && before.share < 0.01, "{before:?}");
            assert_eq!(shot.light(shot.seconds()).to, 2);
        }
    }

    /// A line too short for nine panels gets the three rows, one too short for
    /// those the page, and a strip of more panels than anybody could follow is
    /// read down.
    #[test]
    fn a_short_line_gets_fewer_parts_and_none_of_them_is_a_flash() {
        let parts = |scene: Scene| direct(&[scene])[0].parts();
        assert_eq!(parts(page(QUIET, &[3, 3, 3], 1)), 3);
        assert_eq!(parts(page("Run! Now!", &[3, 3, 3], 1)), 0);
        assert_eq!(parts(page("No.", &[2], 1)), 0);
        let mut strip = page(pages()[50].text, &[1; 8], 1);
        strip.panel = Some(Panel {
            width: 0.3,
            height: 1.0,
        });
        strip.stacked = true;
        assert_eq!(direct(&[strip])[0].kind, ShotKind::Scroll);
    }

    /// When there is no time for the way through every panel there may be for
    /// the way through the rows: a line somewhat longer never shows less of the
    /// page than a shorter one.
    #[test]
    fn a_page_with_no_time_for_every_panel_is_told_by_its_rows() {
        for rows in [&[1, 2][..], &[2, 2, 2], &[1, 2, 2], &[3, 3], &[2, 2]] {
            // As wide as the film, where the ways are longest.
            let mut scene = page(LONGER, rows, 3);
            scene.panel = None;
            for part in scene.page.iter_mut().flatten() {
                part.left = (part.left - 0.21875) / 0.5625;
                part.right = (part.right - 0.21875) / 0.5625;
            }
            let mut before = 0;
            for tenths in 20..90 {
                scene.seconds = f64::from(tenths) / 10.0;
                let parts = direct(std::slice::from_ref(&scene))[0].parts();
                assert!(parts >= before, "{rows:?}, {}: {parts}", scene.seconds);
                before = parts;
            }
            assert_eq!(before, rows.iter().sum::<usize>());
        }
    }

    /// From the end of one row to the start of the next is a cut: a slide would
    /// go over the middle of the page, where there is nothing to follow.
    #[test]
    fn it_slides_along_a_row_and_cuts_to_the_next() {
        let line = pages()[50].text;
        let shot = direct(&[page(line, &[2, 2], 3)])[0];
        assert_eq!(shot.parts(), 4);
        let starts = |look: usize| told(&shot).iter().find(|(at, ..)| *at == look).unwrap().1;
        let gone = |t: f64| shot.at(t - 1e-3).apart(&shot.at(t + 1e-3));
        assert!(gone(starts(2)) < 0.02, "along a row");
        assert!(gone(starts(3)) > 0.2, "to the next");
        assert!(gone(starts(4)) < 0.02, "along the second");
    }

    /// No gutter is where the captions are while a panel is told, when the page
    /// can be shown so that none is.
    #[test]
    fn a_gutter_does_not_go_through_the_captions() {
        for high in [0.4, 0.5, 0.55, 0.6, 0.65, 0.7] {
            let mut scene = page(TWO, &[1, 1], 5);
            let (over, under) = scene.page[0].split_at_mut(1);
            over[0].bottom = high;
            under[0].top = high;
            let shot = direct(&[scene])[0];
            let told = told(&shot);
            let (_, from, to) = *told.iter().find(|(look, ..)| *look == 1).unwrap();
            for (t, window) in moments(&shot).filter(|(t, _)| (from..to).contains(t)) {
                let gutter = (high - window.y) / window.w + 0.5;
                assert!(!(0.81..0.93).contains(&gutter), "{high} at {t}: {gutter}");
            }
        }
    }

    /// What is written in a panel is not where the captions are while it is
    /// told: the camera does not go into it, or goes a little further out.
    #[test]
    fn what_is_written_in_a_panel_is_not_under_the_captions() {
        for (high, foot) in [(0.567, 0.478), (0.567, 0.54), (0.5, 0.47), (0.62, 0.6)] {
            let mut scene = page(TWO, &[1, 1], 5);
            let (over, under) = scene.page[0].split_at_mut(1);
            over[0].bottom = high;
            under[0].top = high;
            // A list from the top of the panel to `foot`, and a face below it.
            scene.words = [0.1, 0.3, foot]
                .map(|bottom| Words {
                    area: area(0.4, bottom - 0.035, 0.6, bottom),
                    letters: 7,
                })
                .to_vec();
            scene.heads = vec![head(0.5, high + 0.2, 0.2)];
            let shot = direct(&[scene])[0];
            let told = told(&shot);
            let (_, from, to) = *told.iter().find(|(look, ..)| *look == 1).unwrap();
            for (t, window) in moments(&shot).filter(|(t, _)| (from..to - 0.02).contains(t)) {
                let down = |y: f64| (y - window.y) / window.w + 0.5;
                let (top, bottom) = (down(foot - 0.035), down(foot));
                assert!(
                    top > 0.95 || bottom < 0.80,
                    "{high}, {foot} at {t}: {top} to {bottom}"
                );
            }
        }
    }

    /// Somebody's head, or a picture laid over a panel, is never cut to go
    /// closer.
    #[test]
    fn what_matters_in_a_panel_stays_whole() {
        let mut nearer = 0;
        for x in [0.27, 0.32, 0.36, 0.42, 0.46] {
            for y in [0.1, 0.2, 0.5, 0.8, 0.9] {
                let mut scene = page(TWO, &[2], 9);
                // Two people, as far apart as the panel is high in some of these.
                let (face, inset) = (head(x, y, 0.16), area(0.53, 0.02, 0.77, 0.2));
                let other = head(0.36, 1.0 - y, 0.16);
                scene.heads = vec![face, other];
                scene.insets = vec![inset];
                let shot = direct(&[scene])[0];
                for (t, window) in moments(&shot) {
                    let light = shot.light(t);
                    for (look, thing) in [(1, &face), (1, &other), (2, &inset)] {
                        if light.from == look && light.to == look && t < shot.seconds() {
                            assert!(window.shows(thing) > 0.98, "{look} at {t}: {x},{y}");
                            nearer += u32::from(window.w < 0.95);
                        }
                    }
                }
            }
        }
        assert!(nearer > 0, "it does go closer where it can");
    }

    /// A picture in a film of its own shape with a smaller one in a corner of
    /// it, and somebody in the middle.
    fn with_an_aside(text: &str, aside: Area, seed: u64) -> Scene<'_> {
        Scene {
            text,
            seconds: shot::estimated_seconds(Some(text)),
            heads: vec![head(0.5, 0.35, 0.22)],
            insets: vec![aside],
            aside: Some((aside, 2.6)),
            ..scene(seed)
        }
    }

    const CORNERS: [(f64, f64); 4] = [(0.0, 0.0), (0.76, 0.02), (0.03, 0.68), (0.74, 0.7)];

    /// D-256. All of the drawing first; then the small picture, whole and large,
    /// from when the next thing is said for as long as the camera is there.
    #[test]
    fn a_picture_laid_over_a_drawing_is_gone_into() {
        let long = pages()[50].text;
        for (at, (left, top)) in CORNERS.into_iter().enumerate() {
            for (wide, high) in [(0.24, 0.3), (0.2, 0.2), (0.24, 0.5)] {
                let aside = area(left, top, left + wide, (top + high).min(1.0));
                for text in [TWO, long] {
                    let scene = with_an_aside(text, aside, at as u64);
                    let shot = direct(std::slice::from_ref(&scene))[0];
                    assert_eq!(shot.kind, ShotKind::Inset, "{text:?}");
                    assert!(shot.at(0.4).zoom() < 1.02, "all of it first");
                    let keys = shot.keys();
                    let (there, leaves) = (keys[2].t, keys[3].t.max(keys[2].t + 1.0));
                    let pauses = shot::breaks(text);
                    assert!(
                        (pauses.iter()).any(|t| (t * scene.seconds - there).abs() < 0.05),
                        "{there} of {pauses:?}"
                    );
                    let before = shot.at(0.4).shows(&aside);
                    assert!(before > 0.97, "{before}");
                    for (t, window) in moments(&shot).filter(|(t, _)| (there..leaves).contains(t)) {
                        let shown = window.shows(&aside);
                        assert!(shown > 0.97, "{aside:?} at {t}: {shown}");
                        let large = (aside.height() / window.w).max(wide / window.w);
                        assert!(large > 0.42, "{aside:?} at {t}: {large}");
                    }
                    let (at, later) = (shot.at(there + 0.3), shot.at(leaves - 0.3));
                    assert!(later.zoom() > 1.005 * at.zoom(), "it stands still");
                    let (across, closer) = fastest(&shot);
                    assert!(across < 0.8 && closer < 1.0, "{across} {closer}");
                }
            }
        }
    }

    /// It comes out again when the line is long, in some scenes and not in
    /// others when it is less so, and never after one of a few seconds.
    #[test]
    fn it_comes_out_of_the_small_picture_when_there_is_time() {
        let out = |seconds: f64| {
            let shots = (0..24).map(|seed| {
                let mut scene = with_an_aside(pages()[50].text, area(0.74, 0.02, 1.0, 0.34), seed);
                scene.seconds = seconds;
                direct(&[scene])[0]
            });
            shots
                .filter(|shot| shot.at(shot.seconds()).zoom() < 1.1)
                .count()
        };
        assert_eq!((out(5.0), out(6.9), out(14.0)), (0, 0, 24));
        let some = out(8.0);
        assert!((1..24).contains(&some), "{some}");
    }

    /// The way into one that is nearly as large as the drawing is short, and is
    /// not a jerk for that.
    #[test]
    fn a_short_way_into_a_small_picture_takes_its_time() {
        let shot = direct(&[with_an_aside(TWO, area(0.42, 0.02, 1.0, 0.6), 3)])[0];
        assert_eq!(shot.kind, ShotKind::Inset);
        let keys = shot.keys();
        assert!(keys[2].at.zoom() < 1.7, "{}", keys[2].at.zoom());
        assert!(keys[2].t - keys[1].t > 0.55, "{keys:?}");
    }

    /// It is the picture's own: two in a row are both gone into. Not in a line
    /// that is over before that, not on a blow, and not away from what somebody
    /// in the drawing says or thinks, unless that is in the small picture.
    #[test]
    fn what_a_small_picture_does_not_come_before() {
        let aside = area(0.74, 0.02, 1.0, 0.34);
        let kind = |change: &dyn Fn(&mut Scene)| {
            let mut scene = with_an_aside(TWO, aside, 3);
            change(&mut scene);
            direct(&[scene])[0].kind
        };
        let written = |at: Area| {
            vec![Words {
                area: at,
                letters: 30,
            }]
        };
        let two = [TWO, TWO].map(|text| with_an_aside(text, aside, 3));
        assert!((direct(&two).iter()).all(|shot| shot.kind == ShotKind::Inset));
        assert_eq!(
            kind(&|scene| scene.words = written(area(0.78, 0.1, 0.96, 0.2))),
            ShotKind::Inset
        );
        for change in [
            &|scene: &mut Scene| scene.seconds = 2.0,
            &|scene: &mut Scene| scene.blow = true,
            &|scene: &mut Scene| scene.words = written(area(0.05, 0.1, 0.3, 0.3)),
            &|scene: &mut Scene| scene.bubble = Some(area(0.05, 0.1, 0.3, 0.3)),
            &|scene: &mut Scene| scene.aside = None,
        ] as [&dyn Fn(&mut Scene); 5]
        {
            assert_ne!(kind(change), ShotKind::Inset);
        }
    }

    /// The camera takes the window with somebody's face whole beside the small
    /// picture, or out of the frame, over the one that cuts through it.
    #[test]
    fn a_face_beside_a_small_picture_is_not_cut_when_there_is_a_way() {
        let aside = area(0.74, 0.02, 1.0, 0.34);
        for x in [0.46, 0.5, 0.54, 0.58] {
            let mut scene = with_an_aside(TWO, aside, 3);
            scene.heads = vec![head(x, 0.25, 0.2)];
            let shot = direct(&[scene.clone()])[0];
            let end = shot.at(shot.seconds());
            assert!(end.shows(&aside) > 0.97);
            let cut = end.cuts(&scene.heads);
            assert!(cut < 0.35, "{x}: {cut}");
        }
    }
}
