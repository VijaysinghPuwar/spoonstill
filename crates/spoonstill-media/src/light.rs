//! The panel of a page that is being told is lit, and the others are not
//! (D-255).
//!
//! Drawn over a finished frame: whatever is outside the lit panel goes toward
//! black, along the panel's own edges, slanted ones too. Nothing in the picture
//! moves, changes colour or is covered by this.

use spoonstill_core::shot::Light;

/// What is left of the light on a panel that is not being told: enough to see
/// what it is, and not enough to look at it.
const LEFT: f32 = 0.45;

/// How wide the edge between light and dark is, as a share of the frame's
/// height: about as wide as a gutter.
const EDGE: f64 = 1.0 / 270.0;

/// Darken a `yuv420p` frame around the panels that `light` is on. `panels` are
/// their corners in the frame's pixels.
///
/// What is beside the page, a blurred copy of it larger than it is, is as dark
/// as a panel that is not being told, and stays so when the whole page is lit:
/// there are faces in it.
pub(crate) fn over(
    out: &mut [u8],
    (w, h): (usize, usize),
    panels: &[Vec<(f64, f64)>],
    light: Light,
) {
    #[allow(clippy::cast_possible_truncation)]
    let share = light.share as f32;
    // How bright a panel is, or with `None` one that is never gone to.
    let bright = |panel: Option<usize>| {
        let on = |look: usize| {
            if look == 0 || Some(look) == panel {
                1.0
            } else {
                LEFT
            }
        };
        on(light.from) + (on(light.to) - on(light.from)) * share
    };
    #[allow(clippy::cast_precision_loss)]
    let soft = EDGE * h as f64;
    let rest = bright(None);
    let mut lit: Vec<(Vec<[f32; 3]>, f32)> = Vec::with_capacity(3);
    lit.push((edges(&around(panels), soft, (w, h)), rest - LEFT));
    for look in [light.from, light.to] {
        let Some(corners) = look.checked_sub(1).and_then(|at| panels.get(at)) else {
            continue;
        };
        if lit.len() == 1 || light.from != light.to {
            lit.push((edges(corners, soft, (w, h)), bright(Some(look)) - rest));
        }
    }
    lit.retain(|(_, more)| *more > 0.0);
    let (luma, chroma) = out.split_at_mut(w * h);
    let mut kept = vec![0.0; w];
    for (y, row) in luma.chunks_exact_mut(w).enumerate() {
        #[allow(clippy::cast_precision_loss)]
        shares(&mut kept, (1.0, y as f32 + 0.5), &lit);
        darken(row, &kept, 16.0);
    }
    let half = w / 2;
    for plane in chroma.chunks_exact_mut(half * (h / 2)) {
        for (y, row) in plane.chunks_exact_mut(half).enumerate() {
            #[allow(clippy::cast_precision_loss)]
            shares(&mut kept[..half], (2.0, 2.0 * y as f32 + 1.0), &lit);
            darken(row, &kept[..half], 128.0);
        }
    }
}

/// The corners of the page its panels are all of. They are a frame's pixels,
/// and the page may be turned in it, so it is the hull of them.
fn around(panels: &[Vec<(f64, f64)>]) -> Vec<(f64, f64)> {
    let mut all: Vec<(f64, f64)> = panels.iter().flatten().copied().collect();
    all.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1)));
    all.dedup();
    let mut hull: Vec<(f64, f64)> = Vec::with_capacity(all.len() + 1);
    let turns = |a: (f64, f64), b: (f64, f64), c: (f64, f64)| {
        (b.0 - a.0) * (c.1 - a.1) - (b.1 - a.1) * (c.0 - a.0) > 0.0
    };
    let back = all.iter().rev().skip(1);
    let mut least = 1;
    for (at, point) in all.iter().chain(back).enumerate() {
        while hull.len() > least && !turns(hull[hull.len() - 2], hull[hull.len() - 1], *point) {
            hull.pop();
        }
        hull.push(*point);
        if at + 1 == all.len() {
            least = hull.len();
        }
    }
    hull.pop();
    hull
}

/// Each side of a panel as what says how far inside it a pixel is: `a·x + b·y +
/// c` is a half on the side itself, 1 a little inside and 0 a little outside. A
/// side that comes to the edge of the frame is moved out of it, or half of its
/// softness would be a dark line along that edge.
fn edges(corners: &[(f64, f64)], soft: f64, (w, h): (usize, usize)) -> Vec<[f32; 3]> {
    #[allow(clippy::cast_precision_loss)]
    let (w, h) = (w as f64, h as f64);
    // How far a side is from the edge of the frame that it runs along.
    let away = |from: (f64, f64), to: (f64, f64)| {
        [
            from.0.max(to.0),
            (w - from.0).max(w - to.0),
            from.1.max(to.1),
            (h - from.1).max(h - to.1),
        ]
        .into_iter()
        .fold(f64::INFINITY, f64::min)
        .max(0.0)
    };
    #[allow(clippy::cast_precision_loss)]
    let many = corners.len().max(1) as f64;
    let (x, y) = (corners.iter()).fold((0.0, 0.0), |sum, p| (sum.0 + p.0, sum.1 + p.1));
    let (x, y) = (x / many, y / many);
    (corners.iter().enumerate())
        .filter_map(|(at, from)| {
            let to = corners[(at + 1) % corners.len()];
            let (dx, dy) = (to.0 - from.0, to.1 - from.1);
            let long = (dx * dx + dy * dy).sqrt();
            if long < 1e-6 {
                return None;
            }
            let (mut a, mut b) = (-dy / long, dx / long);
            if a * (x - from.0) + b * (y - from.1) < 0.0 {
                (a, b) = (-a, -b);
            }
            let out = (soft - away(*from, to)).max(0.0) / 2.0;
            let c = out - (a * from.0 + b * from.1);
            #[allow(clippy::cast_possible_truncation)]
            Some([
                (a / soft) as f32,
                (b / soft) as f32,
                (c / soft + 0.5) as f32,
            ])
        })
        .collect()
}

/// How much of the light is left along one row of pixels, which are `step`
/// pixels of the frame apart and `y` down it.
fn shares(kept: &mut [f32], (step, y): (f32, f32), lit: &[(Vec<[f32; 3]>, f32)]) {
    let first = step / 2.0;
    kept.fill(LEFT);
    for (edges, more) in lit {
        for (x, kept) in kept.iter_mut().enumerate() {
            #[allow(clippy::cast_precision_loss)]
            let x = x as f32 * step + first;
            let mut inside = 1.0_f32;
            for [a, b, c] in edges {
                inside = inside.min(a * x + b * y + c);
            }
            *kept += more * inside.max(0.0);
        }
    }
}

/// Bring a row toward `black`, keeping a share of every pixel's distance to it.
fn darken(row: &mut [u8], kept: &[f32], black: f32) {
    for (px, kept) in row.iter_mut().zip(kept) {
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        {
            *px = (black + (f32::from(*px) - black) * kept + 0.5) as u8;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SIZE: (usize, usize) = (160, 90);

    fn frame() -> Vec<u8> {
        let (w, h) = SIZE;
        let mut frame = vec![200; w * h];
        frame.resize(w * h * 3 / 2, 160);
        frame
    }

    /// Two panels with a slanted side between them.
    fn panels() -> Vec<Vec<(f64, f64)>> {
        vec![
            vec![(20.0, 0.0), (90.0, 0.0), (70.0, 90.0), (20.0, 90.0)],
            vec![(90.0, 0.0), (140.0, 0.0), (140.0, 90.0), (70.0, 90.0)],
        ]
    }

    const fn light(from: usize, to: usize, share: f64) -> Light {
        Light { from, to, share }
    }

    fn lit(light: Light) -> Vec<u8> {
        let mut out = frame();
        over(&mut out, SIZE, &panels(), light);
        out
    }

    /// 200, and a colour of 160, on what is not being told.
    const DIM: (u8, u8) = (99, 142);

    /// The panel that is told is as it was, to its slanted edge; the other one
    /// and what is beside the page are darker, and their colours paler.
    #[test]
    fn only_the_panel_that_is_told_is_lit() {
        let (w, h) = SIZE;
        let out = lit(light(1, 1, 1.0));
        let at = |x: usize, y: usize| out[y * w + x];
        for (x, y) in [(25, 5), (84, 5), (25, 85), (67, 85)] {
            assert_eq!(at(x, y), 200, "{x},{y} is in it");
        }
        for (x, y) in [(5, 45), (94, 5), (76, 85), (120, 45), (150, 45)] {
            assert_eq!(at(x, y), DIM.0, "{x},{y} is not");
        }
        let blue = |x: usize, y: usize| out[w * h + y * w / 2 + x];
        assert_eq!((blue(20, 20), blue(60, 20)), (160, DIM.1));
    }

    /// From one panel to the next nothing is lit twice and nothing goes dark
    /// that is lit before and after; and what is beside the page stays as it is.
    #[test]
    fn the_light_goes_from_one_panel_to_the_next() {
        let (w, _) = SIZE;
        let of = |light| {
            let out = lit(light);
            (out[45 * w + 40], out[45 * w + 120], out[45 * w + 5])
        };
        let half = 149;
        assert_eq!(of(light(1, 2, 0.0)), (200, DIM.0, DIM.0));
        assert_eq!(of(light(1, 2, 0.5)), (half, half, DIM.0));
        assert_eq!(of(light(1, 2, 1.0)), (DIM.0, 200, DIM.0));
        // Out of the whole page, the panel it goes to never changes.
        assert_eq!(of(light(0, 1, 0.5)), (200, half, DIM.0));
        for all in [light(0, 0, 1.0), light(2, 0, 1.0)] {
            assert_eq!(of(all), (200, 200, DIM.0));
        }
    }

    /// A page that fills the frame, and is all lit, is not touched, to its last
    /// row; and a panel that is told is not dark along the frame's own edge. At
    /// the size of a film: in a small frame the edge is thinner than a pixel.
    #[test]
    fn nothing_is_dark_along_the_edge_of_the_frame() {
        let (w, h) = (1920, 1080);
        let left = [(0.0, 0.0), (960.0, 0.0), (960.0, 1080.0), (0.0, 1080.0)];
        let right = [
            (960.0, 0.0),
            (1920.0, 0.0),
            (1920.0, 1080.0),
            (960.0, 1080.0),
        ];
        for closer in [1.0, 1.001, 1.02, 1.1] {
            let near = |panel: &[(f64, f64)]| -> Vec<(f64, f64)> {
                let far = |at: f64, middle: f64| middle + closer * (at - middle);
                (panel.iter())
                    .map(|(x, y)| (far(*x, 960.0), far(*y, 540.0)))
                    .collect()
            };
            let panels = [near(&left), near(&right)];
            let mut out = vec![200; w * h * 3 / 2];
            over(&mut out, (w, h), &panels, light(0, 0, 1.0));
            assert!(out.iter().all(|px| *px == 200), "{closer}: all of it");
            over(&mut out, (w, h), &panels, light(1, 1, 1.0));
            for (y, row) in out[..w * h].chunks_exact(w).enumerate() {
                assert!(row[..950].iter().all(|px| *px == 200), "{closer}: {y}");
            }
        }
    }

    /// Where a page is not quite as large as the frame, what is beside it goes
    /// dark little by little.
    #[test]
    fn the_light_does_not_jump_where_a_side_comes_into_the_frame() {
        let (w, h) = (1920, 1080);
        let mut last = 200;
        for step in 0..=60 {
            let top = -2.0 + f64::from(step) / 10.0;
            let page = vec![(0.0, top), (1920.0, top), (1920.0, 1080.0), (0.0, 1080.0)];
            let mut out = vec![200; w * h * 3 / 2];
            over(&mut out, (w, h), &[page], light(0, 0, 1.0));
            assert!(
                last - out[960] <= 6 && out[960] <= last,
                "{top}: {last} to {}",
                out[960]
            );
            last = out[960];
        }
        assert_eq!(last, DIM.0);
    }

    /// The edge is where the panel's is, and no step.
    #[test]
    fn the_edge_of_the_light_is_soft_and_in_its_place() {
        let mut out = vec![200; 1920 * 1080 * 3 / 2];
        let left = vec![(0.0, 0.0), (960.0, 0.0), (960.0, 1080.0), (0.0, 1080.0)];
        over(&mut out, (1920, 1080), &[left], light(1, 1, 1.0));
        let row = &out[500 * 1920..][..1920];
        assert_eq!((row[957], row[962]), (200, DIM.0));
        assert!(row[957..=962].windows(2).all(|two| two[0] >= two[1]));
        assert!(row[957..=962].windows(2).all(|two| two[0] - two[1] < 40));
    }
}
