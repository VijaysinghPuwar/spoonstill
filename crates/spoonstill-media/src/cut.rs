//! What is drawn over a cut (D-254).
//!
//! FFmpeg's `xfade` was tried twice (D-221, D-223): its zoom is blocks of
//! pixels, its slides go at one speed from the first frame to the last, and all
//! of it is laid over two pictures that have stopped. These are drawn from two
//! shots that are both still going, by the same [`Drawer`] that draws the rest
//! of them:
//!
//! - what crosses the screen speeds up, slows down and is **blurred along its
//!   way**, by as much as it goes while a shutter is open;
//! - two pictures over each other add up as **light** does, so a dissolve does
//!   not sink into grey half way;
//! - a mask has a soft edge, and comes from the picture: how near things are,
//!   or where the thought was.
//!
//! Which one a cut gets, and why, is [`spoonstill_core::transition`]'s.

use spoonstill_core::hash::lot;
use spoonstill_core::transition::{Transition, Way};

use crate::draw::{Drawer, LUMA_FX, STEP, Scratch, positions};

/// How much the two pictures of a push lie over each other where they meet, as
/// a share of the way, half way through: enough that they are one place and
/// not two cards. At rest there is none, because the seam is then at the edge
/// of the frame and would come and go with the first frame and the last.
const SEAM: f64 = 0.04;

/// How far the scene before goes while the next one is drawn over it, as a
/// share of the frame, and how dark it gets.
const LEFT_BEHIND: f64 = 0.28;
const DIMMED: f32 = 0.42;

/// How large the blur of a lost focus is, as a share of the frame's width.
const LOST_FOCUS: f64 = 0.012;

/// How much closer the camera goes on its way through a picture, and how much
/// further from the next one it comes out.
const THROUGH: (f64, f64) = (1.55, 1.18);

/// How far apart the two pictures of a glide are, as a share of the frame's
/// width, and how soon it slows down (D-259).
const GLIDES: f64 = 0.5625;
const SETTLES: f64 = 3.65;

/// How much of coming out of black is black.
const BLACK: f64 = 0.21;

/// How soft the edges of the circle and of the ink are: as a share of the
/// frame's width, and of the way across it.
const CIRCLE_EDGE: f64 = 0.05;
const INK_EDGE: f32 = 0.20;

/// How much later than the far parts of a picture its near parts go.
const LINGERS: f32 = 0.42;

/// The transition into one scene, and the scene before.
pub(crate) struct Cut {
    kind: Transition,
    frames: u32,
    /// The scene before, for one that shows it, and how long it was.
    before: Option<Drawer>,
    /// Where on the screen the camera goes through it, or the circle opens.
    place: (f64, f64),
    /// When the ink reaches every node of the frame, 0 first to 1 last.
    ink: Vec<f32>,
    /// The two pictures.
    one: Vec<u8>,
    two: Vec<u8>,
}

impl Cut {
    /// The first `frames` frames of `own`'s scene, over the end of `before`.
    /// One that shows the scene before and has none is a plain cut.
    pub(crate) fn new(
        kind: Transition,
        frames: u32,
        before: Option<Drawer>,
        own: &Drawer,
        seed: u64,
    ) -> Option<Cut> {
        if frames == 0 || (kind.needs_previous() && before.is_none()) {
            return None;
        }
        let place = before.as_ref().map_or((0.5, 0.5), |before| {
            let shot = before.shot();
            before.view(shot.seconds()).on_screen(shot.subject())
        });
        let within = |least: f64| {
            let held = |at: f64| at.clamp(least, 1.0 - least);
            (held(place.0), held(place.1))
        };
        Some(Cut {
            kind,
            frames,
            before,
            place: match kind {
                Transition::Through => within(0.28),
                _ => within(0.06),
            },
            ink: match kind {
                Transition::Ink(way) => ink(own.nodes(), way, seed),
                _ => Vec::new(),
            },
            one: Vec::new(),
            two: Vec::new(),
        })
    }

    /// How many frames it takes.
    pub(crate) fn frames(&self) -> u32 {
        self.frames
    }

    /// Draw its frame `at`, which is `seconds` into the scene.
    pub(crate) fn draw(
        &mut self,
        at: u32,
        seconds: f64,
        own: &Drawer,
        out: &mut [u8],
        scratch: &mut Scratch,
    ) {
        // Neither the first frame nor the last is one of the two pictures.
        let step = 1.0 / f64::from(self.frames + 1);
        let p = f64::from(at + 1) * step;
        let size = own.size();
        match self.kind {
            Transition::FadeIn => {
                own.frame(seconds, out, scratch);
                return dim(size, out, 1.0, smooth(p) as f32);
            }
            Transition::Dawn => {
                own.frame(seconds, out, scratch);
                let gone = f64::from(at) / f64::from(self.frames);
                let light = smooth(((gone - BLACK) / (1.0 - BLACK)).max(0.0));
                return dim(size, out, 1.0, light as f32);
            }
            Transition::Flash => {
                own.frame(seconds, out, scratch);
                let left = (1.0 - p).powf(2.2) as f32;
                expose(size, out, 14.0 * left);
                return bloom(size, out, left, 0.92);
            }
            _ => {}
        }
        let Some(before) = &self.before else {
            return own.frame(seconds, out, scratch);
        };
        self.one.resize(out.len(), 0);
        self.two.resize(out.len(), 0);
        let (one, two) = (&mut self.one[..], &mut self.two[..]);
        // The scene before goes on from its last frame.
        let then = before.shot().seconds() + seconds;

        // The two that move the camera itself.
        match self.kind {
            Transition::Through => {
                let nearer = |p: f64| (THROUGH.0.ln() * (2.0 * p).min(1.3).powf(2.2)).exp();
                let further =
                    |p: f64| (-THROUGH.1.ln() * (2.0 * (1.0 - p)).min(1.3).powf(2.2)).exp();
                let open = 0.35 * step;
                let (a, b) = (before.view(then), own.view(seconds));
                let see = |view: &crate::draw::View, times: f64| view.zoomed(times, self.place);
                let mixed = smooth(((p - 0.38) / 0.24).clamp(0.0, 1.0)) as f32;
                if mixed < 1.0 {
                    let (from, to) = (nearer(p - open), nearer(p + open));
                    before.draw(&see(&a, from), &see(&a, to), one, scratch);
                }
                if mixed > 0.0 {
                    let (from, to) = (further(p - open), further(p + open));
                    own.draw(&see(&b, from), &see(&b, to), two, scratch);
                }
                return light(size, one, two, out, |_, row| row.fill(mixed));
            }
            Transition::Iris => {
                before.frame(then, one, scratch);
                let grown = eased(p);
                // What is seen through it comes forward as it opens.
                let near = 1.0 + 0.07 * (1.0 - grown);
                let view = own.view(seconds).zoomed(near, self.place);
                own.draw(&view, &view, two, scratch);
                return circle(size, self.place, grown, (one, two), out);
            }
            _ => {}
        }

        before.frame(then, one, scratch);
        own.frame(seconds, two, scratch);
        let step = step as f32;
        match self.kind {
            Transition::Dissolve => {
                let mixed = smooth(p) as f32;
                light(size, one, two, out, |_, row| row.fill(mixed));
            }
            Transition::Linger => match before.nearness(&before.view(then)) {
                Some(near) => {
                    let p = p as f32;
                    let late = |near: f32| smooth_at((p - LINGERS * near) / (1.0 - LINGERS));
                    light(size, one, two, out, |y, row| {
                        filled(&near, size, y, row);
                        for at in row {
                            *at = late(*at);
                        }
                    });
                }
                None => {
                    let mixed = smooth(p) as f32;
                    light(size, one, two, out, |_, row| row.fill(mixed));
                }
            },
            Transition::Focus => {
                let mixed = smooth(((p - 0.33) / 0.34).clamp(0.0, 1.0)) as f32;
                let much = LOST_FOCUS * size.0 as f64;
                let mut blur = Blur::default();
                blur.frame(size, one, much * smooth((2.0 * p).min(1.0)));
                blur.frame(size, two, much * smooth((2.0 * (1.0 - p)).min(1.0)));
                light(size, one, two, out, |_, row| row.fill(mixed));
            }
            Transition::Dip => {
                let (kept, comes) = if p < 0.5 {
                    (smooth((1.0 - p / 0.44).max(0.0)), 0.0)
                } else {
                    (0.0, smooth((p - 0.5) / 0.5))
                };
                let (picture, kept) = if p < 0.5 { (one, kept) } else { (two, comes) };
                out.copy_from_slice(picture);
                dim(size, out, 1.0, kept as f32);
            }
            Transition::Glow => {
                let mixed = smooth(((p - 0.34) / 0.32).clamp(0.0, 1.0)) as f32;
                light(size, one, two, out, |_, row| row.fill(mixed));
                let much = (std::f64::consts::PI * p).sin().powi(2) as f32;
                expose(size, out, 0.5 * much);
                bloom(size, out, much, 0.55);
            }
            Transition::Slide(way) => {
                let moves = |p: f64| p - (std::f64::consts::TAU * p).sin() / std::f64::consts::TAU;
                push(
                    size,
                    way,
                    (one, two),
                    out,
                    Move::of(moves, p, 0.5 * f64::from(step)),
                );
            }
            Transition::Whip(way) => {
                let moves = |p: f64| {
                    let near = 2.0 * p.min(1.0 - p);
                    let far = near.powi(3) / 2.0;
                    if p < 0.5 { far } else { 1.0 - far }
                };
                push(
                    size,
                    way,
                    (one, two),
                    out,
                    Move::of(moves, p, 0.7 * f64::from(step)),
                );
            }
            Transition::Cover(way) => {
                // From rest, soon at its fastest, and long in coming to rest.
                let moves = |p: f64| 1.0 - (1.0 - p).powf(2.6) * (1.0 + 2.6 * p);
                cover(
                    size,
                    way,
                    (one, two),
                    out,
                    Move::of(moves, p, 0.5 * f64::from(step)),
                );
            }
            Transition::Glide => glide(size, 1.0 - (1.0 - p).powf(SETTLES), (one, two), out),
            Transition::Ink(_) => {
                let reach = p as f32 * (1.0 + INK_EDGE);
                light(size, one, two, out, |y, row| {
                    filled(&self.ink, size, y, row);
                    for at in row {
                        *at = smooth_at((reach - *at) / INK_EDGE);
                    }
                });
            }
            Transition::FadeIn
            | Transition::Flash
            | Transition::Dawn
            | Transition::Through
            | Transition::Iris => {}
        }
    }
}

/// Both pictures going left together, `p` of the way there, the second coming
/// through the first as it does. Where only one of them is, it is all there is.
fn glide(size: (usize, usize), p: f64, (one, two): (&[u8], &[u8]), out: &mut [u8]) {
    #[allow(clippy::cast_precision_loss)]
    let wide = size.0 as f64;
    let (gone, to_go) = (GLIDES * p * wide, GLIDES * (1.0 - p) * wide);
    let planes = (planes(size, one).into_iter()).zip(planes(size, two));
    for ((k, out), (one, two)) in planes_mut(size, out).into_iter().enumerate().zip(planes) {
        let (w, per) = if k == 0 {
            (size.0, 1.0)
        } else {
            (size.0 / 2, 0.5)
        };
        // Where in each picture a pixel of the frame is, or that it is past its
        // edge; the same for every row.
        #[allow(
            clippy::cast_precision_loss,
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss
        )]
        let find = |off: f64| -> Vec<(usize, usize, f32, f32)> {
            let last = w - 1;
            (0..w)
                .map(|x| {
                    let at = x as f64 + off * per;
                    // How much of the pixel is on the picture.
                    let on = ((at + 1.0).min(w as f64) - at.max(0.0)).clamp(0.0, 1.0);
                    let at = at.clamp(0.0, last as f64);
                    let first = at as usize;
                    (first, (first + 1).min(last), at.fract() as f32, on as f32)
                })
                .collect()
        };
        let (left, comes) = (find(gone), find(-to_go));
        let p = p as f32;
        let rows = one.chunks_exact(w).zip(two.chunks_exact(w));
        for (out, (one, two)) in out.chunks_exact_mut(w).zip(rows) {
            let seen = |row: &[u8], at: &(usize, usize, f32, f32)| {
                let (a, b) = (f32::from(row[at.0]), f32::from(row[at.1]));
                a + (b - a) * at.2
            };
            for ((px, left), comes) in out.iter_mut().zip(&left).zip(&comes) {
                let (one, two) = (seen(one, left), seen(two, comes));
                // The second at `p`, but all of it where the first has left.
                let share = comes.3 * (1.0 - left.3 * (1.0 - p));
                #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                {
                    *px = (one + (two - one) * share + 0.5) as u8;
                }
            }
        }
    }
}

/// From 0 to 1, gently at both ends.
fn smooth(p: f64) -> f64 {
    p * p * (3.0 - 2.0 * p)
}

/// The same for a share of a pixel, held to 0 and 1.
#[inline(always)]
fn smooth_at(p: f32) -> f32 {
    let p = p.clamp(0.0, 1.0);
    p * p * (3.0 - 2.0 * p)
}

/// The same, slower to start and to stop.
fn eased(p: f64) -> f64 {
    p * p * p * (p * (6.0 * p - 15.0) + 10.0)
}

/// Every pixel of a row of the frame, from the nodes around it.
fn filled(nodes: &[f32], (w, _): (usize, usize), y: usize, row: &mut [f32]) {
    let gw = w / STEP + 2;
    let down = LUMA_FX[y % STEP];
    let (above, below) = (
        &nodes[y / STEP * gw..][..gw],
        &nodes[(y / STEP + 1) * gw..][..gw],
    );
    let line: Vec<f32> = (above.iter().zip(below))
        .map(|(above, below)| above + (below - above) * down)
        .collect();
    positions(&line, LUMA_FX, row);
}

/// A frame's three planes.
fn planes((w, h): (usize, usize), frame: &[u8]) -> [&[u8]; 3] {
    let (luma, chroma) = frame.split_at(w * h);
    let (cb, cr) = chroma.split_at(chroma.len() / 2);
    [luma, cb, cr]
}

fn planes_mut((w, h): (usize, usize), frame: &mut [u8]) -> [&mut [u8]; 3] {
    let (luma, chroma) = frame.split_at_mut(w * h);
    let half = chroma.len() / 2;
    let (cb, cr) = chroma.split_at_mut(half);
    [luma, cb, cr]
}

/// How bright a pixel is, black being 0.
#[inline(always)]
fn seen(px: u8) -> f32 {
    f32::from(px.saturating_sub(16))
}

/// Two pictures over each other, added up as light.
///
/// What a file holds is close to the square root of the light, so it is squared
/// first and the root taken after; the colour of each counts by how bright it
/// is. `shares` fills a row with how much of the second picture each pixel is.
fn light(
    size: (usize, usize),
    one: &[u8],
    two: &[u8],
    out: &mut [u8],
    mut shares: impl FnMut(usize, &mut [f32]),
) {
    let (w, h) = size;
    let half = w / 2;
    let ([ay, au, av], [by, bu, bv]) = (planes(size, one), planes(size, two));
    let [oy, ou, ov] = planes_mut(size, out);
    // Two rows of luma, and what they come to for the row of colour they share.
    let mut share = [vec![0f32; w], vec![0f32; w]];
    let (mut a4, mut b4, mut t4) = (vec![0f32; half], vec![0f32; half], vec![0f32; half]);
    for y in 0..h / 2 {
        for part in [&mut a4, &mut b4, &mut t4] {
            part.fill(0.0);
        }
        for (k, share) in share.iter_mut().enumerate() {
            let row = 2 * y + k;
            shares(row, share);
            let at = row * w..(row + 1) * w;
            let (a, b) = (&ay[at.clone()], &by[at.clone()]);
            for (((out, a), b), t) in oy[at].iter_mut().zip(a).zip(b).zip(&*share) {
                let (a, b) = (seen(*a), seen(*b));
                let sum = (a * a * (1.0 - t) + b * b * t).sqrt();
                #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                {
                    *out = (sum + 16.5) as u8;
                }
            }
            let two = (a.as_chunks::<2>().0.iter()).zip(b.as_chunks::<2>().0);
            for (x, ((a, b), t)) in two.zip(share.as_chunks::<2>().0).enumerate() {
                a4[x] += 0.25 * (seen(a[0]) + seen(a[1]));
                b4[x] += 0.25 * (seen(b[0]) + seen(b[1]));
                t4[x] += 0.25 * (t[0] + t[1]);
            }
        }
        // How much of each picture's colour there is, by the light it gives.
        for ((a, b), t) in a4.iter_mut().zip(&mut b4).zip(&t4) {
            let sum = (*a * *a * (1.0 - t) + *b * *b * t).sqrt().max(1.0);
            let (one, two) = (*a / sum, *b / sum);
            let dark = *a + *b < 2.0;
            *a = (1.0 - t) * if dark { 1.0 } else { one };
            *b = t * if dark { 1.0 } else { two };
        }
        let at = y * half..(y + 1) * half;
        for (out, one, two) in [(&mut *ou, au, bu), (&mut *ov, av, bv)] {
            let (one, two) = (&one[at.clone()], &two[at.clone()]);
            let much = a4.iter().zip(&b4);
            for (((out, one), two), (a, b)) in
                out[at.clone()].iter_mut().zip(one).zip(two).zip(much)
            {
                let sum = a * (f32::from(*one) - 128.0) + b * (f32::from(*two) - 128.0);
                #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                {
                    *out = (sum + 128.5).clamp(0.0, 255.0) as u8;
                }
            }
        }
    }
}

/// Take a frame toward black: `kept` of its light, `colour` of its colour on
/// top of that.
pub(crate) fn dim(size: (usize, usize), frame: &mut [u8], colour: f32, kept: f32) {
    let [y, u, v] = planes_mut(size, frame);
    toward(y, 16.0, kept);
    toward(u, 128.0, kept * colour);
    toward(v, 128.0, kept * colour);
}

/// Take a frame toward white, `kept` of it left.
pub(crate) fn whiten(size: (usize, usize), frame: &mut [u8], kept: f32) {
    let [y, u, v] = planes_mut(size, frame);
    toward(y, 235.0, kept);
    toward(u, 128.0, kept);
    toward(v, 128.0, kept);
}

/// Every pixel moved toward `to`, `kept` of its distance left.
fn toward(plane: &mut [u8], to: f32, kept: f32) {
    let to = to * (1.0 - kept) + 0.5;
    for px in plane {
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        {
            *px = (f32::from(*px) * kept + to) as u8;
        }
    }
}

/// Let more light into a frame, `more` times what there is: the bright parts
/// burn out to white and the dark ones stay dark, as in a camera that a flash
/// has gone off in front of. A veil of white over everything is not one.
fn expose(size: (usize, usize), frame: &mut [u8], more: f32) {
    let half = size.0 / 2;
    let [y, u, v] = planes_mut(size, frame);
    // What every level comes to, and what is left of its colour: as much more
    // as the light, until it is white.
    let mut to = [(16_u8, 1_f32); 256];
    for (px, to) in (0_u8..=255).zip(&mut to) {
        let own = seen(px).min(219.0) / 219.0;
        let light = own * own * (1.0 + more);
        // Gently into white: the last third of the way is slower.
        let light = if light < 0.66 {
            light
        } else {
            1.0 - 0.34 * (-(light - 0.66) / 0.34).exp()
        };
        // And untouched when there is nothing more, without a step on the way.
        let share = more / (more + 0.5);
        let light = (own * own) * (1.0 - share) + light * share;
        let burnt = ((light - 0.55) / 0.45).clamp(0.0, 1.0) * share;
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let level = (light.sqrt() * 219.0 + 16.5) as u8;
        *to = (
            level,
            (light.sqrt() / own.max(0.02)).min(2.2) * (1.0 - 0.85 * burnt),
        );
    }
    for (row, (u, v)) in (u.chunks_exact_mut(half).zip(v.chunks_exact_mut(half))).enumerate() {
        let line = &y[2 * row * size.0..][..size.0];
        for ((u, v), px) in u.iter_mut().zip(v).zip(line.iter().step_by(2)) {
            let kept = to[usize::from(*px)].1;
            for colour in [u, v] {
                let own = (f32::from(*colour) - 128.0) * kept;
                #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                {
                    *colour = (own + 128.5).clamp(16.0, 240.0) as u8;
                }
            }
        }
    }
    for px in y {
        *px = to[usize::from(*px)].0;
    }
}

/// The second picture through a circle in the first that grows from a place on
/// the screen until it is all there is.
fn circle(
    size: (usize, usize),
    (x, y): (f64, f64),
    grown: f64,
    (one, two): (&[u8], &[u8]),
    out: &mut [u8],
) {
    let (w, h) = (size.0 as f64, size.1 as f64);
    let (cx, cy) = (x * w, y * h);
    let edge = CIRCLE_EDGE * w;
    let furthest = f64::hypot(cx.max(w - cx), cy.max(h - cy));
    let reach = grown * (furthest + edge) - edge / 2.0;
    #[allow(clippy::cast_possible_truncation)]
    let (cx, cy, reach, edge) = (cx as f32, cy as f32, reach as f32, edge as f32);
    light(size, one, two, out, |y, row| {
        #[allow(clippy::cast_precision_loss)]
        let down = y as f32 + 0.5 - cy;
        for (x, at) in row.iter_mut().enumerate() {
            #[allow(clippy::cast_precision_loss)]
            let across = x as f32 + 0.5 - cx;
            let from = (across * across + down * down).sqrt();
            *at = smooth_at((reach - from) / edge + 0.5);
        }
    });
}

/// When a stroke of ink going one way has reached every node of a frame: along
/// its way, ahead here and behind there as a wide brush is.
fn ink((gw, gh): (usize, usize), way: Way, seed: u64) -> Vec<f32> {
    let at = |x: i64, y: i64, octave: u8| {
        #[allow(clippy::cast_possible_truncation)]
        let lot = lot(&[
            b"ink",
            &seed.to_le_bytes(),
            &x.to_le_bytes(),
            &y.to_le_bytes(),
            &[octave],
        ]) as f32;
        lot
    };
    // Smooth hills, one to a cell.
    let hills = |x: f32, y: f32, octave: u8| {
        #[allow(clippy::cast_possible_truncation)]
        let (cx, cy) = (x.floor() as i64, y.floor() as i64);
        let (fx, fy) = (smooth_at(x - x.floor()), smooth_at(y - y.floor()));
        let row = |dy: i64| {
            let (a, b) = (at(cx, cy + dy, octave), at(cx + 1, cy + dy, octave));
            a + (b - a) * fx
        };
        row(0) + (row(1) - row(0)) * fy
    };
    let mut all = Vec::with_capacity(gw * gh);
    for y in 0..gh {
        for x in 0..gw {
            #[allow(clippy::cast_precision_loss)]
            let (x, y) = (x as f32 / (gw - 2) as f32, y as f32 / (gh - 2) as f32);
            let (along, across) = match way {
                Way::Left => (1.0 - x, y * 0.5625),
                Way::Right => (x, y * 0.5625),
                Way::Up => (1.0 - y, x),
                Way::Down => (y, x),
            };
            // Long along the stroke, short across it.
            let rough = 0.62 * hills(along * 1.6, across * 5.0, 0)
                + 0.26 * hills(along * 3.5, across * 13.0, 1)
                + 0.12 * hills(along * 7.0, across * 34.0, 2);
            all.push(0.66 * along + 0.34 * rough);
        }
    }
    let (least, most) = (all.iter().copied()).fold((f32::MAX, f32::MIN), |(least, most), at| {
        (least.min(at), most.max(at))
    });
    for at in &mut all {
        *at = (*at - least) / (most - least).max(1e-6);
    }
    all
}

/// Where a moving picture is at one frame, and how far it goes while the
/// shutter is open, both as shares of the whole way.
#[derive(Debug, Clone, Copy)]
struct Move {
    at: f64,
    goes: f64,
}

impl Move {
    fn of(moves: impl Fn(f64) -> f64, p: f64, open: f64) -> Move {
        let held = |p: f64| moves(p.clamp(0.0, 1.0));
        Move {
            at: held(p),
            goes: held(p + open / 2.0) - held(p - open / 2.0),
        }
    }
}

/// Whether a plane holds light, which adds up as squares, or colour.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Holds {
    Light,
    Colour,
}

impl Holds {
    #[inline(always)]
    fn weigh(self, px: u8) -> u32 {
        match self {
            Holds::Light => {
                let own = u32::from(px.saturating_sub(16));
                own * own
            }
            Holds::Colour => u32::from(px),
        }
    }

    #[inline(always)]
    fn back(self, sum: f32) -> f32 {
        match self {
            Holds::Light => sum.max(0.0).sqrt(),
            Holds::Colour => sum,
        }
    }
}

/// A line of picture with running sums, for the average of any stretch of it.
#[derive(Default)]
struct Line {
    /// What is before each pixel, all together, and one more for the end.
    sums: Vec<u32>,
}

impl Line {
    fn clear(&mut self) {
        self.sums.clear();
        self.sums.push(0);
    }

    fn add(&mut self, weights: impl Iterator<Item = u32>) {
        let mut sum = self.sums[self.sums.len() - 1];
        self.sums.extend(weights.map(|weight| {
            sum = sum.wrapping_add(weight);
            sum
        }));
    }

    /// For every pixel of `out`, the average of the `wide` pixels of the line
    /// around the place `from` pixels further along it.
    ///
    /// Every pixel is as far along as the one before it plus one, so all of
    /// them take the same part of a pixel at either end, and the sums between
    /// are whole numbers: nothing is lost in a dark stretch beside a bright
    /// one.
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        clippy::cast_precision_loss
    )]
    fn swept(&self, from: f64, wide: f64, holds: Holds, out: &mut [f32]) {
        let wide = wide.max(1.0);
        let start = from + 0.5 - wide / 2.0;
        let end = start + wide;
        let (first, last) = (start.floor() as usize, end.floor() as usize);
        let (before, after) = ((start - start.floor()) as f32, (end - end.floor()) as f32);
        let per = (1.0 / wide) as f32;
        let n = out.len();
        let (a, b) = (&self.sums[first..][..n + 1], &self.sums[last..][..n + 1]);
        for (k, out) in out.iter_mut().enumerate() {
            let whole = b[k].wrapping_sub(a[k]) as f32;
            let more = after * b[k + 1].wrapping_sub(b[k]) as f32;
            let less = before * a[k + 1].wrapping_sub(a[k]) as f32;
            *out = holds.back((whole + more - less) * per);
        }
    }
}

/// A plane on its side: its columns as rows.
fn turned(plane: &[u8], (w, h): (usize, usize)) -> Vec<u8> {
    let mut out = vec![0; plane.len()];
    // A block at a time, so that both are near each other in memory.
    for top in (0..h).step_by(32) {
        for left in (0..w).step_by(32) {
            for y in top..(top + 32).min(h) {
                for x in left..(left + 32).min(w) {
                    out[x * h + y] = plane[y * w + x];
                }
            }
        }
    }
    out
}

/// Draw something that goes one way, a line at a time, as if it always went
/// left: `line` has both pictures' and gives what is seen, for a frame `wide`
/// pixels along the way.
fn going(
    size: (usize, usize),
    way: Way,
    (one, two): (&[u8], &[u8]),
    out: &mut [u8],
    mut line: impl FnMut(Holds, &[u8], &[u8], &mut [f32]),
) {
    let upright = matches!(way, Way::Up | Way::Down);
    let backward = matches!(way, Way::Right | Way::Down);
    let (ones, twos) = (planes(size, one), planes(size, two));
    let outs = planes_mut(size, out);
    for (k, ((one, two), out)) in ones.into_iter().zip(twos).zip(outs).enumerate() {
        let (w, h) = if k == 0 {
            size
        } else {
            (size.0 / 2, size.1 / 2)
        };
        let holds = if k == 0 { Holds::Light } else { Holds::Colour };
        let sides = upright.then(|| (turned(one, (w, h)), turned(two, (w, h))));
        let (one, two) = sides.as_ref().map_or((one, two), |(one, two)| (one, two));
        let wide = if upright { h } else { w };
        let mut drawn = vec![0u8; if upright { out.len() } else { 0 }];
        let into: &mut [u8] = if upright { &mut drawn } else { &mut *out };
        let (mut a, mut b, mut row) = (vec![0u8; wide], vec![0u8; wide], vec![0f32; wide]);
        let floor = if k == 0 { 16.5 } else { 0.5 };
        for (at, into) in into.chunks_exact_mut(wide).enumerate() {
            a.copy_from_slice(&one[at * wide..][..wide]);
            b.copy_from_slice(&two[at * wide..][..wide]);
            if backward {
                a.reverse();
                b.reverse();
            }
            line(holds, &a, &b, &mut row);
            if backward {
                row.reverse();
            }
            for (px, sum) in into.iter_mut().zip(&row) {
                #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                {
                    *px = (sum + floor) as u8;
                }
            }
        }
        if upright {
            out.copy_from_slice(&turned(&drawn, (h, w)));
        }
    }
}

/// Both pictures go across together, as one place the camera turns past.
#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn push(size: (usize, usize), way: Way, pictures: (&[u8], &[u8]), out: &mut [u8], moved: Move) {
    let mut strip = Line::default();
    let overlap = SEAM * (std::f64::consts::PI * moved.at).sin();
    going(size, way, pictures, out, |holds, one, two, row| {
        let wide = row.len();
        let seam = (overlap * wide as f64) as usize;
        let far = (wide - seam) as f64;
        let smear = moved.goes * far;
        // Past either end of the strip, what is at its end.
        let room = (smear / 2.0).ceil() as usize + 2;
        strip.clear();
        let weigh = |px: &u8| holds.weigh(*px);
        strip.add(std::iter::repeat_n(holds.weigh(one[0]), room));
        strip.add(one[..wide - seam].iter().map(weigh));
        let over = one[wide - seam..].iter().zip(&two[..seam]);
        strip.add(over.enumerate().map(|(k, (one, two))| {
            let t = smooth_at((k as f32 + 0.5) / seam as f32);
            let (one, two) = (holds.weigh(*one) as f32, holds.weigh(*two) as f32);
            (one + (two - one) * t + 0.5) as u32
        }));
        strip.add(two[seam..].iter().map(weigh));
        strip.add(std::iter::repeat_n(holds.weigh(two[wide - 1]), room));
        strip.swept(room as f64 + moved.at * far, smear, holds, row);
    });
}

/// The next picture slides in over the one before, which goes a little of the
/// same way and into the dark.
#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn cover(size: (usize, usize), way: Way, pictures: (&[u8], &[u8]), out: &mut [u8], moved: Move) {
    let (mut under, mut over) = (Line::default(), Line::default());
    let (mut below, mut above) = (Vec::new(), Vec::new());
    let dark = 1.0 - DIMMED * moved.at as f32;
    let cast = 0.5 * smooth((moved.at / 0.15).min(1.0)) as f32;
    going(size, way, pictures, out, |holds, one, two, row| {
        let wide = row.len();
        let far = moved.at * wide as f64;
        let smear = moved.goes * wide as f64;
        let edge = wide as f64 - far;
        let weigh = |px: &u8| holds.weigh(*px);
        below.resize(wide, 0.0);
        above.resize(wide, 0.0);

        let room = (LEFT_BEHIND * wide as f64 + smear).ceil() as usize + 3;
        under.clear();
        under.add(std::iter::repeat_n(holds.weigh(one[0]), room));
        under.add(one.iter().map(weigh));
        under.add(std::iter::repeat_n(holds.weigh(one[wide - 1]), room));
        let left = LEFT_BEHIND * far;
        under.swept(room as f64 + left, LEFT_BEHIND * smear, holds, &mut below);

        let room = wide + smear.ceil() as usize + 3;
        over.clear();
        over.add(std::iter::repeat_n(holds.weigh(two[0]), room));
        over.add(two.iter().map(weigh));
        over.add(std::iter::repeat_n(holds.weigh(two[wide - 1]), room));
        over.swept(room as f64 - edge, smear, holds, &mut above);

        // What it takes away: light toward black, colour toward none.
        let nothing = if holds == Holds::Light { 0.0 } else { 128.0 };
        let (edge, soft) = (edge as f32, (smear as f32).max(1.5));
        let shadow = 0.035 * wide as f32;
        for (x, ((out, below), above)) in row.iter_mut().zip(&below).zip(&above).enumerate() {
            let x = x as f32 + 0.5;
            let there = ((x - edge) / soft + 0.5).clamp(0.0, 1.0);
            let shade = dark * (1.0 - cast * (-(edge - x).max(0.0) / shadow).exp());
            let below = nothing + (below - nothing) * shade;
            *out = below + (above - below) * there;
        }
    });
}

/// A blur without a grain or a direction: three boxes, one after the other,
/// are very nearly the bell curve of a lens that has lost its focus.
#[derive(Default)]
struct Blur {
    from: Vec<u16>,
    to: Vec<u16>,
    sums: Vec<u32>,
}

impl Blur {
    /// Blur a frame by this many pixels: its light as light, so that a lamp
    /// opens into a disc and does not go grey.
    fn frame(&mut self, size: (usize, usize), frame: &mut [u8], radius: f64) {
        if radius < 0.4 {
            return;
        }
        let half = (size.0 / 2, size.1 / 2);
        let [y, u, v] = planes_mut(size, frame);
        for (plane, size, radius, holds) in [
            (y, size, radius, Holds::Light),
            (u, half, radius / 2.0, Holds::Colour),
            (v, half, radius / 2.0, Holds::Colour),
        ] {
            self.from.clear();
            #[allow(clippy::cast_possible_truncation)]
            self.from
                .extend(plane.iter().map(|px| holds.weigh(*px) as u16));
            self.plane(size, radius);
            let floor = if holds == Holds::Light { 16.5 } else { 0.5 };
            for (px, sum) in plane.iter_mut().zip(&self.from) {
                #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                {
                    *px = (holds.back(f32::from(*sum)) + floor) as u8;
                }
            }
        }
    }

    /// Blur what is in `from`, and leave it there. Three boxes of half-width
    /// `r` have the spread of a bell curve of width `r`.
    fn plane(&mut self, (w, h): (usize, usize), radius: f64) {
        self.to.resize(self.from.len(), 0);
        for _ in 0..3 {
            self.along((w, h), radius);
            self.down((w, h), radius);
        }
    }

    /// The whole pixels to either side that a box covers, the part it covers
    /// of the ones after those, and what one pixel of it counts for.
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    fn of(radius: f64, most: usize) -> (usize, f32, f32) {
        let whole = (radius.floor() as usize).min(most.saturating_sub(2) / 2);
        let part = (radius - radius.floor()) as f32;
        #[allow(clippy::cast_precision_loss)]
        let per = 1.0 / (2.0 * whole as f32 + 1.0 + 2.0 * part);
        (whole, part, per)
    }

    fn along(&mut self, (w, _): (usize, usize), radius: f64) {
        let (r, part, per) = Blur::of(radius, w);
        let lines = self.from.chunks_exact(w);
        for (from, to) in lines.zip(self.to.chunks_exact_mut(w)) {
            // The line with its ends held, and running sums of it.
            self.sums.clear();
            self.sums.push(0);
            let held = std::iter::repeat_n(from[0], r + 1)
                .chain(from.iter().copied())
                .chain(std::iter::repeat_n(from[w - 1], r + 2));
            let mut sum = 0_u32;
            self.sums.extend(held.map(|own| {
                sum = sum.wrapping_add(u32::from(own));
                sum
            }));
            // Pixel `x` is at `x + r + 1` of it, and its box begins after `x`.
            let (a, b) = (&self.sums[..=w], &self.sums[2 * r + 2..][..=w]);
            for (x, to) in to.iter_mut().enumerate() {
                let whole = b[x].wrapping_sub(a[x + 1]);
                let ends = a[x + 1].wrapping_sub(a[x]) + b[x + 1].wrapping_sub(b[x]);
                #[allow(
                    clippy::cast_precision_loss,
                    clippy::cast_possible_truncation,
                    clippy::cast_sign_loss
                )]
                {
                    *to = ((whole as f32 + part * ends as f32) * per + 0.5) as u16;
                }
            }
        }
        std::mem::swap(&mut self.from, &mut self.to);
    }

    fn down(&mut self, (w, h): (usize, usize), radius: f64) {
        let (r, part, per) = Blur::of(radius, h);
        let from = &self.from;
        let line = |y: isize| {
            #[allow(clippy::cast_possible_wrap, clippy::cast_sign_loss)]
            let y = y.clamp(0, h as isize - 1) as usize;
            &from[y * w..][..w]
        };
        self.sums.clear();
        self.sums.resize(w, 0);
        #[allow(clippy::cast_possible_wrap)]
        let reach = r as isize;
        for y in -reach..=reach {
            for (sum, own) in self.sums.iter_mut().zip(line(y)) {
                *sum += u32::from(*own);
            }
        }
        for (y, to) in self.to.chunks_exact_mut(w).enumerate() {
            #[allow(clippy::cast_possible_wrap)]
            let y = y as isize;
            let (above, below) = (line(y - reach - 1), line(y + reach + 1));
            let ends = above.iter().zip(below);
            for ((to, sum), (above, below)) in to.iter_mut().zip(&self.sums).zip(ends) {
                #[allow(clippy::cast_precision_loss)]
                let all = *sum as f32 + part * (f32::from(*above) + f32::from(*below));
                #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                {
                    *to = (all * per + 0.5) as u16;
                }
            }
            for ((sum, gone), next) in self.sums.iter_mut().zip(line(y - reach)).zip(below) {
                *sum = *sum + u32::from(*next) - u32::from(*gone);
            }
        }
        std::mem::swap(&mut self.from, &mut self.to);
    }
}

/// Let the bright parts of a frame flood it, `much` from 0 to 1: their light
/// and their colour, spread wide and laid over everything. `most` is how much
/// of a picture they may take away where they are strongest: a white figure
/// that all but fills the frame keeps its lines.
#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss
)]
fn bloom(size: (usize, usize), frame: &mut [u8], much: f32, most: f32) {
    const SMALL: usize = 4;
    let (w, h) = size;
    let (sw, sh) = (w / SMALL, h / SMALL);
    let [y, u, v] = planes_mut(size, frame);
    // A quarter of the size is plenty for something this soft.
    let (mut bright, mut cb, mut cr) = (Vec::new(), Vec::new(), Vec::new());
    for sy in 0..sh {
        for sx in 0..sw {
            let mut sum = 0_u32;
            for row in 0..SMALL {
                let line = &y[(sy * SMALL + row) * w + sx * SMALL..][..SMALL];
                sum += line
                    .iter()
                    .map(|px| u32::from(px.saturating_sub(16)))
                    .sum::<u32>();
            }
            let own = sum as f32 / (219.0 * (SMALL * SMALL) as f32);
            let over = ((own - 0.38) / 0.62).clamp(0.0, 1.0);
            let light = over * over;
            bright.push((light * 40_000.0) as u16);
            let at = (sy * 2) * (w / 2) + sx * 2;
            for (all, plane) in [(&mut cb, &*u), (&mut cr, &*v)] {
                let colour = f32::from(plane[at]) - 128.0;
                all.push((32_768.0 + light * colour * 250.0) as u16);
            }
        }
    }
    let mut blur = Blur::default();
    let radius = 0.045 * sw as f64;
    let mut spread = |plane: Vec<u16>| {
        blur.from = plane;
        blur.plane((sw, sh), radius);
        std::mem::take(&mut blur.from)
    };
    let (bright, cb, cr) = (spread(bright), spread(cb), spread(cr));

    // Any pixel of the frame, between the four small ones around it.
    let between = |small: &[u16], line: &mut [f32], step: usize, row: usize| {
        let at = |k: usize, most: usize| {
            let at = ((k as f32 + 0.5) / step as f32 - 0.5).clamp(0.0, (most - 1) as f32);
            (at as usize, at.fract())
        };
        let (top, down) = at(row, sh);
        let (a, b) = (
            &small[top * sw..][..sw],
            &small[(top + 1).min(sh - 1) * sw..][..sw],
        );
        for (k, out) in line.iter_mut().enumerate() {
            let (left, across) = at(k, sw);
            let right = (left + 1).min(sw - 1);
            let mix = |line: &[u16]| {
                let (p, q) = (f32::from(line[left]), f32::from(line[right]));
                p + (q - p) * across
            };
            let (p, q) = (mix(a), mix(b));
            *out = p + (q - p) * down;
        }
    };
    let mut glow = vec![0f32; w];
    let strength = 1.9 * much;
    let held = |glow: f32| most * (1.0 - (-glow / most).exp());
    for (row, line) in y.chunks_exact_mut(w).enumerate() {
        between(&bright, &mut glow, SMALL, row);
        for (px, glow) in line.iter_mut().zip(&glow) {
            let own = seen(*px) / 219.0;
            let glow = held(glow / 40_000.0 * strength);
            let sum = 1.0 - (1.0 - own.min(1.0)) * (1.0 - glow);
            *px = (sum * 219.0 + 16.5) as u8;
        }
    }
    let half = w / 2;
    let mut light = vec![0f32; half];
    let mut colour = vec![0f32; half];
    for (plane, small) in [(u, &cb), (v, &cr)] {
        for (row, line) in plane.chunks_exact_mut(half).enumerate() {
            between(&bright, &mut light, SMALL / 2, row);
            between(small, &mut colour, SMALL / 2, row);
            for ((px, light), colour) in line.iter_mut().zip(&light).zip(&colour) {
                let light = light / 40_000.0;
                // The colour of the light there is, weighed by how much.
                let theirs = (colour - 32_768.0) / 250.0 / light.max(0.02);
                let share = held(light * strength);
                let own = f32::from(*px) - 128.0;
                *px = (own + (theirs - own) * share * 0.8 + 128.5).clamp(0.0, 255.0) as u8;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::draw::made::{drawer, picture, shot};
    use crate::living::DepthMap;
    use spoonstill_core::window::Window;

    const SIZE: (usize, usize) = (320, 180);
    const WAYS: [Way; 4] = [Way::Left, Way::Right, Way::Up, Way::Down];

    /// Every transition there is, every way it can go.
    fn all() -> Vec<Transition> {
        let mut all = vec![
            Transition::FadeIn,
            Transition::Dissolve,
            Transition::Linger,
            Transition::Focus,
            Transition::Dip,
            Transition::Glow,
            Transition::Flash,
            Transition::Through,
            Transition::Iris,
            Transition::Glide,
            Transition::Dawn,
        ];
        for way in WAYS {
            all.extend([
                Transition::Slide(way),
                Transition::Whip(way),
                Transition::Cover(way),
                Transition::Ink(way),
            ]);
        }
        all
    }

    /// A picture held still for two seconds.
    fn held(size: (usize, usize), luma: impl Fn(usize, usize) -> u8, colour: (u8, u8)) -> Drawer {
        let whole = shot(Window::WHOLE, Window::WHOLE, 2.0);
        drawer(picture(size, luma, |_, _| colour), size, whole)
    }

    /// Two pictures that differ everywhere: dark hills, and a bright slope.
    fn hills(size: (usize, usize)) -> Drawer {
        let wave = |v: usize| (v as f64 / 23.0).sin();
        held(
            size,
            move |x, y| (60.0 + 20.0 * wave(x) * wave(y)) as u8,
            (140, 110),
        )
    }

    fn slope(size: (usize, usize)) -> Drawer {
        held(
            size,
            move |x, y| (150 + 50 * (x + y) / (size.0 + size.1)) as u8,
            (110, 150),
        )
    }

    fn plain(drawer: &Drawer, seconds: f64) -> Vec<u8> {
        crate::draw::made::frame(drawer, seconds)
    }

    /// All of a transition's frames.
    fn drawn(kind: Transition, frames: u32, before: Drawer, own: &Drawer) -> Vec<Vec<u8>> {
        let mut cut = Cut::new(kind, frames, Some(before), own, 7).expect("both are there");
        let (w, h) = own.size();
        let mut scratch = Scratch::default();
        (0..frames)
            .map(|at| {
                let mut out = vec![0; w * h * 3 / 2];
                cut.draw(at, f64::from(at) / 30.0, own, &mut out, &mut scratch);
                out
            })
            .collect()
    }

    /// How far two frames are from each other, in levels, on average.
    fn apart(a: &[u8], b: &[u8]) -> f64 {
        let sum: u64 = a
            .iter()
            .zip(b)
            .map(|(a, b)| u64::from(a.abs_diff(*b)))
            .sum();
        sum as f64 / a.len() as f64
    }

    fn luma(frame: &[u8], (w, h): (usize, usize)) -> &[u8] {
        &frame[..w * h]
    }

    fn mean(plane: &[u8]) -> f64 {
        plane.iter().map(|px| f64::from(*px)).sum::<f64>() / plane.len() as f64
    }

    /// Each begins in the scene before, ends in its own, and gets from the one
    /// to the other without a jump: not at its first frame, not at its last,
    /// and at none between. A glide is left out: it sets off at its fastest, as
    /// a plain cut does, and only its end is soft (D-259).
    #[test]
    fn every_transition_goes_from_the_one_picture_to_the_other_without_a_jump() {
        let soft = |kind: &Transition| kind.needs_previous() && *kind != Transition::Glide;
        for kind in all().into_iter().filter(soft) {
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            let frames = (kind.seconds() * 30.0).round() as u32;
            let own = slope(SIZE);
            let (a, b) = (plain(&hills(SIZE), 0.0), plain(&own, 0.0));
            let whole = apart(&a, &b);
            let mut film = vec![a];
            film.extend(drawn(kind, frames, hills(SIZE), &own));
            film.push(b);
            let steps: Vec<f64> = film
                .windows(2)
                .map(|two| apart(&two[0], &two[1]) / whole)
                .collect();
            let last = steps.len() - 1;
            assert!(
                steps[0] < 0.09,
                "{kind:?} begins with a jump: {:.2}",
                steps[0]
            );
            assert!(
                steps[last] < 0.09,
                "{kind:?} ends with a jump: {:.2}",
                steps[last]
            );
            let most = steps.iter().copied().fold(0.0, f64::max);
            assert!(
                most < 0.30,
                "{kind:?} jumps {most:.2} of the way: {steps:.2?}"
            );
            assert!(steps.iter().sum::<f64>() > 0.95, "{kind:?} gets there");
        }
    }

    /// The scene before does not stop where the cut begins: it goes on as it was
    /// going, under every transition that shows it.
    #[test]
    fn the_scene_before_goes_on_moving() {
        let near = Window::close(1.6, (0.3, 0.6));
        let stripes = |to: Window, from: Window| {
            let stripes = picture(
                SIZE,
                |x, y| if (x / 9 + y / 7) % 2 == 0 { 60 } else { 180 },
                |_, _| (128, 128),
            );
            drawer(stripes, SIZE, shot(from, to, 2.0))
        };
        let own = slope(SIZE);
        for kind in all().into_iter().filter(|kind| kind.needs_previous()) {
            let going = drawn(kind, 20, stripes(near, Window::WHOLE), &own);
            let stopped = drawn(kind, 20, stripes(near, near), &own);
            // The first frame is of its last moment, and the same in both.
            let off = apart(&going[5], &stopped[5]);
            assert!(off > 1.0, "{kind:?}: {off}");
            assert!(apart(&going[0], &stopped[0]) < 0.6 * off, "{kind:?}");
        }
    }

    /// A picture over itself is that picture, whatever the mix: nothing gets
    /// darker, brighter or another colour half way.
    #[test]
    fn a_picture_over_itself_is_itself() {
        for kind in [
            Transition::Dissolve,
            Transition::Linger,
            Transition::Ink(Way::Left),
        ] {
            let own = slope(SIZE);
            let wanted = plain(&own, 0.0);
            for (at, frame) in drawn(kind, 12, slope(SIZE), &own).iter().enumerate() {
                let most = frame.iter().zip(&wanted).map(|(a, b)| a.abs_diff(*b)).max();
                assert!(most <= Some(1), "{kind:?} frame {at}: {most:?} levels off");
            }
        }
    }

    /// Half of a white picture and half of a black one is half the light, which
    /// is a bright grey and not a middling one; and the colour is that of
    /// whichever gives the light.
    #[test]
    fn two_pictures_add_up_as_light() {
        let size = (8, 4);
        let frame = |luma: u8, colour: (u8, u8)| {
            [vec![luma; 32], vec![colour.0; 8], vec![colour.1; 8]].concat()
        };
        let mut out = vec![0; 48];
        light(
            size,
            &frame(16, (128, 128)),
            &frame(235, (128, 128)),
            &mut out,
            |_, row| row.fill(0.5),
        );
        assert_eq!(out[0], 171, "16 + 219 x the root of a half");
        light(
            size,
            &frame(200, (90, 200)),
            &frame(30, (200, 90)),
            &mut out,
            |_, row| row.fill(0.5),
        );
        let (u, v) = (out[32], out[40]);
        assert!(u < 110 && v > 170, "the bright one's colour: {u} and {v}");
        // Nothing in either: grey, and not a colour out of rounding.
        light(
            size,
            &frame(16, (128, 128)),
            &frame(16, (128, 128)),
            &mut out,
            |_, row| row.fill(0.3),
        );
        assert_eq!(out, frame(16, (128, 128)));
    }

    /// Both pictures of a slide are one strip that goes by: dark, then bright,
    /// with nothing between them but the seam.
    #[test]
    fn a_slide_is_one_strip_with_a_soft_seam() {
        let own = held(SIZE, |_, _| 200, (128, 128));
        let film = drawn(
            Transition::Slide(Way::Left),
            20,
            held(SIZE, |_, _| 60, (128, 128)),
            &own,
        );
        let mut last = SIZE.0;
        for (at, frame) in film.iter().enumerate() {
            let row = &frame[..SIZE.0];
            assert!(
                row.windows(2).all(|two| two[0] <= two[1]),
                "frame {at} is not one strip"
            );
            let seam = row.iter().position(|px| *px > 130).unwrap_or(SIZE.0);
            assert!(seam <= last, "frame {at}: the seam goes back");
            assert!(
                luma(frame, SIZE).chunks(SIZE.0).all(|other| other == row),
                "frame {at}"
            );
            last = seam;
        }
        assert!(last <= 1, "it comes to rest: {last}");
        // At rest there is no seam at the edge of the frame.
        let (first, last) = (&film[0][..SIZE.0], &film[19][..SIZE.0]);
        let strays = |row: &[u8], own: u8| row.iter().filter(|px| px.abs_diff(own) > 3).count();
        assert!(strays(first, 60) <= 1, "{:?}", &first[300..]);
        assert!(strays(last, 200) <= 1, "{:?}", &last[..20]);
    }

    /// The shadow of a picture that comes over another comes with it: there is
    /// none in the first frame, when it has hardly begun.
    #[test]
    fn a_shadow_comes_with_what_casts_it() {
        let own = held(SIZE, |_, _| 200, (128, 128));
        let film = drawn(
            Transition::Cover(Way::Left),
            22,
            held(SIZE, |_, _| 120, (128, 128)),
            &own,
        );
        let darkest = |frame: &[u8]| frame[..SIZE.0].iter().copied().min().expect("a row");
        assert!(darkest(&film[0]) > 110, "{}", darkest(&film[0]));
        assert!(darkest(&film[8]) < 80, "{}", darkest(&film[8]));
    }

    /// The four ways are one thing, turned.
    #[test]
    fn every_way_is_the_same_thing_turned() {
        let size = (96, 96);
        let speck = |seed: usize| -> Vec<u8> {
            (0..96 * 96 * 3 / 2)
                .map(|k| 16 + ((k * seed + k / 96 * 41) % 220) as u8)
                .collect()
        };
        let (one, two) = (speck(37), speck(53));
        let each = |frame: &[u8], f: &dyn Fn(&[u8], usize) -> Vec<u8>| -> Vec<u8> {
            let [y, u, v] = planes(size, frame);
            [f(y, 96), f(u, 48), f(v, 48)].concat()
        };
        let mirrored = |frame: &[u8]| {
            each(frame, &|plane, w| {
                plane
                    .chunks(w)
                    .flat_map(|row| row.iter().rev().copied())
                    .collect()
            })
        };
        let on_its_side = |frame: &[u8]| each(frame, &|plane, w| turned(plane, (w, w)));
        type Draws = fn((usize, usize), Way, (&[u8], &[u8]), &mut [u8], Move);
        for draws in [push as Draws, cover as Draws] {
            for moved in [
                Move {
                    at: 0.3,
                    goes: 0.05,
                },
                Move { at: 0.9, goes: 0.0 },
            ] {
                let seen = |way: Way, one: &[u8], two: &[u8]| {
                    let mut out = vec![0; one.len()];
                    draws(size, way, (one, two), &mut out, moved);
                    out
                };
                let left = seen(Way::Left, &one, &two);
                let right = seen(Way::Right, &mirrored(&one), &mirrored(&two));
                assert_eq!(left, mirrored(&right), "right, {moved:?}");
                let up = seen(Way::Up, &on_its_side(&one), &on_its_side(&two));
                assert_eq!(left, on_its_side(&up), "up, {moved:?}");
                let (one, two) = (on_its_side(&mirrored(&one)), on_its_side(&mirrored(&two)));
                let down = seen(Way::Down, &one, &two);
                assert_eq!(left, mirrored(&on_its_side(&down)), "down, {moved:?}");
            }
        }
    }

    /// The running sums give the average of any stretch, the pixels at its two
    /// ends counting in part.
    #[test]
    fn a_stretch_of_a_line_averages_to_what_it_does_by_hand() {
        let px: Vec<u8> = (0..200).map(|k| ((k * 83) % 256) as u8).collect();
        let mut line = Line::default();
        for holds in [Holds::Light, Holds::Colour] {
            line.clear();
            line.add(px.iter().map(|px| holds.weigh(*px)));
            for (from, wide) in [
                (20.0, 1.0),
                (20.3, 1.0),
                (31.7, 6.4),
                (40.0, 37.25),
                (25.5, 0.2),
            ] {
                let mut out = vec![0.0; 100];
                line.swept(from, wide, holds, &mut out);
                let wide = f64::max(wide, 1.0);
                for (k, got) in out.iter().enumerate() {
                    let start = from + k as f64 + 0.5 - wide / 2.0;
                    let covered =
                        |p: usize| (start + wide).min(p as f64 + 1.0) - start.max(p as f64);
                    let sum: f64 = (px.iter().enumerate())
                        .map(|(p, px)| covered(p).max(0.0) * f64::from(holds.weigh(*px)))
                        .sum();
                    let wanted = f64::from(holds.back((sum / wide) as f32));
                    assert!(
                        (f64::from(*got) - wanted).abs() < 0.05,
                        "{holds:?} {from} {wide} at {k}"
                    );
                }
            }
        }
    }

    /// Three boxes, against the same three worked out a pixel at a time.
    #[test]
    fn a_blur_is_three_boxes_and_keeps_its_light() {
        let (w, h) = (61, 43);
        let from: Vec<u16> = (0..w * h).map(|k| ((k * 7919) % 48_000) as u16).collect();
        for radius in [0.6, 1.0, 2.7, 9.3] {
            let mut blur = Blur {
                from: from.clone(),
                ..Blur::default()
            };
            blur.plane((w, h), radius);
            let (whole, part, _) = Blur::of(radius, 1000);
            let reach = whole as isize + 1;
            let mut hand: Vec<f64> = from.iter().map(|px| f64::from(*px)).collect();
            for _ in 0..3 {
                for upright in [false, true] {
                    let old = hand.clone();
                    for (k, px) in hand.iter_mut().enumerate() {
                        let (x, y) = ((k % w) as isize, (k / w) as isize);
                        let at = |off: isize| {
                            let (x, y) = if upright { (x, y + off) } else { (x + off, y) };
                            old[y.clamp(0, h as isize - 1) as usize * w
                                + x.clamp(0, w as isize - 1) as usize]
                        };
                        let share = |off: isize| {
                            if off.abs() == reach {
                                f64::from(part)
                            } else {
                                1.0
                            }
                        };
                        let sum: f64 = (-reach..=reach).map(|off| share(off) * at(off)).sum();
                        *px = sum / (-reach..=reach).map(share).sum::<f64>();
                    }
                }
            }
            let far = blur
                .from
                .iter()
                .zip(&hand)
                .map(|(a, b)| (f64::from(*a) - b).abs())
                .fold(0.0, f64::max);
            assert!(far < 4.0, "radius {radius}: {far:.1} of 48 000 away");
        }
        // A flat picture has nothing to blur, up to its very edges.
        let mut flat = plain(&held(SIZE, |_, _| 143, (99, 171)), 0.0);
        let own = flat.clone();
        Blur::default().frame(SIZE, &mut flat, 7.7);
        assert!(
            apart(&flat, &own) < 1.0 && flat.iter().zip(&own).all(|(a, b)| a.abs_diff(*b) <= 1)
        );
    }

    /// A flash is brightest at the cut and dies away; it lets light into what
    /// is bright and leaves black black, and it is over when it says it is.
    #[test]
    fn a_flash_dies_away_and_leaves_what_is_dark_dark() {
        let half = held(SIZE, |x, _| if x < 160 { 16 } else { 120 }, (128, 128));
        let film = drawn(Transition::Flash, 11, hills(SIZE), &half);
        let side = |frame: &[u8], from: usize| {
            let rows = luma(frame, SIZE).chunks(SIZE.0);
            mean(
                &rows
                    .flat_map(|row| row[from..from + 60].to_vec())
                    .collect::<Vec<_>>(),
            )
        };
        let bright: Vec<f64> = film.iter().map(|frame| side(frame, 250)).collect();
        assert!(bright[0] > 215.0, "{bright:.0?}");
        assert!(
            bright.windows(2).all(|two| two[1] <= two[0] + 0.01),
            "{bright:.0?}"
        );
        assert!((bright[10] - 120.0).abs() < 4.0, "{bright:.0?}");
        let steps: Vec<f64> = bright.windows(2).map(|two| two[0] - two[1]).collect();
        assert!(steps.iter().all(|step| *step < 35.0), "{steps:.0?}");
        assert!(steps[9] < 8.0, "it ends with a step: {steps:.0?}");
        assert!(
            film.iter().all(|frame| side(frame, 0) < 24.0),
            "black stays black"
        );
    }

    /// A white figure that fills the frame keeps its lines while it glows.
    #[test]
    fn a_glow_does_not_burn_a_bright_figure_away() {
        let figure = || held(SIZE, |x, _| if x % 32 < 4 { 110 } else { 215 }, (128, 128));
        let own = figure();
        for (at, frame) in drawn(Transition::Glow, 25, figure(), &own)
            .iter()
            .enumerate()
        {
            let row = &frame[90 * SIZE.0..][..SIZE.0];
            let (line, body) = (f64::from(row[162]), f64::from(row[178]));
            assert!(body - line > 35.0, "frame {at}: a line at {line} on {body}");
        }
    }

    #[test]
    fn a_dip_is_black_in_the_middle_and_nowhere_else() {
        let own = slope(SIZE);
        let film = drawn(Transition::Dip, 33, hills(SIZE), &own);
        let bright: Vec<f64> = film
            .iter()
            .map(|frame| mean(luma(frame, SIZE)) - 16.0)
            .collect();
        let black = bright.iter().filter(|light| **light < 0.6).count();
        assert!(
            (2..=6).contains(&black),
            "{black} black frames: {bright:.0?}"
        );
        assert!(bright[0] > 38.0 && bright[32] > 140.0, "{bright:.0?}");
    }

    /// The circle opens where the thought was, not in the middle.
    #[test]
    fn a_circle_opens_where_the_last_shot_ended_up() {
        let whole = shot(Window::WHOLE, Window::WHOLE, 2.0).of((0.8, 0.3));
        let before = drawer(picture(SIZE, |_, _| 60, |_, _| (128, 128)), SIZE, whole);
        let own = held(SIZE, |_, _| 200, (128, 128));
        let film = drawn(Transition::Iris, 24, before, &own);
        let at = |frame: &[u8], x: f64, y: f64| {
            frame[(y * 180.0) as usize * SIZE.0 + (x * 320.0) as usize]
        };
        let frame = &film[8];
        assert!(at(frame, 0.8, 0.3) > 195, "open there");
        for (x, y) in [(0.02, 0.98), (0.02, 0.02), (0.4, 0.9)] {
            assert!(at(frame, x, y) < 65, "not yet at {x}, {y}");
        }
    }

    /// The room goes first and who is in it stays.
    #[test]
    fn what_is_near_lingers() {
        let mut before = held(SIZE, |_, _| 60, (128, 128));
        let near = (0..64 * 36)
            .map(|k| if k % 64 < 32 { 0.95 } else { 0.05 })
            .collect();
        before.know(DepthMap::of(64, 36, near));
        let own = held(SIZE, |_, _| 200, (128, 128));
        let film = drawn(Transition::Linger, 30, before, &own);
        let frame = &film[12];
        let (near, far) = (frame[90 * 320 + 40], frame[90 * 320 + 280]);
        assert!(far > near + 50, "far {far}, near {near}");
    }

    #[test]
    fn ink_goes_its_way_and_reaches_everything() {
        let nodes = (82, 47);
        for way in WAYS {
            let reached = ink(nodes, way, 3);
            assert_ne!(reached, ink(nodes, way, 4), "another scene, another stroke");
            assert!(reached.iter().all(|at| (0.0..=1.0).contains(at)), "{way:?}");
            let side = |x: usize, y: usize| f64::from(reached[y * 82 + x]);
            let across = |from: usize, to: usize, at: &dyn Fn(usize) -> f64| {
                (from..to).map(at).sum::<f64>() / (to - from) as f64
            };
            let (first, last) = match way {
                Way::Left => (
                    across(0, 46, &|y| side(80, y)),
                    across(0, 46, &|y| side(1, y)),
                ),
                Way::Right => (
                    across(0, 46, &|y| side(1, y)),
                    across(0, 46, &|y| side(80, y)),
                ),
                Way::Up => (
                    across(0, 81, &|x| side(x, 45)),
                    across(0, 81, &|x| side(x, 1)),
                ),
                Way::Down => (
                    across(0, 81, &|x| side(x, 1)),
                    across(0, 81, &|x| side(x, 45)),
                ),
            };
            assert!(
                first < 0.3 && last > 0.7,
                "{way:?}: from {first:.2} to {last:.2}"
            );
        }
    }

    /// A tall frame, a square one, a tiny one; a transition of one frame and of
    /// two, as a very short scene has.
    #[test]
    fn every_transition_is_drawn_in_any_shape_and_length() {
        for size in [(64, 36), (36, 64), (48, 48), (640, 360)] {
            for kind in all() {
                for frames in [1, 2, 9] {
                    let film = drawn(kind, frames, hills(size), &slope(size));
                    assert_eq!(film.len(), frames as usize, "{kind:?} at {size:?}");
                }
            }
        }
    }

    /// One that shows the scene before is only a cut when there is none.
    #[test]
    fn without_the_scene_before_there_is_only_a_cut() {
        let own = slope(SIZE);
        for kind in all() {
            let cut = Cut::new(kind, 12, None, &own, 1);
            assert_eq!(cut.is_none(), kind.needs_previous(), "{kind:?}");
            assert!(Cut::new(kind, 0, Some(hills(SIZE)), &own, 1).is_none());
        }
    }

    /// D-259. A glide is one move: each picture goes left by its own amount, the
    /// second is over the first by as much as it has come, and past the end of
    /// the first there is nothing but the second.
    #[test]
    fn a_glide_carries_both_pictures_the_same_way() {
        // A dark picture and a bright one, each with a bar down it.
        let bar = |at: usize, of: u8, under: u8| {
            held(
                SIZE,
                move |x, _| if x.abs_diff(at) < 5 { of } else { under },
                (128, 128),
            )
        };
        let own = bar(160, 230, 120);
        let film = drawn(Transition::Glide, 10, bar(160, 20, 60), &own);
        let (mut left, mut came) = (Vec::new(), Vec::new());
        for frame in &film {
            let row = &frame[..SIZE.0];
            assert!(luma(frame, SIZE).chunks(SIZE.0).all(|other| other == row));
            // The middle of a bar is where the row is furthest from what is on
            // both sides of it.
            let edge = |x: &usize| {
                let side = f64::from(row[x - 9]) + f64::from(row[x + 9]);
                f64::from(row[*x]) - side / 2.0
            };
            let light = (12..SIZE.0 - 12).max_by(|a, b| edge(a).total_cmp(&edge(b)));
            let light = light.expect("a row");
            came.push(light - 4);
            // The dark one is ahead of it, until it has gone under.
            let dark = (24..light - 24).min_by(|a, b| edge(a).total_cmp(&edge(b)));
            left.extend(dark.filter(|x| edge(x) < -12.0).map(|x| x + 4));
        }
        assert!(left.len() >= 3, "{left:?} {came:?}");
        // By then it has gone past the edge of the frame.
        left.truncate(3);
        for bars in [&left, &came] {
            assert!(bars.windows(2).all(|two| two[1] <= two[0]), "{bars:?}");
        }
        // Both by as much, 0.5625 of the frame apart.
        for (dark, light) in left.iter().zip(&came) {
            assert!((light - dark).abs_diff(180) <= 2, "{left:?} {came:?}");
        }
        let rests = *came.last().expect("some");
        assert!(rests.abs_diff(160) <= 1, "it comes to rest at {rests}");
        let steps: Vec<usize> = came.windows(2).map(|two| two[0] - two[1]).collect();
        assert!(
            steps.windows(2).all(|two| two[1] <= two[0]),
            "slower and slower"
        );
        // The right of the frame, where the first has left, is all the second.
        let middle = &film[4][SIZE.0 - 30..SIZE.0];
        assert!(middle.iter().all(|px| px.abs_diff(120) <= 2), "{middle:?}");
    }

    /// D-259. Out of black: nothing for four frames, then the picture, and more
    /// of it in every frame.
    #[test]
    fn dawn_is_black_and_then_light() {
        let own = slope(SIZE);
        let film = drawn(Transition::Dawn, 19, hills(SIZE), &own);
        let light: Vec<f64> = film.iter().map(|frame| mean(luma(frame, SIZE))).collect();
        for (at, light) in light.iter().take(4).enumerate() {
            assert!((light - 16.0).abs() < 0.6, "frame {at}: {light}");
        }
        assert!(
            light[4..].windows(2).all(|two| two[1] > two[0]),
            "{light:?}"
        );
        let whole = mean(luma(&plain(&own, 0.0), SIZE));
        assert!(light[18] > 0.95 * whole, "{} of {whole}", light[18]);
        assert!(light.windows(2).all(|two| two[1] - two[0] < 0.2 * whole));
    }

    /// D-259. White is white, whatever the colour was, and none of it is none.
    #[test]
    fn whitening_ends_in_white() {
        let own = slope(SIZE);
        let plain = plain(&own, 0.0);
        let mut frame = plain.clone();
        whiten(SIZE, &mut frame, 1.0);
        assert_eq!(frame, plain);
        whiten(SIZE, &mut frame, 0.0);
        let (luma, colour) = frame.split_at(SIZE.0 * SIZE.1);
        assert!(luma.iter().all(|px| *px == 235) && colour.iter().all(|px| *px == 128));
    }
}
