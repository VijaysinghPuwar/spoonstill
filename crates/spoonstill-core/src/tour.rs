//! How a comic page is filmed: panel by panel, as it is told (D-255).
//!
//! A page is several pictures, and a camera that treats it as one goes to the
//! middle of it, which is a gutter, or cuts a panel in half. So it goes from one
//! panel to the next, in the order they are read in ([`crate::panels`]), and the
//! ones that are not being told are darker while it is there.
//!
//! - **It is there as the next thing is said**: at the start of a sentence or a
//!   phrase near where the panel before has had its share of the line, and a
//!   panel with a lot to read in it has a larger share. It sets off over the last
//!   words of the one before, as an editor does, so that nobody hears about
//!   something they are still on the way to. The line is told in
//!   the order the panels are read in, and which word names which panel nobody
//!   knows; over 44 lines and pages it was not made on, this has the panel that
//!   is told lit for 86% of the time.
//! - **It may begin with the whole page**, when the first panel has time to
//!   spare. It does not end with it: that would take the light off the last panel
//!   while it is told.
//! - **A panel is shown whole.** It is only gone into, a little, when everybody's
//!   head and everything written in it stays in the frame.
//! - **Along a row and down a column it slides; from the end of one row to the
//!   start of the next it cuts.** A slide from corner to corner passes over
//!   panels that are not next, and there is nothing to follow in it.
//! - **A line too short for every panel** gets the rows, or the page: what is
//!   shown for less than a second is not seen.
//!
//! Pure.

use crate::geometry::Panel;
use crate::lettering::{Area, Words};
use crate::shot::{Key, Shot, ShotKind};
use crate::window::Window;

/// A page, and what else is known of its scene. Places are shares of the canvas.
pub(crate) struct Tour<'a> {
    /// Its panels in the order they are read, and then the same page in fewer,
    /// larger parts.
    pub(crate) parts: &'a [Vec<Area>],
    pub(crate) heads: &'a [Area],
    /// What else is not to be cut by the edge of the frame.
    pub(crate) others: &'a [Area],
    pub(crate) words: &'a [Words],
    /// Where the page is on the canvas, when it does not fill it.
    pub(crate) panel: Option<Panel>,
    /// The closest the picture can be shown before it goes soft.
    pub(crate) most: f64,
    /// How long the scene will be, and where its line could be parted
    /// ([`crate::shot::partings`]), as shares of it.
    pub(crate) seconds: f64,
    pub(crate) partings: &'a [(f64, f64)],
}

/// The least a part of a page is looked at, on the way to it and in it, and
/// without the way.
const LEAST: f64 = 1.1;
const LEAST_THERE: f64 = 0.5;

/// How far the camera slides in a second from one panel to the next, in frames,
/// and how much closer it goes, as the logarithm of the zoom; and the least a
/// slide takes, however short.
const SLIDE: f64 = 0.55;
const CLOSER: f64 = 0.60;
const LEAST_SLIDE: f64 = 0.60;

/// The most of a scene that is spent on the way: beyond it, the longest ways
/// are cuts.
const ON_THE_WAY: f64 = 0.38;

/// How much where a line is parted counts beside how even the panels' shares of
/// it are, and the most a parting costs. Tuned on 21 lines and pages.
const PARTED: f64 = 0.4;
const MOST_PARTED: f64 = 3.0;

/// How long the whole page is there first.
const ALL_OF_IT: f64 = 1.1;

/// How much of the frame a whole panel fills, across and down.
const FILLS: (f64, f64) = (0.97, 0.84);
/// Where captions are, down the frame. The foot of a panel is over them or
/// under them: a gutter through a caption is a line through its words.
const CAPTIONS: (f64, f64) = (0.785, 0.955);
/// How much wider the picture may get for that.
const WIDER: f64 = 1.12;
/// How much of a panel's height still shows when it is gone into.
const INTO: f64 = 0.78;

/// How little closer it gets in a second in a panel, and in all.
const CREEP: f64 = 0.010;
const CREPT: f64 = 0.05;

/// How soft a change of pace is: a slide to the next panel is a short one.
const SOFT: f64 = 0.55;

/// The most parts one shot goes to: two places each, and the whole page.
const MOST_PARTS: usize = 6;

/// A tour of a page, which way of doing it, and how well it suits.
pub(crate) struct Way {
    pub(crate) shot: Shot,
    pub(crate) how: u8,
    pub(crate) suits: f64,
}

impl Tour<'_> {
    /// Every way there is time for of going through the page: through all of its
    /// panels, or, when what is between them takes too long, through the rows.
    pub(crate) fn ways(&self) -> Vec<Way> {
        let fits = |parts: &&Vec<Area>| {
            #[allow(clippy::cast_precision_loss)]
            let needs = parts.len() as f64 * LEAST;
            (2..=MOST_PARTS).contains(&parts.len()) && needs <= self.seconds
        };
        let through = |parts: &Vec<Area>| -> Vec<Way> {
            [(false, 0, 3.0), (true, 1, 3.4)]
                .into_iter()
                .filter_map(|(all_first, how, suits)| {
                    let shot = self.through(parts, all_first)?;
                    Some(Way { shot, how, suits })
                })
                .collect()
        };
        (self.parts.iter().filter(fits).map(through))
            .find(|ways| !ways.is_empty())
            .unwrap_or_default()
    }

    /// The shot through these parts, or `None` when there is no time for it.
    fn through(&self, parts: &[Area], all_first: bool) -> Option<Shot> {
        let there: Vec<Window> = parts.iter().map(|part| self.on(part)).collect();
        let ways = self.ways_between(parts, &there);
        let meets = self.meets(parts, &ways)?;

        let mut keys: Vec<(Key, usize)> = Vec::new();
        let mut put = |t: f64, at: Window, look: usize| keys.push((Key { t, at }, look));
        let mut from = 0.0;
        if all_first {
            from = ALL_OF_IT + slide(&Window::WHOLE, &there[0]);
            if meets[0] - ways[0] < from + LEAST {
                return None;
            }
            put(0.0, Window::WHOLE, 0);
            put(ALL_OF_IT, crept(Window::WHOLE, ALL_OF_IT), 0);
        }
        for (at, window) in there.iter().enumerate() {
            let next = meets.get(at).copied().unwrap_or(self.seconds);
            let leave = next - ways.get(at).copied().unwrap_or(0.0);
            put(from, *window, at + 1);
            put(leave, crept(*window, leave - from), at + 1);
            from = next;
        }
        let (keys, looks): (Vec<Key>, Vec<usize>) = keys.into_iter().unzip();
        let about = parts.last()?.middle();
        Some(
            Shot::new(ShotKind::Page, &keys, SOFT)
                .of(about)
                .through(parts.len(), &looks),
        )
    }

    /// How long the way from each part to the next is: nothing for a cut.
    fn ways_between(&self, parts: &[Area], there: &[Window]) -> Vec<f64> {
        let mut ways: Vec<f64> = (parts.windows(2).zip(there.windows(2)))
            .map(|(parts, there)| {
                if in_line(&parts[0], &parts[1]) || !may_cut(&there[0], &there[1]) {
                    slide(&there[0], &there[1])
                } else {
                    0.0
                }
            })
            .collect();
        while ways.iter().sum::<f64>() > ON_THE_WAY * self.seconds {
            let longest = (0..ways.len())
                .filter(|at| ways[*at] > 0.0 && may_cut(&there[*at], &there[at + 1]))
                .max_by(|a, b| ways[*a].total_cmp(&ways[*b]));
            let Some(longest) = longest else {
                let quicker = ON_THE_WAY * self.seconds / ways.iter().sum::<f64>();
                for way in &mut ways {
                    *way = (*way * quicker).max(0.6 * LEAST_SLIDE).min(*way);
                }
                break;
            };
            ways[longest] = 0.0;
        }
        ways
    }

    /// When the camera is at every part but the first, which is when what is told
    /// of it begins; `None` when there is no time to have seen them all.
    pub(crate) fn meets(&self, parts: &[Area], ways: &[f64]) -> Option<Vec<f64>> {
        let many = parts.len();
        let needs = |at: usize| {
            let way = ways.get(at).copied().unwrap_or(0.0);
            (way + LEAST_THERE).max(0.8 * LEAST) / self.seconds
        };
        let much: Vec<f64> = parts.iter().map(|part| self.much(part)).collect();
        let all: f64 = much.iter().sum();
        // A line that is parted nowhere, or not where there is time for it, is
        // parted anywhere.
        let anywhere = (1..40).map(|at| (f64::from(at) / 40.0, MOST_PARTED));
        let mut places: Vec<(f64, f64)> = self.partings.iter().copied().chain(anywhere).collect();
        places.push((1.0, 0.0));
        places.sort_by(|a, b| a.0.total_cmp(&b.0));

        // The best way to be done with each part at each place: what it costs,
        // and where the part before was done with.
        #[allow(clippy::cast_precision_loss)]
        let uneven = |at: usize, share: f64| many as f64 * (share - much[at] / all).powi(2);
        let mut best: Vec<Vec<Option<(f64, usize)>>> = Vec::with_capacity(many);
        for part in 0..many {
            let left = |place: &(f64, f64)| {
                let parted = PARTED * place.1.min(MOST_PARTED);
                let after = |from: f64| {
                    let share = place.0 - from;
                    (share >= needs(part) - 1e-9).then(|| parted + uneven(part, share))
                };
                let Some(before) = part.checked_sub(1) else {
                    return after(0.0).map(|costs| (costs, 0));
                };
                (best[before].iter().zip(&places).enumerate())
                    .filter_map(|(at, (so_far, from))| Some(((*so_far)?.0 + after(from.0)?, at)))
                    .min_by(|a, b| a.0.total_cmp(&b.0))
            };
            let row = places.iter().map(left).collect();
            best.push(row);
        }
        let mut meets = Vec::with_capacity(many - 1);
        let mut at = places.len() - 1;
        for part in (1..many).rev() {
            at = best[part][at]?.1;
            meets.push(places[at].0 * self.seconds);
        }
        best[0][at]?;
        meets.reverse();
        Some(meets)
    }

    /// How much time a part is worth beside the others: more with something to
    /// read in it.
    fn much(&self, part: &Area) -> f64 {
        let letters: usize = (self.words.iter())
            .filter(|words| is_in(&words.area, part))
            .map(|words| words.letters)
            .sum();
        #[allow(clippy::cast_precision_loss)]
        let letters = letters as f64;
        1.0 + 0.6 * (letters / 40.0).min(1.0)
    }

    /// The window on a part: all of it, or closer when nobody's head and nothing
    /// written in it is cut by that or gets under the captions.
    pub(crate) fn on(&self, part: &Area) -> Window {
        let (wide, high) = (part.right - part.left, part.height());
        let (x, y) = part.middle();
        let least = 1.0 / self.most.max(1.0);
        let all = (wide / FILLS.0).max(high / FILLS.1).clamp(least, 1.0);
        let window = |w: f64, y: f64| {
            let window = clear_of_the_blur(Window { w, x, y }.inside(), self.panel);
            self.clear_of_the_captions(window, part)
        };
        let whole = window(all, y);
        let within: Vec<Area> = (self.heads.iter().chain(self.others))
            .filter(|thing| is_in(thing, part))
            .copied()
            .collect();
        // With nobody seen in it, nobody knows what would be cut.
        let Some(matters) = Area::around(&within) else {
            return whole;
        };
        let near = (wide / FILLS.0).max(INTO * high).max(least);
        for step in 0..6 {
            let w = near + (all - near) * f64::from(step) / 6.0;
            if w >= all {
                break;
            }
            let (above, below) = (part.top + w / 2.0, part.bottom - w / 2.0);
            // Faces a little above the middle, as everywhere.
            let y = (matters.middle().1 + 0.06 * w).clamp(above.min(below), below.max(above));
            let window = window(w, y);
            let after = window.closer(CREPT.exp());
            if within.iter().all(|thing| after.shows(thing) > 0.995)
                && self.can_be_read(&window, part)
                && self.can_be_read(&after, part)
            {
                return window;
            }
        }
        whole
    }
}

impl Tour<'_> {
    /// Whether nothing written in a part is where captions are.
    fn can_be_read(&self, window: &Window, part: &Area) -> bool {
        let down = |y: f64| (y - window.y) / window.w + 0.5;
        let (over, under) = CAPTIONS;
        (self.words.iter())
            .filter(|words| is_in(&words.area, part))
            .all(|words| down(words.area.bottom) <= over || down(words.area.top) >= under)
    }

    /// The same window with the foot of the part it is on over where captions
    /// are, all of it still in the frame; or under them, when that takes no
    /// more than going a little closer; or as it was, when neither can be.
    fn clear_of_the_captions(&self, window: Window, part: &Area) -> Window {
        let foot = |window: &Window| (part.bottom - window.y) / window.w + 0.5;
        let (over, under) = CAPTIONS;
        let clear = |window: &Window| !(over + 0.005..under - 0.005).contains(&foot(window));
        if clear(&window) {
            return window;
        }
        let with_its_foot_at = |at: f64, w: f64| {
            let y = part.bottom - (at - 0.5) * w;
            clear_of_the_blur(Window { w, y, ..window }.inside(), self.panel)
        };
        let whole = |window: &Window| {
            let head = (part.top - window.y) / window.w + 0.5;
            head > -0.005 && window.w >= (part.right - part.left)
        };
        let least = part.height() / (over - 0.02);
        let above = with_its_foot_at(over, window.w.max(least));
        let below = with_its_foot_at(under, window.w.min(part.height() / (under - 0.02)));
        (above.w <= WIDER * window.w && clear(&above) && whole(&above))
            .then_some(above)
            .or_else(|| (clear(&below) && whole(&below)).then_some(below))
            .unwrap_or(window)
    }
}

/// Whether the middle of a thing is in a part.
fn is_in(thing: &Area, part: &Area) -> bool {
    let (x, y) = thing.middle();
    (part.left..=part.right).contains(&x) && (part.top..=part.bottom).contains(&y)
}

/// Whether two panels are beside each other, or one over the other, so that a
/// slide from one to the other passes over nothing else.
fn in_line(a: &Area, b: &Area) -> bool {
    let shared = |from: f64, to: f64, other_from: f64, other_to: f64| {
        let both = to.min(other_to) - from.max(other_from);
        both / (to - from).min(other_to - other_from).max(1e-6)
    };
    shared(a.top, a.bottom, b.top, b.bottom) > 0.5 || shared(a.left, a.right, b.left, b.right) > 0.5
}

/// How long a slide from one window to another takes.
fn slide(from: &Window, to: &Window) -> f64 {
    let closer = (from.w / to.w).ln().abs();
    (from.apart(to) / SLIDE)
        .max(closer / CLOSER)
        .max(LEAST_SLIDE)
}

/// Whether two windows are different enough for a cut from one to the other not
/// to look like a slip.
fn may_cut(a: &Window, b: &Window) -> bool {
    a.apart(b) + (a.w / b.w).ln().abs() >= 0.35
}

fn crept(window: Window, seconds: f64) -> Window {
    window.closer((CREEP * seconds).min(CREPT).exp())
}

/// The same window with as little as can be of the blur beside a picture that
/// does not fill the canvas.
pub(crate) fn clear_of_the_blur(window: Window, panel: Option<Panel>) -> Window {
    let Some(panel) = panel else {
        return window;
    };
    let hold = |at: f64, share: f64| {
        let room = (share - window.w) / 2.0;
        if room <= 0.0 {
            0.5
        } else {
            at.clamp(0.5 - room, 0.5 + room)
        }
    };
    Window {
        x: hold(window.x, panel.width),
        y: hold(window.y, panel.height),
        ..window
    }
}
