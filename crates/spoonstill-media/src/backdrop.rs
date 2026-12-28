//! What is behind a picture that does not fill the frame, for the Story camera
//! (D-259): the middle of the picture itself, large and out of focus.
//!
//! It stays where it is while the picture comes closer, goes across or drops
//! into place over it, which is what makes that be seen as the picture moving and
//! not the camera. So it is worked out once for a scene, and every frame of the
//! picture is laid over it.

use crate::draw::Canvas;

/// How many pixels the blur is worked out at along the frame's shorter side, and
/// how large it is in those: the blur of a picture 27 thousandths of a 16:9
/// frame's width out of focus, whatever size the film is.
const SMALL: f64 = 198.0;
const BLUR: f64 = 9.5;

/// In how many moments of an open shutter the picture's edge is looked at.
const MOMENTS: usize = 8;

/// The edges of a rectangle: left, top, right and bottom.
pub(crate) type Edges = [f64; 4];

/// The background of one scene.
#[derive(Debug)]
pub(crate) struct Backdrop {
    width: usize,
    height: usize,
    frame: Vec<u8>,
    /// Where the picture is on the canvas, in shares of it.
    picture: Edges,
}

impl Backdrop {
    /// The one behind the picture at `picture` on a canvas, for a frame of this
    /// size.
    pub(crate) fn behind(
        canvas: &Canvas,
        picture: Edges,
        (width, height): (usize, usize),
    ) -> Backdrop {
        #[allow(clippy::cast_precision_loss)]
        let (w, h) = (width as f64, height as f64);
        let scale = SMALL / w.min(h);
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let small = ((w * scale).round() as usize, (h * scale).round() as usize);
        let mut frame = Vec::with_capacity(width * height * 3 / 2);
        let sizes = [
            (width, height),
            (width / 2, height / 2),
            (width / 2, height / 2),
        ];
        for ((plane, across, down), size) in canvas.planes().into_iter().zip(sizes) {
            #[allow(clippy::cast_precision_loss)]
            let (pw, ph) = (across as f64, down as f64);
            let [left, top, right, bottom] = picture;
            // As much of its middle as has the shape of the frame.
            let (own_w, own_h) = ((right - left) * pw, (bottom - top) * ph);
            let each = (own_w / w).min(own_h / h);
            let (crop_w, crop_h) = (each * w, each * h);
            let (x, y) = ((left + right) / 2.0 * pw, (top + bottom) / 2.0 * ph);
            let part = [
                x - crop_w / 2.0,
                y - crop_h / 2.0,
                x + crop_w / 2.0,
                y + crop_h / 2.0,
            ];
            let mut seen = averaged(plane, (across, down), part, small);
            blur(&mut seen, small);
            enlarge(&seen, small, size, &mut frame);
        }
        Backdrop {
            width,
            height,
            frame,
            picture,
        }
    }

    /// Where the picture is on the canvas.
    pub(crate) fn picture(&self) -> Edges {
        self.picture
    }

    /// Lay it around the picture in a frame. `from` and `to` are where the
    /// picture's edges are, in pixels, as the shutter opens and as it closes: a
    /// pixel that the picture covers in part, or for part of that time, is that
    /// much picture.
    pub(crate) fn around(&self, frame: &mut [u8], from: Edges, to: Edges) {
        let across = covered(self.width, (from[0], from[2]), (to[0], to[2]));
        let down = covered(self.height, (from[1], from[3]), (to[1], to[3]));
        let all = |line: &[f32]| line.iter().all(|share| *share > 0.998);
        if all(&across) && all(&down) {
            return;
        }
        let (w, h) = (self.width, self.height);
        let (luma, chroma) = frame.split_at_mut(w * h);
        let (own_luma, own_chroma) = self.frame.split_at(w * h);
        lay(luma, own_luma, &across, &down);
        let (across, down) = (halved(&across), halved(&down));
        let quarter = chroma.len() / 2;
        let own = own_chroma.chunks_exact(quarter);
        for (plane, own) in chroma.chunks_exact_mut(quarter).zip(own) {
            lay(plane, own, &across, &down);
        }
    }
}

/// How much of each of `many` pixels in a line is between two edges that go from
/// one place to another.
fn covered(many: usize, from: (f64, f64), to: (f64, f64)) -> Vec<f32> {
    let mut shares = vec![0f32; many];
    #[allow(clippy::cast_precision_loss)]
    let each = 1.0 / MOMENTS as f64;
    for moment in 0..MOMENTS {
        #[allow(clippy::cast_precision_loss)]
        let when = (moment as f64 + 0.5) * each;
        let (start, end) = (
            from.0 + (to.0 - from.0) * when,
            from.1 + (to.1 - from.1) * when,
        );
        for (px, share) in shares.iter_mut().enumerate() {
            #[allow(clippy::cast_precision_loss)]
            let px = px as f64;
            let inside = end.min(px + 1.0) - start.max(px);
            #[allow(clippy::cast_possible_truncation)]
            {
                *share += (each * inside.max(0.0)) as f32;
            }
        }
    }
    shares
}

/// The same for pixels twice as wide.
fn halved(shares: &[f32]) -> Vec<f32> {
    let pairs = shares.as_chunks::<2>().0;
    pairs.iter().map(|[a, b]| (a + b) / 2.0).collect()
}

/// One plane: the background wherever the picture is not.
fn lay(plane: &mut [u8], own: &[u8], across: &[f32], down: &[f32]) {
    let wide = across.len();
    let rows = plane.chunks_exact_mut(wide).zip(own.chunks_exact(wide));
    for ((line, own), down) in rows.zip(down) {
        if *down <= 0.0 {
            line.copy_from_slice(own);
            continue;
        }
        for ((px, own), across) in line.iter_mut().zip(own).zip(across) {
            let (behind, before) = (f32::from(*own), f32::from(*px));
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            {
                *px = (behind + (before - behind) * across * down + 0.5) as u8;
            }
        }
    }
}

/// Part of a plane made `to` in size, each pixel the average of what it covers.
#[allow(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss
)]
fn averaged(
    plane: &[u8],
    (w, h): (usize, usize),
    [left, top, right, bottom]: Edges,
    (to_w, to_h): (usize, usize),
) -> Vec<f32> {
    let covers = |start: f64, end: f64, to: usize, of: usize| -> Vec<(usize, Vec<f32>)> {
        let each = (end - start) / to as f64;
        (0..to)
            .map(|k| {
                let from = (start + k as f64 * each).clamp(0.0, of as f64 - 1.0);
                let until = (start + (k + 1) as f64 * each).clamp(from + 1e-6, of as f64);
                let first = from as usize;
                let last = (until.ceil() as usize).clamp(first + 1, of);
                let share = |px: usize| {
                    let inside = until.min((px + 1) as f64) - from.max(px as f64);
                    (inside.max(0.0) / (until - from)) as f32
                };
                (first, (first..last).map(share).collect())
            })
            .collect()
    };
    let (across, down) = (covers(left, right, to_w, w), covers(top, bottom, to_h, h));
    let mut out = Vec::with_capacity(to_w * to_h);
    let mut sums = vec![0f32; w];
    for (first, shares) in &down {
        sums.fill(0.0);
        for (row, share) in shares.iter().enumerate() {
            for (sum, px) in sums.iter_mut().zip(&plane[(first + row) * w..][..w]) {
                *sum += share * f32::from(*px);
            }
        }
        out.extend(across.iter().map(|(first, shares)| {
            let own = sums[*first..].iter().zip(shares);
            own.map(|(sum, share)| sum * share).sum::<f32>()
        }));
    }
    out
}

/// Put it out of focus. What is past an edge is what is on it.
fn blur(seen: &mut Vec<f32>, (w, h): (usize, usize)) {
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let reach = (3.0 * BLUR).ceil() as usize;
    #[allow(clippy::cast_precision_loss)]
    let weight = |off: usize| (-0.5 * (off as f64 / BLUR).powi(2)).exp();
    let all: f64 = weight(0) + 2.0 * (1..=reach).map(weight).sum::<f64>();
    #[allow(clippy::cast_possible_truncation)]
    let weights: Vec<f32> = (0..=2 * reach)
        .map(|k| (weight(k.abs_diff(reach)) / all) as f32)
        .collect();
    // Along the rows, turned as it goes, and then the same again.
    for (wide, high) in [(w, h), (h, w)] {
        let mut turned = vec![0f32; seen.len()];
        for (y, line) in seen.chunks_exact(wide).enumerate() {
            let mut long = vec![line[0]; reach];
            long.extend_from_slice(line);
            long.resize(wide + 2 * reach, line[wide - 1]);
            for (x, near) in long.windows(weights.len()).enumerate() {
                let sum = near.iter().zip(&weights).map(|(px, weight)| px * weight);
                turned[x * high + y] = sum.sum();
            }
        }
        *seen = turned;
    }
}

/// Add a plane to `frame` at the size it is wanted, evenly between the pixels
/// there are.
#[allow(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss
)]
fn enlarge(
    seen: &[f32],
    (w, h): (usize, usize),
    (to_w, to_h): (usize, usize),
    frame: &mut Vec<u8>,
) {
    let places = |to: usize, of: usize| -> Vec<(usize, usize, f32)> {
        let last = of - 1;
        (0..to)
            .map(|k| {
                let at = (k as f64 + 0.5) * of as f64 / to as f64 - 0.5;
                let at = at.clamp(0.0, last as f64);
                let first = at as usize;
                (first, (first + 1).min(last), at.fract() as f32)
            })
            .collect()
    };
    let across = places(to_w, w);
    let mut line = vec![0f32; w];
    for (above, below, share) in places(to_h, h) {
        let (above, below) = (&seen[above * w..][..w], &seen[below * w..][..w]);
        for ((px, above), below) in line.iter_mut().zip(above).zip(below) {
            *px = above + (below - above) * share;
        }
        frame.extend(across.iter().map(|(a, b, share)| {
            let (a, b) = (line[*a], line[*b]);
            (a + (b - a) * share + 0.5) as u8
        }));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::draw::made::picture;

    /// A pixel is as much picture as the picture covers of it, for as long as it
    /// does.
    #[test]
    fn an_edge_covers_its_share_of_a_pixel() {
        let still = covered(8, (2.25, 5.5), (2.25, 5.5));
        assert_eq!(still, [0.0, 0.0, 0.75, 1.0, 1.0, 0.5, 0.0, 0.0]);
        // An edge that goes over two pixels while the shutter is open.
        let going = covered(8, (2.0, 9.0), (4.0, 9.0));
        assert!((going[2] - 0.25).abs() < 0.02 && (going[3] - 0.75).abs() < 0.02);
        assert_eq!((going[1], going[4]), (0.0, 1.0));
        assert_eq!(halved(&[0.0, 1.0, 1.0, 1.0]), [0.5, 1.0]);
    }

    /// One colour behind a picture of one colour, at any size of film: nothing is
    /// added or lost by putting it out of focus.
    #[test]
    fn a_picture_of_one_colour_has_that_behind_it() {
        for (wide, high) in [(320, 180), (180, 320), (360, 360), (1920, 1080)] {
            let half = (wide / 2) * (high / 2);
            let canvas = picture((wide, high), |_, _| 97, |_, _| (90, 170));
            let third = [1.0 / 3.0, 0.0, 2.0 / 3.0, 1.0];
            let behind = Backdrop::behind(&canvas, third, (wide, high));
            assert_eq!(behind.frame.len(), wide * high * 3 / 2);
            let (luma, colour) = behind.frame.split_at(wide * high);
            assert!(luma.iter().all(|px| *px == 97), "{wide}x{high}");
            assert!(colour[..half].iter().all(|px| *px == 90));
            assert!(colour[half..].iter().all(|px| *px == 170));
        }
    }

    /// It is the middle of the picture, and not of the canvas around it.
    #[test]
    fn what_is_behind_is_the_picture_itself() {
        let (w, h) = (320, 180);
        // Dark outside the picture; inside it, bright on the left.
        let luma = |x, _| match x {
            110..160 => 220,
            160..210 => 120,
            _ => 16,
        };
        let canvas = picture((w, h), luma, |_, _| (128, 128));
        let part = [110.0 / 320.0, 0.0, 210.0 / 320.0, 1.0];
        let behind = Backdrop::behind(&canvas, part, (w, h));
        let row = &behind.frame[90 * w..][..w];
        assert!(
            row[0] > 205 && row[w - 1] < 135,
            "{} {}",
            row[0],
            row[w - 1]
        );
        assert!(
            row.windows(2).all(|two| two[1] <= two[0]),
            "and evenly between"
        );
    }
}
