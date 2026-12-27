//! The smaller pictures laid over a drawing in a comic (D-255): a close look at
//! a hand, somebody far away, what is being remembered.
//!
//! Pure, on the same grey picture as [`crate::panels`].

use crate::lettering::{Area, Grey};
use crate::panels::{Panel, Sides, Spot, centre, twice};

/// How white the frame of an inset is, at least; the least and the most of the
/// picture that it takes up; and how much of its outline is white, and has
/// something darker outside it.
const FRAME: u8 = 200;
const INSET: std::ops::RangeInclusive<f64> = 0.02..=0.45;
const OUTLINED: f64 = 0.93;
const SET_OFF: f64 = 0.75;

/// Of one that the camera goes to: how close to two edges of the picture it is,
/// for a corner is where one is laid; and how large, both ways.
const CORNER: f64 = 0.05;
const LOOKED_AT: std::ops::RangeInclusive<f64> = 0.18..=0.6;

/// The one of them that there is to go to: the only one, in a corner, and large
/// enough to be a picture of something. Of two or more nobody knows which is
/// meant, and rows of a list or cards on a table are no pictures at all.
///
/// Over 756 drawings this has 21 of the 51 with one laid over them, and four
/// others: three signs and a page of a calendar, that their lines are about.
#[must_use]
pub fn aside(insets: &[Area]) -> Option<Area> {
    let [only] = insets else {
        return None;
    };
    let large = |long: f64| LOOKED_AT.contains(&long);
    let corner =
        only.left.min(1.0 - only.right) <= CORNER && only.top.min(1.0 - only.bottom) <= CORNER;
    (corner && large(only.height()) && large(only.right - only.left)).then_some(*only)
}

/// The smaller pictures that are laid over a drawing: boxes, circles and other
/// shapes without a dent, in a white frame.
///
/// A sheet of paper held up or a lit screen may be one of these too, and that is
/// as it should be: none of them is to be cut through by the edge of the frame.
#[must_use]
pub fn insets(picture: Grey) -> Vec<Area> {
    let Grey {
        width,
        height,
        luma,
    } = picture;
    if width < 60 || height < 60 || luma.len() != width * height {
        return Vec::new();
    }
    let mut seen = vec![false; luma.len()];
    let mut found = Vec::new();
    let mut todo = Vec::new();
    #[allow(clippy::cast_precision_loss)]
    let (wide, high) = (width as f64, height as f64);
    for start in 0..luma.len() {
        if seen[start] || luma[start] < FRAME {
            continue;
        }
        // Everything white that hangs together with it: how far it goes in
        // every line is all that its outline needs.
        let mut reach: Vec<Option<(usize, usize)>> = vec![None; height];
        seen[start] = true;
        todo.push(start);
        while let Some(at) = todo.pop() {
            let (x, y) = (at % width, at / width);
            let (from, to) = reach[y].unwrap_or((x, x));
            reach[y] = Some((from.min(x), to.max(x)));
            for ny in y.saturating_sub(1)..=(y + 1).min(height - 1) {
                for nx in x.saturating_sub(1)..=(x + 1).min(width - 1) {
                    let next = ny * width + nx;
                    if !seen[next] && luma[next] >= FRAME {
                        seen[next] = true;
                        todo.push(next);
                    }
                }
            }
        }
        let ends = (reach.iter().enumerate()).filter_map(|(y, ends)| ends.map(|ends| (y, ends)));
        #[allow(clippy::cast_precision_loss)]
        let points: Vec<Spot> = ends
            .flat_map(|(y, (from, to))| [(from as f64, y as f64), (to as f64, y as f64)])
            .collect();
        let hull = hull(points);
        if hull.len() < 3 || !INSET.contains(&(twice(&hull) / 2.0 / (wide * high))) {
            continue;
        }
        if is_outlined(picture, &hull) {
            let sides: Vec<Spot> = (hull.iter()).map(|p| (p.0 / wide, p.1 / high)).collect();
            found.push(Panel::new(sides).area);
        }
    }
    found
}

/// Whether the outline of a shape is white all the way round, and what is
/// outside it is not.
fn is_outlined(picture: Grey, hull: &Sides) -> bool {
    let near = |x: f64, y: f64| {
        #[allow(clippy::cast_possible_truncation)]
        let (x, y) = ((x + 0.5) as i64, (y + 0.5) as i64);
        let of = |x: i64, y: i64| {
            let (x, y) = (usize::try_from(x).ok()?, usize::try_from(y).ok()?);
            (x < picture.width && y < picture.height).then(|| picture.luma[y * picture.width + x])
        };
        move |dx: i64, dy: i64| of(x + dx, y + dy)
    };
    let (mut looked, mut open) = (0_u32, 0_u32);
    let (mut white, mut dark) = (0_usize, 0_usize);
    let middle = centre(hull);
    for (at, a) in hull.iter().enumerate() {
        let b = hull[(at + 1) % hull.len()];
        let (dx, dy) = (b.0 - a.0, b.1 - a.1);
        let long = (dx * dx + dy * dy).sqrt().max(1e-9);
        // Out of it: away from its middle.
        let (mut nx, mut ny) = (-dy / long, dx / long);
        if (a.0 - middle.0) * nx + (a.1 - middle.1) * ny < 0.0 {
            (nx, ny) = (-nx, -ny);
        }
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        for step in 0..long as usize {
            #[allow(clippy::cast_precision_loss)]
            let along = (step as f64 + 0.5) / long;
            let (x, y) = (a.0 + dx * along, a.1 + dy * along);
            // Along the edge of the picture there is nothing outside it.
            if near(x + nx * 4.0, y + ny * 4.0)(0, 0).is_none() {
                open += 1;
                continue;
            }
            looked += 1;
            let here = near(x - nx, y - ny);
            white += usize::from(
                (-1..=1).any(|dx| (-1..=1).any(|dy| here(dx, dy).is_some_and(|v| v >= FRAME))),
            );
            let out = (2..=5).any(|far| {
                let far = f64::from(far);
                near(x + nx * far, y + ny * far)(0, 0).is_some_and(|v| v < FRAME - 25)
            });
            dark += usize::from(out);
        }
    }
    #[allow(clippy::cast_precision_loss)]
    let share = |n: usize| n as f64 / f64::from(looked.max(1));
    looked > open && share(white) >= OUTLINED && share(dark) >= SET_OFF
}

/// The corners of the smallest shape without a dent that holds the points.
fn hull(mut points: Vec<Spot>) -> Sides {
    points.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1)));
    points.dedup();
    if points.len() < 3 {
        return points;
    }
    let turns = |a: Spot, b: Spot, c: Spot| (b.0 - a.0) * (c.1 - a.1) - (b.1 - a.1) * (c.0 - a.0);
    let half = |points: &mut dyn Iterator<Item = Spot>| {
        let mut half: Sides = Vec::new();
        for point in points {
            while half.len() >= 2 && turns(half[half.len() - 2], half[half.len() - 1], point) <= 0.0
            {
                half.pop();
            }
            half.push(point);
        }
        half.pop();
        half
    };
    let mut all = half(&mut points.iter().copied());
    all.extend(half(&mut points.iter().rev().copied()));
    all
}

#[cfg(test)]
mod tests {
    use super::*;

    const WIDE: usize = 480;
    const HIGH: usize = 360;

    /// A grey drawing with whatever `paint` says painted over it.
    fn found(paint: impl Fn(usize, usize) -> Option<u8>) -> Vec<Area> {
        let shade = |x: usize, y: usize| 70 + u8::try_from((x / 5 + y / 7) % 60).unwrap_or(0);
        let luma: Vec<u8> = (0..WIDE * HIGH)
            .map(|at| (at % WIDE, at / WIDE))
            .map(|(x, y)| paint(x, y).unwrap_or_else(|| shade(x, y)))
            .collect();
        insets(Grey {
            width: WIDE,
            height: HIGH,
            luma: &luma,
        })
    }

    /// A white frame four pixels thick round one part of the drawing.
    fn framed(x: usize, y: usize) -> Option<u8> {
        let inside =
            |by: usize| (300 + by..440 - by).contains(&x) && (30 + by..150 - by).contains(&y);
        (inside(0) && !inside(4)).then_some(252)
    }

    #[test]
    fn a_picture_with_a_white_frame_is_one_laid_over_another() {
        let all = found(framed);
        let [only] = all[..] else {
            panic!("{all:?}");
        };
        let near = |a: f64, b: f64| (a - b).abs() < 0.01;
        assert!(near(only.left, 300.0 / 480.0) && near(only.right, 440.0 / 480.0));
        assert!(near(only.top, 30.0 / 360.0) && near(only.bottom, 150.0 / 360.0));
    }

    /// It is gone to when it is the only one, in a corner, and neither a stamp
    /// nor half of the drawing.
    #[test]
    fn one_in_a_corner_is_gone_to() {
        let at = |left: f64, top: f64, wide: f64, high: f64| Area {
            left,
            top,
            right: left + wide,
            bottom: top + high,
        };
        for (left, top) in [(0.0, 0.03), (0.68, 0.0), (0.04, 0.66), (0.7, 0.7)] {
            let one = at(left, top, 0.3, 0.3);
            assert_eq!(aside(&[one]), Some(one));
            assert_eq!(aside(&[one, at(0.4, 0.4, 0.2, 0.2)]), None, "one of two");
        }
        assert_eq!(aside(&[]), None);
        for other in [
            at(0.35, 0.0, 0.3, 0.3),
            at(0.0, 0.35, 0.3, 0.3),
            at(0.35, 0.35, 0.3, 0.3),
            at(0.0, 0.0, 0.3, 0.1),
            at(0.0, 0.0, 0.1, 0.3),
            at(0.0, 0.0, 0.7, 0.4),
        ] {
            assert_eq!(aside(&[other]), None, "{other:?}");
        }
    }

    /// A drawing with no frame in it has none: not one with something bright in
    /// it, and not one whose frame is open or is round the whole of it.
    #[test]
    fn something_bright_is_not_a_picture_laid_over_another() {
        assert!(found(|_, _| None).is_empty());
        assert!(found(|x, y| (x.abs_diff(200) + y.abs_diff(150) < 5).then_some(255)).is_empty());
        let open = |x: usize, y: usize| framed(x, y).filter(|_| x < 380 || y > 80);
        assert!(found(open).is_empty());
        let edge = |x: usize, y: usize| x.min(y).min(WIDE - 1 - x).min(HIGH - 1 - y) < 5;
        assert!(found(|x, y| edge(x, y).then_some(255)).is_empty());
        assert!(
            insets(Grey {
                width: 0,
                height: 0,
                luma: &[]
            })
            .is_empty()
        );
    }
}
