//! The Story camera: told plainly, by the cut (D-259).
//!
//! Measured on a film of 2,535 cuts, frame by frame. What it does is little,
//! and it does the same little thing for hours without anybody tiring of it:
//!
//! - **Every picture comes closer, slowly and evenly**: 1.5% in a second, never
//!   out again, and so little that it is felt rather than seen.
//! - **A picture that does not fit the frame is shown a part at a time.** A tall
//!   one from the feet up to the face; a page of panels with one quick slide
//!   from each to the next; a small picture laid over a drawing with one quick
//!   push into it. Each begins as something new is said.
//! - **A cut is a cut**, nineteen times in twenty, because the next picture is
//!   the next thing that is told.
//! - **The others say one thing each.** The story is somewhere else: both
//!   pictures go across. A day has gone by: through black. Something goes off,
//!   somebody freezes, shouts, shakes: the picture jumps ([`crate::shock`]).
//!
//! What makes that work is how seldom it is, so the rarest and strongest reason
//! chooses first and nothing else happens near it. There is no other rule for
//! variety: here the pictures are what changes.
//!
//! Where the Recap camera films a picture as a scene, this one turns the page.
//!
//! Pure, and decided for the whole film before anything is rendered.

use crate::accent::{self, Elsewhen};
use crate::direct::{self, Scene};
use crate::hash::lot;
use crate::lettering::Area;
use crate::shock::{Jolt, shock};
use crate::shot::{self, Key, Shot, ShotKind};
use crate::tour::Tour;
use crate::transition::{Drawn, Transition};
use crate::window::Window;

/// How much closer the picture gets in a second, as the logarithm of the zoom;
/// and while it is also going across, when more would be a swoop.
const CREEP: f64 = 0.015;
const CREEP_ON_THE_WAY: f64 = 0.007;

/// How much closer it gets in one scene at the most. A scene of a minute then
/// stops, rather than ending inside somebody's eye.
const CREPT: f64 = 0.20;

/// A quick move: from one place to the next, and how that is softened. Together
/// it is seen for just over half a second.
const QUICK: f64 = 0.334;
const QUICKLY: f64 = 0.232;
/// The same from panel to panel of a page that is gone into, which is further.
const FURTHER: f64 = 0.45;

/// The least that a part of a page is looked at.
const LEAST: f64 = 1.0;

/// How much of the frame's width a page of panels side by side goes across, and
/// how much closer it is shown when it would fill the frame, to have anywhere to
/// go.
const ACROSS: f64 = 0.16;
const PAGE_CLOSER: f64 = 1.16;

/// A picture is shown a part at a time when it covers no more than this of the
/// frame's width: 8 to 9 and narrower in a film of 16:9, which is every upright
/// one. One that is nearly square, up to 5 to 4, may be, and is when none of the
/// last few scenes was: a film of squares would do nothing else.
const TALL_ONE: f64 = 0.50;
const SQUARE_ONE: f64 = 0.70;
const SQUARES_APART: usize = 3;
/// How much larger than all of it a tall picture is shown: enough that it is not
/// a strip in the middle of the frame, and three quarters of it still show.
const TALL: f64 = 1.47;
const TALLEST: f64 = 1.60;
/// How far it goes in a second at the most, in frames, and in how many seconds
/// it goes when there is time.
const RISES: f64 = 0.36;
const RISING: f64 = 2.0;
/// The shortest scene that has time for it.
const LEAST_RISE: f64 = 1.5;

/// The shortest scene that goes into a small picture, how much of it is left
/// when it has, and where in it that is, as a share.
const LEAST_INSET: f64 = 2.4;
const IN_THE_INSET: f64 = 0.9;

/// How near a jolt is to the scene's first frame to be on the cut, in seconds,
/// and how much of the scene there has to be after one.
const ON_THE_CUT: f64 = 0.35;
const AFTER_IT: f64 = 1.0;

/// How long a line may be that has its jolt on the cut when it only gets to it
/// at the end: *"Everyone froze."* is over before there is time for one, and the
/// picture shows them frozen from its first frame.
const SAID_AT_ONCE: f64 = 2.6;

/// How near a caption has to change for a move to wait for it, or not to.
pub const WITH_THE_WORDS: f64 = 0.35;

/// The fewest scenes between two effects of any kind, between two jolts, between
/// two dips to black, and between a move to another place, or only to a little
/// later, and anything else.
const APART: usize = 4;
const JOLTS_APART: usize = 12;
const DIPS_APART: usize = 40;
const PLACES_APART: usize = 6;
const LATER_APART: usize = 12;

/// What a jolt has to weigh ([`shock`]), and what is left of that when the same
/// one was used in the scenes around: people shout all the time, and a shout is
/// then only shown now and then, while every explosion is one.
const ENOUGH: f64 = 1.55;
const AGAIN: (usize, f64) = (60, 0.7);

/// How one scene is told.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Told {
    /// The camera through it.
    pub shot: Shot,
    /// What it opens with, when it is not simply cut to.
    pub opens: Option<Drawn>,
    /// What the picture does in it, once.
    pub beat: Option<Beat>,
    /// Whether it ends in black, for the next one to come out of.
    pub closes: bool,
}

/// What a picture does once in a scene, and when.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Beat {
    /// Which.
    pub jolt: Jolt,
    /// When, in seconds from the scene's first frame; as it is planned, by how
    /// long the line is thought to take.
    pub at: f64,
    /// Why, for the log.
    pub because: &'static str,
}

impl Beat {
    /// The film's first frame, which wakes whoever has just pressed play.
    pub const OPENING: Beat = Beat {
        jolt: Jolt::Bounce,
        at: 0.0,
        because: "the film begins",
    };

    /// The same beat in a scene that lasts `seconds` rather than `planned`, on
    /// the change of caption nearest to it when there is one within
    /// [`WITH_THE_WORDS`]. `None` when there is no longer time for it.
    #[must_use]
    pub fn lasting(self, planned: f64, seconds: f64, captions: &[f64]) -> Option<Beat> {
        let at = self.at * seconds / planned.max(0.1);
        let near = |moment: &f64| (moment - at).abs();
        let at = (captions.iter().copied())
            .min_by(|a, b| near(a).total_cmp(&near(b)))
            .filter(|moment| near(moment) <= WITH_THE_WORDS)
            .unwrap_or(at);
        Beat { at, ..self }.placed(seconds)
    }

    /// The beat where it may be in a scene this long. On the cut the picture
    /// drops into its place; later in the scene it is there already, and can only
    /// swell.
    fn placed(self, seconds: f64) -> Option<Beat> {
        if self.at < ON_THE_CUT {
            return Some(Beat { at: 0.0, ..self });
        }
        let jolt = match self.jolt {
            Jolt::Land => Jolt::Bounce,
            other => other,
        };
        (self.at + AFTER_IT <= seconds).then_some(Beat { jolt, ..self })
    }

    /// Where the picture is, `seconds` into the scene; `None` when it is where it
    /// would be anyway.
    ///
    /// As they were measured: a picture that drops in begins a fifth smaller and
    /// is in place in seven frames of thirty; one that swells is at its largest,
    /// 4% more, in three, and back in twelve; one that shakes goes a few pixels
    /// aside, over and over, for most of a second.
    #[must_use]
    pub fn pose(&self, seconds: f64) -> Option<Pose> {
        const LANDS: f64 = 7.0 / 30.0;
        const SWELLS: [f64; 13] = [
            0.955, 1.015, 1.038, 1.042, 1.041, 1.037, 1.033, 1.027, 1.021, 1.015, 1.010, 1.005, 1.0,
        ];
        const SHAKES: f64 = 0.9;
        let mut t = seconds - self.at;
        if self.at <= 0.0 {
            // The shutter opens a little before the first frame.
            t = t.max(0.0);
        }
        if t < 0.0 {
            return None;
        }
        let zoom = |zoom: f64| Pose {
            zoom,
            aside: (0.0, 0.0),
        };
        match self.jolt {
            Jolt::Flash => None,
            Jolt::Land => (t < LANDS).then(|| zoom(1.0 - 0.207 * (1.0 - t / LANDS).powi(3))),
            Jolt::Bounce => {
                let at = t * 30.0;
                #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                let from = at as usize;
                let size = |k: usize| {
                    if k == 0 && self.at > 0.0 {
                        1.0
                    } else {
                        SWELLS[k]
                    }
                };
                (from + 1 < SWELLS.len())
                    .then(|| zoom(size(from) + (size(from + 1) - size(from)) * at.fract()))
            }
            Jolt::Shake => (t < SHAKES).then(|| {
                // At its strongest in two frames, and then less and less.
                let much = (t / 0.066).min(1.0) * (1.0 - t / SHAKES).powf(1.3);
                let wave = |times: f64, off: f64| (std::f64::consts::TAU * times * t + off).sin();
                Pose {
                    // By more than it goes aside, so no edge of it shows.
                    zoom: 1.0 + 0.018 * much,
                    aside: (
                        0.0042 * much * (0.6 * wave(6.0, 0.0) + 0.4 * wave(9.0, 1.1)),
                        0.0060 * much * (0.6 * wave(9.0, 2.0) + 0.4 * wave(6.0, 0.6)),
                    ),
                }
            }),
        }
    }

    /// How much of the frame is white, `seconds` into the scene: nearly all of it
    /// at once, and gone evenly in five frames of thirty at a cut and in seven
    /// where there is nothing else new to see.
    #[must_use]
    pub fn white(&self, seconds: f64) -> f64 {
        let lasts = if self.at > 0.0 { 7.0 } else { 5.0 } / 30.0;
        let t = seconds - self.at;
        if self.jolt != Jolt::Flash || t < -1e-9 {
            return 0.0;
        }
        0.88 * (1.0 - t / lasts).clamp(0.0, 1.0)
    }

    /// A stable description, for the segment key and the log.
    #[must_use]
    pub fn descriptor(&self) -> String {
        format!("{}@{:.3}", self.jolt.as_str(), self.at)
    }
}

/// How a beat has the picture at one moment.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Pose {
    /// How many times larger it is, about the middle of the frame.
    pub zoom: f64,
    /// How far aside, across and down, as shares of the frame's width and height.
    pub aside: (f64, f64),
}

/// How long the end of a scene that [`Told::closes`] takes to go to black, in
/// seconds.
pub const CLOSING: f64 = 0.4;

/// How every scene of a film is told, in order. `same[k]` is whether scene `k`
/// has the picture of the one before it; without `effects` every cut is a plain
/// one and no picture jumps.
#[must_use]
pub fn tell(film: &[Scene], same: &[bool], effects: bool) -> Vec<Told> {
    let same = |k: usize| same.get(k).copied().unwrap_or(false);
    let mut told: Vec<Told> = Vec::with_capacity(film.len());
    for (k, scene) in film.iter().enumerate() {
        let before = told.last().filter(|_| same(k) && scene.page.is_empty());
        let lately = told.iter().rev().take(SQUARES_APART);
        let rested = lately
            .into_iter()
            .all(|told| told.shot.kind != ShotKind::Tilt);
        let shot = before.map_or_else(
            || filmed(scene, rested),
            |before| goes_on(&before.shot, scene),
        );
        told.push(Told {
            shot,
            opens: None,
            beat: None,
            closes: false,
        });
    }
    if effects {
        Effects {
            film,
            told: &mut told,
        }
        .plan(&same);
    }
    told
}

/// The effects of a film as they are given out.
struct Effects<'a, 'b> {
    film: &'a [Scene<'b>],
    told: &'a mut [Told],
}

impl Effects<'_, '_> {
    fn plan(&mut self, same: &impl Fn(usize) -> bool) {
        if let Some(first) = self.told.first_mut() {
            first.beat = Some(Beat::OPENING);
        }
        // Where the line says the story goes on to: the strongest reason there
        // is, and the one a viewer would be lost without.
        let went: Vec<(usize, Elsewhen)> = (1..self.film.len())
            .filter_map(|k| {
                let went = accent::moves_on(self.film[k].text, self.film[k - 1].text)?;
                Some((k, went))
            })
            .collect();
        // Black is for the longest of the times that pass, and seldom.
        let long = |(k, went): &(usize, Elsewhen)| match went {
            Elsewhen::LongAfter(long) => Some((*k, *long)),
            _ => None,
        };
        let mut nights: Vec<(usize, f64)> = went.iter().filter_map(long).collect();
        nights.sort_by(|(a, one), (b, other)| other.total_cmp(one).then(a.cmp(b)));
        for (k, _) in nights {
            self.dips(k);
        }
        // The same picture going across to itself says nothing.
        let went = || went.iter().filter(|(k, _)| !same(*k));
        for (k, _) in went().filter(|(_, went)| *went == Elsewhen::Elsewhere) {
            self.glides(*k, PLACES_APART, "the story is elsewhere");
        }
        for (k, _) in went().filter(|(_, went)| *went != Elsewhen::Elsewhere) {
            self.glides(*k, LATER_APART, "time has passed");
        }
        self.jolts();
    }

    /// Whether anything happens within `apart` scenes of one.
    fn is_near(&self, k: usize, apart: usize, what: impl Fn(&Told) -> bool) -> bool {
        let around = (k + 1).saturating_sub(apart)..(k + apart).min(self.told.len());
        self.told[around].iter().any(what)
    }

    fn has_any(told: &Told) -> bool {
        told.opens.is_some() || told.beat.is_some()
    }

    /// Through black into scene `k`, if there is time for it and none was near.
    fn dips(&mut self, k: usize) {
        let is_a_dip = |told: &Told| told.opens.is_some_and(|d| d.kind == Transition::Dawn);
        if self.film[k].seconds < 2.0
            || self.film[k - 1].seconds < 1.6
            || self.is_near(k, DIPS_APART, is_a_dip)
            || self.is_near(k, APART, Self::has_any)
        {
            return;
        }
        self.told[k].opens = Some(drawn(Transition::Dawn, "time has passed"));
        self.told[k - 1].closes = true;
    }

    fn glides(&mut self, k: usize, apart: usize, because: &'static str) {
        let time = self.film[k].seconds >= 1.2 && self.film[k - 1].seconds >= 1.0;
        if time && !self.is_near(k, apart, Self::has_any) {
            self.told[k].opens = Some(drawn(Transition::Glide, because));
        }
    }

    /// What makes a viewer jump, the strongest first.
    fn jolts(&mut self) {
        let mut found: Vec<(f64, usize, Beat)> = (1..self.film.len())
            .filter_map(|k| {
                let scene = &self.film[k];
                let shock = shock(scene.text)?;
                let at = shot::when_said(scene.text, shock.at) * scene.seconds;
                let at_once = scene.seconds <= SAID_AT_ONCE && at + AFTER_IT > scene.seconds;
                let at = if at_once { 0.0 } else { at };
                let beat = Beat {
                    jolt: shock.jolt,
                    at,
                    because: shock.because,
                };
                let beat = beat.placed(scene.seconds)?;
                // Something to read is not shaken, and a picture that is on its
                // way somewhere is not stopped.
                let busy = self.told[k].shot.keys().len() > 3;
                if scene.to_read || (busy && beat.at > 0.0) {
                    return None;
                }
                let on_the_cut = if beat.at == 0.0 { 0.25 } else { 0.0 };
                Some((shock.weight + on_the_cut, k, beat))
            })
            .collect();
        let lot = |k: usize| lot(&[b"jolt-v1", &self.film[k].seed.to_le_bytes()]);
        found.sort_by(|(one, a, _), (other, b, _)| {
            (other.total_cmp(one)).then_with(|| lot(*a).total_cmp(&lot(*b)))
        });
        for (weight, k, beat) in found {
            let like_it = |told: &Told| told.beat.is_some_and(|b| b.jolt == beat.jolt);
            let again = self.is_near(k, AGAIN.0, like_it);
            let weight = weight * if again { AGAIN.1 } else { 1.0 };
            // The film's first frame is no reason not to show what goes off soon
            // after it.
            let jolted = |told: &Told| told.beat.is_some_and(|beat| beat != Beat::OPENING);
            if weight >= ENOUGH
                && !self.told[k].closes
                && !self.is_near(k, JOLTS_APART, jolted)
                && !self.is_near(k, APART, Self::has_any)
            {
                self.told[k].beat = Some(beat);
            }
        }
    }
}

const fn drawn(kind: Transition, because: &'static str) -> Drawn {
    Drawn {
        kind,
        seconds: kind.seconds(),
        because,
    }
}

const fn key(t: f64, at: Window) -> Key {
    Key { t, at }
}

/// The camera through one scene. `rested` when no picture was gone over in the
/// last few.
fn filmed(scene: &Scene, rested: bool) -> Shot {
    page(scene)
        .or_else(|| inset(scene))
        .or_else(|| rise(scene, rested))
        .unwrap_or_else(|| creep(scene))
}

/// A window so much closer, on the same middle, wherever that is.
fn nearer(window: Window, much: f64) -> Window {
    Window {
        w: window.w * (-much).exp(),
        ..window
    }
}

/// How much closer it is after some seconds.
fn crept(seconds: f64) -> f64 {
    (CREEP * seconds).min(CREPT)
}

/// The middle nearest to `aim` for a window `w` wide to have all of these in it,
/// along one side: what is first in the list matters most, and what does not fit
/// with that is left out of it.
fn holds(aim: f64, w: f64, things: impl Iterator<Item = (f64, f64)>) -> f64 {
    let (mut least, mut most) = (w / 2.0, 1.0 - w / 2.0);
    for (from, to) in things {
        let (own_least, own_most) = (to - w / 2.0, from + w / 2.0);
        let (l, m) = (f64::max(least, own_least), f64::min(most, own_most));
        if l <= m {
            (least, most) = (l, m);
        }
    }
    aim.clamp(least, most.max(least))
}

/// The window `w` wide nearest to a place that cuts through nobody's head and
/// nothing that is written.
fn on(scene: &Scene, w: f64, (x, y): (f64, f64)) -> Window {
    let things = || {
        let words = scene.words.iter().map(|words| words.area);
        (scene.heads.iter().copied())
            .chain(scene.bubble)
            .chain(words)
    };
    Window {
        w,
        x: holds(x, w, things().map(|thing| (thing.left, thing.right))),
        y: holds(y, w, things().map(|thing| (thing.top, thing.bottom))),
    }
}

/// A little closer all the time.
fn creep(scene: &Scene) -> Shot {
    let d = scene.seconds.max(0.2);
    let end = on(scene, (-crept(d)).exp(), (0.5, 0.5));
    creeping(Window::WHOLE, end, d)
}

/// From one window to a closer one, evenly, and then no closer.
fn creeping(from: Window, end: Window, d: f64) -> Shot {
    let much = (from.w / end.w).ln();
    let takes = much / CREEP;
    if much > 1e-6 && takes < d - 0.5 {
        let keys = [key(0.0, from), key(takes, end), key(d, end)];
        Shot::new(ShotKind::Creep, &keys, 0.6)
    } else {
        Shot::new(ShotKind::Creep, &[key(0.0, from), key(d, end)], 0.0)
    }
}

/// The same picture as in the scene before: on from where that one ended, so
/// that the cut is not seen.
fn goes_on(before: &Shot, scene: &Scene) -> Shot {
    let d = scene.seconds.max(0.2);
    let from = before.at(before.seconds());
    // As near as it would have come by itself, or as it already is.
    let nearest = (1.15 * scene.most.max(1.2)).max(from.zoom());
    let much = crept(d).min((nearest / from.zoom()).ln()).max(0.0);
    let shot = creeping(from, nearer(from, much), d);
    if before.is_loose() {
        shot.loose()
    } else {
        shot
    }
}

/// A tall picture in a wide film, from its foot to its head, or a wide one in a
/// tall film, from one side to whoever is on the other.
fn rise(scene: &Scene, rested: bool) -> Option<Shot> {
    let panel = scene.panel?;
    let (share, tall) = if panel.width < panel.height {
        (panel.width, true)
    } else {
        (panel.height, false)
    };
    let d = scene.seconds;
    let narrow = if rested { SQUARE_ONE } else { TALL_ONE };
    if share > narrow || d < LEAST_RISE {
        return None;
    }
    // It sets off soon, and is there with some of the scene to spare.
    let leaves = (0.13 * d).min(0.6);
    let there = (leaves + RISING).min(d - (0.24 * d).max(0.4));
    let zoom = (1.0 / share)
        .min(if share < 0.40 { TALLEST } else { TALL })
        .min(1.0 + RISES * (there - leaves))
        .min(scene.most);
    if zoom < 1.12 {
        return None;
    }
    let w = 1.0 / zoom;
    let main = scene.heads.first().map(Area::middle);
    // A tall picture ends at its top, which is where nearly all of them have the
    // head, and at its foot when that is lower down. A wide one ends on the side
    // that whoever it is about is on.
    let ends_far = if tall {
        main.is_some_and(|(_, y)| y > 0.60)
    } else {
        main.is_none_or(|(x, _)| x > 0.5)
    };
    // The edge it is at stays on the edge of the frame as it comes closer.
    let at = |far: bool, much: f64| {
        let w = w * (-much).exp();
        let along = if far { 1.0 - w / 2.0 } else { w / 2.0 };
        let (x, y) = if tall { (0.5, along) } else { (along, 0.5) };
        Window { w, x, y }
    };
    let way = CREEP_ON_THE_WAY * there;
    let keys = [
        key(0.0, at(!ends_far, 0.0)),
        key(leaves, at(!ends_far, CREEP_ON_THE_WAY * leaves)),
        key(there, at(ends_far, way)),
        key(d, at(ends_far, way + crept(d - there))),
    ];
    let soft = (0.9 * leaves).min(0.9 * (there - leaves));
    let shot = Shot::new(ShotKind::Tilt, &keys, soft.min(0.8));
    Some(main.map_or(shot, |main| shot.of(main)))
}

/// Into a small picture laid over a drawing, quickly, as something new is said.
fn inset(scene: &Scene) -> Option<Shot> {
    let (aside, most) = scene.aside?;
    let d = scene.seconds;
    if d < LEAST_INSET {
        return None;
    }
    let there = direct::on_an_inset(&aside, most, &scene.heads, scene.panel);
    let near = |(at, cost): &(f64, f64)| (at - 0.5).abs() + 0.12 * cost.min(3.0);
    let begins = (shot::partings(scene.text).into_iter())
        .filter(|(at, _)| (0.3..=0.7).contains(at))
        .min_by(|a, b| near(a).total_cmp(&near(b)))
        .map_or(0.5, |(at, _)| at);
    let leaves = (begins * d + QUICKLY / 2.0).clamp(1.0, d - QUICK - IN_THE_INSET);
    let arrives = leaves + QUICK;
    let whole = |t: f64| Window::WHOLE.closer(crept(t).exp());
    let keys = [
        key(0.0, Window::WHOLE),
        key(leaves, whole(leaves)),
        key(arrives, there),
        key(d, direct::crept_into(&aside, there, d - arrives)),
    ];
    Some(Shot::new(ShotKind::Inset, &keys, QUICKLY).of(aside.middle()))
}

/// Through the panels of a page, with a quick slide from each to the next.
fn page(scene: &Scene) -> Option<Shot> {
    let d = scene.seconds;
    #[allow(clippy::cast_precision_loss)]
    let fits =
        |parts: &&Vec<Area>| (2..=6).contains(&parts.len()) && parts.len() as f64 * LEAST <= d;
    let partings = shot::partings(scene.text);
    let others: Vec<Area> = (scene.bubble.into_iter())
        .chain(scene.words.iter().map(|words| words.area))
        .collect();
    let tour = Tour {
        parts: &scene.page,
        heads: &scene.heads,
        others: &others,
        words: &scene.words,
        panel: scene.panel,
        most: scene.most,
        seconds: d,
        partings: &partings,
    };
    scene.page.iter().filter(fits).find_map(|parts| {
        let row = parts.windows(2).all(|two| beside(&two[0], &two[1]));
        let (places, takes, free) = if row {
            let (places, free) = along_a_row(scene, parts.len());
            (places, QUICK, free)
        } else {
            let on = |part: &Area| tour.on(part);
            (parts.iter().map(on).collect(), FURTHER, false)
        };
        let meets = tour.meets(parts, &vec![takes; parts.len() - 1])?;
        let mut keys: Vec<Key> = Vec::with_capacity(2 * parts.len());
        let mut from = 0.0;
        for (at, place) in places.iter().enumerate() {
            // Side by side it is one picture coming closer; gone into one by one,
            // each comes closer from where it is shown whole.
            let since = if row { 0.0 } else { from };
            // It begins as the next is said, and is there soon after.
            let leaves = meets.get(at).map_or(d, |next| next + QUICKLY / 2.0);
            keys.push(key(from, nearer(*place, crept(from - since))));
            keys.push(key(leaves, nearer(*place, crept(leaves - since))));
            from = leaves + takes;
        }
        let in_order = keys.windows(2).all(|two| two[0].t < two[1].t);
        let looks: Vec<usize> = (0..keys.len()).map(|key| key / 2 + 1).collect();
        let shot = in_order.then(|| {
            Shot::new(ShotKind::Page, &keys, QUICKLY)
                .of(parts[parts.len() - 1].middle())
                .through(parts.len(), &looks)
        })?;
        Some(if free { shot.loose() } else { shot })
    })
}

/// Whether one panel is to the right of another, or the left: beside it.
fn beside(a: &Area, b: &Area) -> bool {
    let shared = |from: f64, to: f64, other_from: f64, other_to: f64| {
        let both = to.min(other_to) - from.max(other_from);
        both / (to - from).min(other_to - other_from).max(1e-6)
    };
    shared(a.top, a.bottom, b.top, b.bottom) > 0.6 && shared(a.left, a.right, b.left, b.right) < 0.3
}

/// Where a page of `many` panels side by side is for each of them, and whether
/// that is past the edges of the canvas.
///
/// It stays one picture, whole or nearly, and only goes across: what is next to
/// the panel that is told is part of the joke. One that fills the frame is shown
/// a little closer, to have somewhere to go; one with a background beside it goes
/// over that.
fn along_a_row(scene: &Scene, many: usize) -> (Vec<Window>, bool) {
    let free = scene.panel.is_some_and(|panel| panel.width < 0.9);
    let w = if free { 1.0 } else { 1.0 / PAGE_CLOSER };
    let y = if free {
        0.5
    } else {
        on(scene, w, (0.5, 0.5)).y
    };
    let half = ACROSS * w / 2.0;
    #[allow(clippy::cast_precision_loss)]
    let place = |at: usize| Window {
        w,
        x: 0.5 + half * (2.0 * at as f64 / (many - 1) as f64 - 1.0),
        y,
    };
    ((0..many).map(place).collect(), free)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geometry::Panel;
    use crate::look::SceneEnergy;

    const QUIET: &str = "The old man looked at the river, and then he picked up his hat.";
    const FRAME: f64 = 1.0 / 30.0;

    fn area(left: f64, top: f64, right: f64, bottom: f64) -> Area {
        Area {
            left,
            top,
            right,
            bottom,
        }
    }

    fn scene(text: &str, seconds: f64) -> Scene<'_> {
        Scene {
            text,
            seconds,
            energy: SceneEnergy::Normal,
            heads: Vec::new(),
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
            seed: 7,
        }
    }

    /// A tall picture in a wide film, `width` of the frame across.
    fn upright(width: f64, seconds: f64) -> Scene<'static> {
        Scene {
            panel: Some(Panel { width, height: 1.0 }),
            ..scene(QUIET, seconds)
        }
    }

    fn tell_one(scene: Scene) -> Told {
        let mut told = tell(&[scene], &[false], true);
        told.remove(0)
    }

    /// Numbers from 0 to 1 that are always the same.
    struct Lots(u64);

    impl Lots {
        fn next(&mut self) -> f64 {
            self.0 += 1;
            lot(&[b"story-test", &self.0.to_le_bytes()])
        }
    }

    /// A film of every kind of picture and line there is a rule for, and whether
    /// each has the picture of the one before it.
    fn film(scenes: u64, salt: u64) -> (Vec<Scene<'static>>, Vec<bool>) {
        const LINES: [&str; 12] = [
            QUIET,
            "\"You came back.\" She put the lamp down. \"I had stopped counting the days.\"",
            "No.",
            "He opened the box, and it was empty.",
            "He thought about the harbour, the long road down to it and the boat that was not his.",
            "\"Stop!\" The oars came up.",
            "The boiler exploded.",
            "Meanwhile, the ferry had reached the island.",
            "Three weeks later, the ice was gone and the boats went out.",
            "Later, she counted the coins on the kitchen table.",
            "Everyone froze.",
            "She screamed and let go of the rope.",
        ];
        let mut lots = Lots(salt * 100_000);
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let mut one = |k: u64| {
            let line = LINES[(lots.next() * 12.0) as usize];
            let mut made = Scene {
                seed: salt * 1009 + k,
                ..scene(line, shot::estimated_seconds(Some(line)))
            };
            let (x, y) = (0.2 + 0.6 * lots.next(), 0.15 + 0.5 * lots.next());
            if lots.next() < 0.7 {
                made.heads
                    .push(area(x - 0.07, y - 0.12, x + 0.07, y + 0.12));
            }
            match (lots.next() * 6.0) as usize {
                0 => {
                    let width = 0.25 + 0.6 * lots.next();
                    made.panel = Some(Panel { width, height: 1.0 });
                    made.heads.clear();
                }
                1 => {
                    made.page = vec![vec![
                        area(0.02, 0.05, 0.48, 0.95),
                        area(0.52, 0.05, 0.98, 0.95),
                    ]];
                }
                2 => made.aside = Some((area(0.62, 0.55, 0.95, 0.92), 3.0)),
                _ => {}
            }
            made
        };
        let film: Vec<Scene> = (0..scenes).map(&mut one).collect();
        let same = (0..scenes).map(|k| k > 0 && k % 11 == 0).collect();
        (film, same)
    }

    /// Most of the film is this: closer by 1.5% in a second from all of it, and
    /// never out again. A minute of one picture does not end inside it.
    #[test]
    fn a_picture_comes_slowly_closer_and_nothing_else() {
        let shot = tell_one(scene(QUIET, 4.0)).shot;
        assert_eq!(shot.kind, ShotKind::Creep);
        assert!((shot.at(0.0).zoom() - 1.0).abs() < 1e-9);
        assert!((shot.at(4.0).zoom() - (0.06_f64).exp()).abs() < 1e-6);
        let each: Vec<f64> = (0..120).map(|f| shot.at(f64::from(f) * FRAME).w).collect();
        assert!(each.windows(2).all(|two| two[1] < two[0]));
        let long = tell_one(scene(QUIET, 60.0)).shot;
        let ends = long.at(60.0).zoom();
        assert!((ends - CREPT.exp()).abs() < 1e-6, "{ends}");
        assert!((long.at(30.0).zoom() - ends).abs() < 1e-6, "it had stopped");
    }

    /// Whoever is at the edge of the picture keeps all of their head.
    #[test]
    fn coming_closer_cuts_nobodys_head_off() {
        let head = area(0.84, 0.02, 0.99, 0.3);
        let shot = tell_one(Scene {
            heads: vec![head],
            ..scene(QUIET, 12.0)
        })
        .shot;
        let end = shot.at(12.0);
        assert!(end.zoom() > 1.15);
        assert!(end.shows(&head) > 0.98, "{end:?}");
    }

    /// The same picture for two scenes is one picture: the cut is not seen, and
    /// nothing goes across to itself.
    #[test]
    fn the_same_picture_goes_on_from_where_it_was() {
        let line = "Meanwhile, the ferry had reached the island.";
        for first in [scene(QUIET, 4.0), upright(0.3, 6.0)] {
            let again = Scene {
                text: line,
                ..first.clone()
            };
            // Far enough from the film's first frame, which is a beat itself.
            let mut film = vec![scene(QUIET, 4.0); PLACES_APART];
            film.extend([first.clone(), first, again]);
            let mut same = vec![false; film.len()];
            let last = film.len() - 1;
            same[last - 1..].fill(true);
            let told = tell(&film, &same, true);
            for two in told[last - 2..].windows(2) {
                let (ends, begins) = (two[0].shot.at(two[0].shot.seconds()), two[1].shot.at(0.0));
                assert!(ends.apart(&begins) < 1e-9 && (ends.w - begins.w).abs() < 1e-9);
                let after = two[1].shot.at(two[1].shot.seconds());
                assert!(after.w <= begins.w + 1e-12, "and never out again");
            }
            assert_eq!(told[last].opens, None);
            // Another picture, and the same line does go across.
            same[last] = false;
            let told = tell(&film, &same, true);
            let opens = told[last].opens.map(|drawn| drawn.kind);
            assert_eq!(opens, Some(Transition::Glide));
        }
    }

    /// An upright picture in a wide film is shown from the foot up to the face,
    /// with time left to look at it; one whose face is low is shown downwards.
    #[test]
    fn a_tall_picture_is_shown_from_the_feet_up() {
        let shot = tell_one(upright(0.32, 5.0)).shot;
        assert_eq!(shot.kind, ShotKind::Tilt);
        let edges = |t: f64| {
            let seen = shot.at(t).area();
            (seen.top, seen.bottom)
        };
        assert!((edges(0.0).1 - 1.0).abs() < 1e-6, "it begins at the foot");
        assert!(
            edges(4.2).0.abs() < 1e-6,
            "and is at the top with time left"
        );
        assert!(shot.at(0.0).zoom() > 1.4);

        let low = Scene {
            heads: vec![area(0.42, 0.7, 0.58, 0.9)],
            ..upright(0.32, 5.0)
        };
        let shot = tell_one(low).shot;
        assert!((shot.at(5.0).area().bottom - 1.0).abs() < 1e-6);
        // Too short to go anywhere, or too nearly the film's shape: it creeps.
        for other in [upright(0.32, 1.2), upright(0.9, 5.0)] {
            assert_eq!(tell_one(other).shot.kind, ShotKind::Creep);
        }
    }

    /// In an upright film it is the wide picture that is gone over, to whoever
    /// it is about.
    #[test]
    fn a_wide_picture_in_a_tall_film_is_gone_over_sideways() {
        for (x, far) in [(0.2, false), (0.8, true)] {
            let wide = Scene {
                panel: Some(Panel {
                    width: 1.0,
                    height: 0.32,
                }),
                heads: vec![area(x - 0.05, 0.4, x + 0.05, 0.5)],
                ..scene(QUIET, 5.0)
            };
            let shot = tell_one(wide).shot;
            let (from, to) = (shot.at(0.0), shot.at(5.0));
            assert_eq!(to.x > from.x, far, "{from:?} {to:?}");
            assert!((to.y - 0.5).abs() < 1e-9);
        }
    }

    /// A film of square pictures does not go up every one of them.
    #[test]
    fn square_pictures_are_gone_over_now_and_then() {
        let film: Vec<Scene> = (0..12).map(|_| upright(0.5625, 4.0)).collect();
        let told = tell(&film, &[false; 12], true);
        let tilts: Vec<usize> = (0..12)
            .filter(|k| told[*k].shot.kind == ShotKind::Tilt)
            .collect();
        assert_eq!(tilts, [0, 4, 8]);
        // An upright one always is.
        let film: Vec<Scene> = (0..4).map(|_| upright(0.4, 4.0)).collect();
        let told = tell(&film, &[false; 4], true);
        assert!(told.iter().all(|told| told.shot.kind == ShotKind::Tilt));
    }

    /// Two panels beside each other are one picture that slides, as the second
    /// is told; one with a background slides over that, past its own edge.
    #[test]
    fn a_page_slides_from_panel_to_panel_as_the_next_is_told() {
        let line = "She put the lamp down on the sill. He was already at the door.";
        let page = |panel: Option<Panel>| Scene {
            page: vec![vec![
                area(0.1, 0.05, 0.48, 0.95),
                area(0.52, 0.05, 0.9, 0.95),
            ]],
            panel,
            ..scene(line, 5.0)
        };
        let told_at = shot::when_said(line, line.find("He was").expect("there")) * 5.0;
        for (scene, loose) in [
            (page(None), false),
            (
                page(Some(Panel {
                    width: 0.7,
                    height: 1.0,
                })),
                true,
            ),
        ] {
            let shot = tell_one(scene).shot;
            assert_eq!((shot.kind, shot.is_loose()), (ShotKind::Page, loose));
            let x = |t: f64| shot.at(t).x;
            let far = x(5.0) - x(0.0);
            assert!((0.12..=0.17).contains(&far), "{far}");
            // Still before, over in half a second, still after.
            let begins = (0..150)
                .map(|f| f64::from(f) * FRAME)
                .find(|t| x(*t) - x(0.0) > 0.02 * far)
                .expect("it goes");
            assert!((begins - told_at).abs() < 0.3, "{begins} for {told_at}");
            assert!(x(begins + 0.6) - x(0.0) > 0.97 * far);
        }
    }

    /// A page of rows is gone into panel by panel, every one of them whole.
    #[test]
    fn a_page_of_rows_is_gone_into() {
        let parts = vec![
            area(0.05, 0.03, 0.95, 0.31),
            area(0.05, 0.35, 0.95, 0.63),
            area(0.05, 0.67, 0.95, 0.97),
        ];
        let shot = tell_one(Scene {
            page: vec![parts.clone()],
            most: 3.0,
            ..scene(
                "She put the lamp down. He was at the door. Nobody said a word.",
                7.5,
            )
        })
        .shot;
        assert_eq!((shot.kind, shot.parts()), (ShotKind::Page, 3));
        for (part, t) in parts.iter().zip([0.2, 3.9, 7.4]) {
            assert!(shot.at(t).shows(part) > 0.9, "at {t}: {:?}", shot.at(t));
        }
        // Without the time for them it is one picture.
        let short = tell_one(Scene {
            page: vec![parts],
            ..scene(QUIET, 1.8)
        });
        assert_eq!(short.shot.kind, ShotKind::Creep);
    }

    /// A small picture on a drawing: the whole first, one quick push, and time
    /// to look at it.
    #[test]
    fn a_small_picture_is_gone_into_once() {
        let aside = area(0.62, 0.55, 0.95, 0.92);
        let shot = tell_one(Scene {
            aside: Some((aside, 3.0)),
            ..scene("She turned the key, and the drawer slid open.", 4.0)
        })
        .shot;
        assert_eq!(shot.kind, ShotKind::Inset);
        assert!(shot.at(0.8).zoom() < 1.05);
        let end = shot.at(4.0);
        assert!(end.zoom() > 1.5 && end.shows(&aside) > 0.99, "{end:?}");
        let near = |t: f64| (shot.at(t).w - end.w).abs() < 0.03;
        assert!(near(4.0 - IN_THE_INSET + QUICKLY));
    }

    /// What the whole camera rests on: an effect is rare, never near another,
    /// and the film is otherwise what it is without any.
    #[test]
    fn effects_are_few_and_far_apart_and_change_no_shot() {
        for salt in 1..=8 {
            let (film, same) = film(400, salt);
            let told = tell(&film, &same, true);
            let plain = tell(&film, &same, false);
            assert!(plain.iter().all(|t| t.opens.is_none() && t.beat.is_none()));
            assert!(plain.iter().all(|t| !t.closes));
            let shots = |told: &[Told]| told.iter().map(|t| t.shot).collect::<Vec<_>>();
            assert_eq!(shots(&told), shots(&plain));

            let every = |what: &dyn Fn(&Told) -> bool| -> Vec<usize> {
                (0..told.len()).filter(|k| what(&told[*k])).collect()
            };
            let least = |of: &[usize]| of.windows(2).map(|two| two[1] - two[0]).min();
            let any = every(&Effects::has_any);
            assert!(least(&any) >= Some(4), "{any:?}");
            assert!((10..=60).contains(&any.len()), "{} of 400", any.len());
            let jolts = every(&|t| t.beat.is_some_and(|beat| beat != Beat::OPENING));
            assert!(least(&jolts) >= Some(12), "{jolts:?}");
            let opens = |kind| move |t: &Told| t.opens.is_some_and(|d| d.kind == kind);
            let dips = every(&opens(Transition::Dawn));
            assert!(!dips.is_empty() && least(&dips).is_none_or(|by| by >= 40));
            // Black is gone into by the scene before, and only by that one.
            let closes = every(&|t| t.closes);
            assert_eq!(closes, dips.iter().map(|k| k - 1).collect::<Vec<_>>());
            for k in every(&opens(Transition::Glide)) {
                assert!(!same[k], "{k} goes across to itself");
            }
            assert_eq!(told[0].beat, Some(Beat::OPENING));
            assert_eq!(told, tell(&film, &same, true), "and it is always the same");
        }
    }

    /// People shout all the time and things seldom explode.
    #[test]
    fn what_goes_off_is_shown_and_a_shout_only_now_and_then() {
        let lines = |line: &'static str| -> Vec<Scene> {
            let quiet = |k: usize| scene(if k % 20 == 19 { line } else { QUIET }, 4.0);
            (0..200).map(quiet).collect()
        };
        let many = |line| {
            let told = tell(&lines(line), &[false; 200], true);
            told[1..].iter().filter(|told| told.beat.is_some()).count()
        };
        assert_eq!(many("The boiler exploded, and the roof came down."), 10);
        let shouts = many("\"Stop!\" The oars came up, and the boat went round.");
        assert!((2..=5).contains(&shouts), "{shouts} of 10");
    }

    /// What goes off soon after the film has begun is shown, though its first
    /// frame was a beat as well; and somebody who freezes at the end of a short
    /// line is frozen from its first frame.
    #[test]
    fn a_jolt_near_the_beginning_and_one_at_the_end_of_a_line_are_shown() {
        let film = |line: &'static str, at: usize| -> Option<(Jolt, f64)> {
            let line = |k: usize| if k == at { line } else { QUIET };
            let seconds = |k: usize| shot::estimated_seconds(Some(line(k)));
            let film: Vec<Scene> = (0..20).map(|k| scene(line(k), seconds(k))).collect();
            let told = tell(&film, &[false; 20], true);
            told[at].beat.map(|beat| (beat.jolt, beat.at))
        };
        let blast = film(
            "The boiler exploded, and the roof came down in the lane.",
            6,
        );
        assert_eq!(blast.map(|(jolt, _)| jolt), Some(Jolt::Flash));
        assert_eq!(film("The boiler exploded.", 2), None, "two scenes in");
        let froze = film("Everyone in the kitchen froze.", 14);
        assert_eq!(froze, Some((Jolt::Land, 0.0)));
        // In a long line it would come long before it is told.
        let late = "He walked along the river to the mill with his hat in his hand, and froze.";
        assert_eq!(film(late, 14), None);
    }

    /// Something to read is not shaken, and a picture on its way somewhere is
    /// not stopped.
    #[test]
    fn a_picture_to_be_read_does_not_jump() {
        let line = "The boiler exploded, and the roof came down.";
        let told =
            |second: Scene<'static>| tell(&[scene(QUIET, 4.0), second], &[false; 2], true)[1].beat;
        let far = vec![QUIET; JOLTS_APART];
        let mut film: Vec<Scene> = far.into_iter().map(|line| scene(line, 4.0)).collect();
        film.push(scene(line, 4.0));
        let same = vec![false; film.len()];
        assert!(tell(&film, &same, true)[JOLTS_APART].beat.is_some());
        film[JOLTS_APART].to_read = true;
        assert!(tell(&film, &same, true)[JOLTS_APART].beat.is_none());
        assert!(told(scene(line, 4.0)).is_none(), "too near the opening");
    }

    /// A jolt comes with the caption it is told in, and is let go when the scene
    /// turned out too short for it. In the middle of a scene the picture is there
    /// already, so it swells instead of dropping in.
    #[test]
    fn a_beat_is_on_the_caption_it_belongs_to() {
        let beat = Beat {
            jolt: Jolt::Flash,
            at: 2.0,
            because: "",
        };
        let at = |seconds: f64, captions: &[f64]| {
            beat.lasting(4.0, seconds, captions).map(|beat| beat.at)
        };
        assert_eq!(at(4.0, &[]), Some(2.0));
        assert_eq!(at(5.0, &[]), Some(2.5));
        assert_eq!(at(4.0, &[0.0, 1.8, 3.0]), Some(1.8));
        assert_eq!(at(4.0, &[0.0, 1.2, 3.0]), Some(2.0));
        assert_eq!(at(1.7, &[]), None);
        assert_eq!(at(4.0, &[1.7]), Some(1.7));
        let lands = |at: f64| {
            let beat = Beat {
                jolt: Jolt::Land,
                at,
                because: "",
            };
            beat.placed(4.0).map(|beat| (beat.jolt, beat.at))
        };
        assert_eq!(lands(0.2), Some((Jolt::Land, 0.0)));
        assert_eq!(lands(1.5), Some((Jolt::Bounce, 1.5)));
    }

    /// What a beat does to a picture is over within a second, begins and ends
    /// where the picture is anyway, and never shows its edge by shaking it.
    #[test]
    fn a_beat_is_over_soon_and_leaves_the_picture_where_it_was() {
        for jolt in [Jolt::Flash, Jolt::Land, Jolt::Bounce, Jolt::Shake] {
            for at in [0.0, 1.5] {
                let beat = Beat {
                    jolt,
                    at,
                    because: "",
                };
                let mut last = 1.0;
                for frame in 0..90 {
                    let t = f64::from(frame) * FRAME;
                    let pose = beat.pose(t);
                    let zoom = pose.map_or(1.0, |pose| pose.zoom);
                    assert!((0.79..=1.05).contains(&zoom), "{jolt:?} {zoom}");
                    if let Some(pose) = pose {
                        let spare = (pose.zoom - 1.0) / 2.0;
                        let (x, y) = pose.aside;
                        let most = x.abs().max(y.abs());
                        assert!(most <= spare.max(0.0) + 1e-9, "{jolt:?} at {t}");
                    }
                    let white = beat.white(t);
                    assert!((0.0..=0.9).contains(&white));
                    if t < at - 1e-9 || t > at + 0.95 {
                        assert!(pose.is_none() && white <= 0.0, "{jolt:?} at {t}");
                    }
                    if frame > 0 && (t - at).abs() > 0.2 {
                        assert!((zoom - last).abs() < 0.02, "{jolt:?} at {t}");
                    }
                    last = zoom;
                }
            }
        }
        let flash = Beat {
            jolt: Jolt::Flash,
            at: 0.0,
            because: "",
        };
        assert!(flash.white(0.0) > 0.85 && flash.white(5.0 / 30.0) <= 0.0);
    }

    /// Nothing is ever shown that is not the picture, but where a background is
    /// there to be shown.
    #[test]
    fn no_shot_leaves_the_canvas_unless_it_may() {
        for salt in 1..=4 {
            let (film, same) = film(300, salt);
            for (k, told) in tell(&film, &same, true).iter().enumerate() {
                if told.shot.is_loose() {
                    continue;
                }
                for step in 0..=40 {
                    let t = told.shot.seconds() * f64::from(step) / 40.0;
                    let seen = told.shot.at(t).area();
                    let inside = seen.left > -1e-9 && seen.top > -1e-9;
                    let inside = inside && seen.right < 1.0 + 1e-9 && seen.bottom < 1.0 + 1e-9;
                    assert!(inside, "scene {k} at {t}: {seen:?}");
                }
            }
        }
    }
}
