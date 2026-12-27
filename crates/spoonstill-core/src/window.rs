//! What the camera shows of a picture, and where to point it (D-254).
//!
//! A [`Window`] is the part of the canvas that fills the frame. Every move of
//! the Recap camera is a path from one to another, and this module says which
//! windows are worth stopping at: a face goes a little above the middle with
//! the rest of the picture on the side it is looking into, and nobody is cut
//! in half to put it there.
//!
//! Pure. Everything is a share of the canvas, 0 to 1, and because a window has
//! the frame's shape one number is both its width and its height.

use crate::lettering::Area;

/// A part of the canvas, the shape of the frame.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Window {
    /// How much of the canvas it shows, along either side: 1 is all of it.
    pub w: f64,
    /// Where its middle is, across.
    pub x: f64,
    /// Where its middle is, down.
    pub y: f64,
}

/// Where in the frame a face is put, down: a little above the middle, where a
/// portrait has it, and clear of the captions.
const EYE_LINE: f64 = 0.42;

/// How far toward the middle of the picture a window looks past what it is on,
/// in widths of the window: the room a face is given on its open side.
const LOOKING_ROOM: f64 = 0.10;

/// The least of a thing that has to show before it counts as in the frame, and
/// the most of it that may be missing before it counts as cut.
const SLIVER: f64 = 0.04;

impl Window {
    /// All of the canvas.
    pub const WHOLE: Window = Window {
        w: 1.0,
        x: 0.5,
        y: 0.5,
    };

    /// `zoom` times as close as the whole canvas, with its middle at a place, or
    /// as near to it as the canvas allows.
    #[must_use]
    pub fn close(zoom: f64, (x, y): (f64, f64)) -> Window {
        Window {
            w: 1.0 / zoom.max(1.0),
            x,
            y,
        }
        .inside()
    }

    /// How many times closer than the whole canvas it is.
    #[must_use]
    pub fn zoom(&self) -> f64 {
        1.0 / self.w
    }

    /// The nearest window that is all canvas.
    #[must_use]
    pub fn inside(self) -> Window {
        let w = self.w.clamp(0.05, 1.0);
        let half = w / 2.0;
        Window {
            w,
            x: self.x.clamp(half, 1.0 - half),
            y: self.y.clamp(half, 1.0 - half),
        }
    }

    /// The part of the canvas it shows.
    #[must_use]
    pub fn area(&self) -> Area {
        let half = self.w / 2.0;
        Area {
            left: self.x - half,
            top: self.y - half,
            right: self.x + half,
            bottom: self.y + half,
        }
    }

    /// The window `share` of the way from this one to another, with 0 this one
    /// and 1 the other; below 0 and above 1 it goes on the same way.
    ///
    /// It gets closer by the same *part* in every step, which is what looks
    /// even, and its middle keeps to that, so the place that the two windows
    /// have in common stays where it is on the screen while the rest grows.
    #[must_use]
    pub fn toward(&self, other: &Window, share: f64) -> Window {
        let ratio = other.w / self.w;
        let share = if (ratio - 1.0).abs() < 1e-4 {
            share
        } else {
            (1.0 - ratio.powf(share)) / (1.0 - ratio)
        };
        let between = |a: f64, b: f64| a + (b - a) * share;
        Window {
            w: between(self.w, other.w),
            x: between(self.x, other.x),
            y: between(self.y, other.y),
        }
    }

    /// A window as many times closer, on the same place.
    #[must_use]
    pub fn closer(&self, times: f64) -> Window {
        Window {
            w: self.w / times,
            ..*self
        }
        .inside()
    }

    /// How far it is to another window, in widths of the frame: what the eye
    /// has to follow.
    #[must_use]
    pub fn apart(&self, other: &Window) -> f64 {
        let w = f64::midpoint(self.w, other.w);
        f64::hypot(other.x - self.x, (other.y - self.y) * 0.5625) / w
    }

    /// How much of a thing it shows, 0 to 1.
    #[must_use]
    pub fn shows(&self, thing: &Area) -> f64 {
        let own = self.area();
        let along = |a: f64, b: f64, from: f64, to: f64| {
            ((b.min(to) - a.max(from)) / (b - a).max(1e-6)).clamp(0.0, 1.0)
        };
        along(thing.left, thing.right, own.left, own.right)
            * along(thing.top, thing.bottom, own.top, own.bottom)
    }

    /// How badly its edges cut what is in the picture: 0 when every thing is in
    /// it or out of it, 1 for each cut through the middle.
    #[must_use]
    pub fn cuts(&self, things: &[Area]) -> f64 {
        things
            .iter()
            .map(|thing| {
                let shown = self.shows(thing);
                if !(SLIVER..1.0 - SLIVER).contains(&shown) {
                    0.0
                } else {
                    2.0 * shown.min(1.0 - shown)
                }
            })
            .sum()
    }

    /// The same, and half as much for what a slightly closer window would cut:
    /// the camera goes on creeping in when it has arrived, and a balloon with
    /// its edge on the edge of the frame looks cut before it is.
    #[must_use]
    pub fn nearly_cuts(&self, things: &[Area]) -> f64 {
        f64::midpoint(self.cuts(things), self.closer(1.06).cuts(things))
    }

    /// How many people it shows without their heads: everybody whose head is
    /// just above its top edge, and who is then standing in it.
    #[must_use]
    pub fn beheads(&self, heads: &[Area]) -> f64 {
        let own = self.area();
        let headless = |head: &&Area| {
            let (x, _) = head.middle();
            let inside = x > own.left + 0.02 * self.w && x < own.right - 0.02 * self.w;
            let above = own.top - head.bottom;
            inside && above > -0.15 * head.height() && above < 3.0 * head.height()
        };
        #[allow(clippy::cast_precision_loss)]
        let people = heads.iter().filter(headless).count() as f64;
        people
    }

    /// The best window `zoom` times as close on a thing, among everybody's
    /// heads and what else is there.
    ///
    /// It starts from where a face belongs in a frame and looks a little to
    /// every side, and a little closer and wider, for one that cuts nobody; but
    /// never closer than `most`.
    #[must_use]
    pub fn on(thing: &Area, zoom: f64, most: f64, heads: &[Area], others: &[Area]) -> Window {
        let (x, y) = thing.middle();
        let zoom = zoom.min(most);
        let mut best = (f64::INFINITY, Window::WHOLE);
        for closer in [1.0, 0.92, 1.08, 0.85, 1.16] {
            let closer = f64::min(closer, most / zoom);
            let w = (1.0 / (zoom * closer).max(1.0)).min(1.0);
            // The open side is the one with more of the picture on it.
            let room = LOOKING_ROOM * (2.0 * (0.5 - x)).clamp(-1.0, 1.0);
            for across in [0.0, -0.07, 0.07, -0.14, 0.14, -0.22, 0.22] {
                for down in [0.0, -0.06, 0.06, -0.12, 0.12] {
                    let window = Window {
                        w,
                        x: x + (room + across) * w,
                        y: y + (0.5 - EYE_LINE + down) * w,
                    }
                    .inside();
                    // What it costs to be off the ideal, wherever the edges of
                    // the canvas have pushed it, and to cut somebody.
                    let (dx, dy) = ((window.x - x) / w - room, (window.y - y) / w);
                    let off = (dx / 0.20).powi(2) + ((dy - (0.5 - EYE_LINE)) / 0.18).powi(2);
                    let size = (4.0 * f64::ln(closer)).powi(2);
                    let lost = 1.0 - window.shows(thing);
                    let cut = 5.0 * (window.nearly_cuts(heads) + window.nearly_cuts(others));
                    let cost = off + size + cut + 1.5 * window.beheads(heads) + 9.0 * lost;
                    if cost < best.0 - 1e-9 {
                        best = (cost, window);
                    }
                }
            }
        }
        best.1
    }

    /// The closest window that has all of these in it with some room round
    /// them, and no closer than `most`. The whole canvas for none.
    #[must_use]
    pub fn holding(things: &[Area], most: f64) -> Window {
        let Some(all) = Area::around(things) else {
            return Window::WHOLE;
        };
        let (wide, high) = (all.right - all.left, all.bottom - all.top);
        let w = (wide / 0.80).max(high / 0.74).max(1.0 / most.max(1.0));
        let (x, y) = all.middle();
        Window { w, x, y }.inside()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn area(left: f64, top: f64, right: f64, bottom: f64) -> Area {
        Area {
            left,
            top,
            right,
            bottom,
        }
    }

    #[test]
    fn a_window_never_shows_more_than_there_is() {
        for (zoom, x, y) in [
            (1.0, 0.1, 0.9),
            (1.4, -3.0, 0.5),
            (2.0, 0.99, 0.01),
            (0.3, 0.5, 0.5),
        ] {
            let own = Window::close(zoom, (x, y)).area();
            for edge in [own.left, own.top] {
                assert!(edge >= -1e-12, "{own:?}");
            }
            for edge in [own.right, own.bottom] {
                assert!(edge <= 1.0 + 1e-12, "{own:?}");
            }
        }
    }

    /// Going closer to a place, the place stays put on the screen: every edge
    /// of the window comes in by the same share of its own way, at any moment.
    #[test]
    fn what_two_windows_have_in_common_stays_still_on_the_way() {
        let (a, b) = (Window::WHOLE, Window::close(1.7, (0.7, 0.35)));
        // The place that is at the same share of both windows' width.
        let fixed = |ax: f64, bx: f64| {
            let (al, bl) = (ax - a.w / 2.0, bx - b.w / 2.0);
            // al + s·a.w = bl + s·b.w
            let s = (bl - al) / (a.w - b.w);
            (al + s * a.w, s)
        };
        let (place, on_screen) = fixed(a.x, b.x);
        for k in 0..=20 {
            let now = a.toward(&b, f64::from(k) / 20.0);
            let seen = (place - (now.x - now.w / 2.0)) / now.w;
            assert!((seen - on_screen).abs() < 1e-9, "{k}: {seen} {on_screen}");
        }
        // And every step is the same part closer.
        let steps: Vec<f64> = (0..20)
            .map(|k| {
                let at = |k: i32| a.toward(&b, f64::from(k) / 20.0).w;
                at(k + 1) / at(k)
            })
            .collect();
        assert!(steps.iter().all(|s| (s - steps[0]).abs() < 1e-9));
    }

    #[test]
    fn a_face_is_put_above_the_middle_and_nobody_is_cut_for_it() {
        let (one, two) = (area(0.22, 0.20, 0.34, 0.42), area(0.62, 0.22, 0.74, 0.44));
        for zoom in [1.2, 1.4, 1.6, 1.9] {
            let window = Window::on(&one, zoom, 1.9, &[one, two], &[]);
            assert!(window.zoom() < 1.9 + 1e-9);
            assert!(window.shows(&one) > 0.999, "{zoom}: {window:?}");
            assert!(window.cuts(&[one, two]) < 1e-9, "{zoom}: {window:?}");
            let down = (one.middle().1 - window.area().top) / window.w;
            assert!((0.2..0.55).contains(&down), "{zoom}: {down}");
        }
    }

    /// A balloon that only just fits is one that is cut a moment later.
    #[test]
    fn a_balloon_is_given_room() {
        let face = area(0.30, 0.45, 0.42, 0.67);
        for (right, bottom) in [(0.62, 0.30), (0.74, 0.34), (0.58, 0.38)] {
            let balloon = area(0.36, 0.14, right, bottom);
            for zoom in [1.3, 1.5, 1.7, 1.9] {
                let window = Window::on(&face, zoom, 1.9, &[face], &[balloon]);
                let later = window.closer(1.04);
                let (now, then) = (window.shows(&balloon), later.shows(&balloon));
                let half = |shown: f64| (0.06..0.94).contains(&shown);
                assert!(!half(now) && !half(then), "{zoom}: {now} and {then}");
            }
        }
    }

    /// Somebody tall behind somebody lying down has no head in a close shot of
    /// them.
    #[test]
    fn a_body_without_its_head_is_noticed() {
        let (tall, lying) = (area(0.6, 0.1, 0.7, 0.3), area(0.45, 0.7, 0.55, 0.85));
        let low = Window::close(2.0, (0.55, 0.75));
        assert!((low.beheads(&[tall, lying]) - 1.0).abs() < 1e-9);
        assert!(Window::WHOLE.beheads(&[tall, lying]) < 1e-9);
        // Beside the frame, and far above it, they are nobody's body.
        let beside = area(0.02, 0.1, 0.1, 0.3);
        let far = area(0.6, 0.0, 0.62, 0.03);
        assert!(low.beheads(&[beside, far]) < 1e-9);
    }

    #[test]
    fn a_group_is_held_whole_and_no_closer_than_it_may_be() {
        let group = [area(0.1, 0.3, 0.2, 0.5), area(0.6, 0.25, 0.7, 0.45)];
        let window = Window::holding(&group, 1.5);
        assert!(group.iter().all(|one| window.shows(one) > 0.999));
        assert!((1.0..=1.5).contains(&window.zoom()));
        assert_eq!(Window::holding(&[], 2.0), Window::WHOLE);
        let small = [area(0.45, 0.45, 0.5, 0.5)];
        assert!((Window::holding(&small, 1.5).zoom() - 1.5).abs() < 1e-9);
    }
}
