//! Drawing a planned shot's frames (D-225, D-254).
//!
//! `zoompan` crops and scales. It cannot move one part of a picture against
//! another, turn, blur what goes by fast, or show the scene before going on
//! under a transition. So every frame of a planned Recap shot is drawn here:
//! the camera's window, the turn and the depth travel folded into one map per
//! frame, and the still sampled through it. The frames are handed to FFmpeg raw
//! for the colour tail and the encoder every other frame gets.
//!
//! - The still is enlarged once, by FFmpeg (Lanczos, graded), to the size the
//!   shot's closest frame needs, so no frame is enlarged a second time.
//! - A still with more in it than a frame can show has **smaller copies** too,
//!   and a wide view is drawn from those: skipping pixels of a large one makes
//!   thin lines crawl as the camera moves.
//! - What goes by fast is **blurred along its way**, as in a camera whose
//!   shutter is open for half of every frame. Without it a line crossing the
//!   screen in a second is seen as a row of separate lines.
//! - The map is worked out every fourth pixel and filled in between: it is
//!   smooth, and that is most of the work.
//!
//! Single-threaded on purpose, like the caption rasterizer: each scene runs
//! inside the worker pool, which already shares the cores out (D-076).

use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use spoonstill_core::geometry::{Fit, OutputSpec, SourceGeometry};
use spoonstill_core::living::{self, Living};
use spoonstill_core::motion;
use spoonstill_core::shot::{Light, Shot};
use spoonstill_core::story::Beat;
use spoonstill_core::window::Window;

use crate::backdrop::{Backdrop, Edges};
use crate::command::FfmpegCommand;
use crate::error::MediaError;
use crate::light;
use crate::living::{DepthMap, LivingShot};
use crate::tools::Tools;

/// The largest the still is ever enlarged to, as a multiple of the frame: a
/// little more than the closest a shot goes, so that a planner that asked for
/// more would get a soft picture and not run out of memory.
const MAX_CANVAS: f64 = 2.5;

/// How much smaller each copy of the still is than the one before.
const SMALLER: f64 = 1.5;

/// How many pixels of the still there may be to one of the frame before a
/// smaller copy is mixed in.
const DETAIL: f64 = 1.1;

/// The spacing, in output pixels, of the points the map is worked out at.
pub(crate) const STEP: usize = 4;

/// Exact fractional offsets within a [`STEP`]-wide block for luma
/// (`(x + 0.5) / 4 - floor(x / 4)`) and chroma (`(2x + 1) / 4 - floor(...)`).
pub(crate) const LUMA_FX: [f32; STEP] = [0.125, 0.375, 0.625, 0.875];
const CHROMA_FX: [f32; 2] = [0.25, 0.75];

/// How many pixels are sampled together (D-247): written as loops over
/// sixteen, the compiler uses the machine's vector instructions.
const RUN: usize = 16;

/// How much of a frame's time the shutter is open for.
pub(crate) const SHUTTER: f64 = 0.5;

/// How far something may go while it is open before it is blurred, and how far
/// apart the moments that are then averaged are, as shares of the frame's
/// width: three pixels and two at 1080p. And the most of them.
const SHARP: f64 = 1.0 / 600.0;
const APART: f64 = 1.0 / 900.0;
const MOST_MOMENTS: f64 = 16.0;

/// How long FFmpeg may take to enlarge one still.
const CANVAS_TIMEOUT: Duration = Duration::from_secs(60);

/// Buffers that drawing uses for every frame, so that it allocates none.
#[derive(Default)]
pub(crate) struct Scratch {
    /// Where the nodes are on the canvas as the shutter opens and as it closes.
    from: Nodes,
    to: Nodes,
    /// A row of each, and of the pixels between them.
    row: [Vec<f32>; 2],
    at: [Vec<f32>; 4],
    here: [Vec<f32>; 2],
    /// What the moments of a row come to so far, and one of them.
    sums: [Vec<f32>; 2],
    line: [Vec<u8>; 2],
}

/// A place on the canvas, in its own pixels, for every node of the map.
#[derive(Default)]
struct Nodes {
    x: Vec<f32>,
    y: Vec<f32>,
}

/// The still, enlarged and graded, as three planes.
#[derive(Debug)]
pub(crate) struct Canvas {
    width: usize,
    height: usize,
    y: Vec<u8>,
    u: Vec<u8>,
    v: Vec<u8>,
}

impl Canvas {
    /// The planes, each followed by a spare row and two pixels.
    ///
    /// A sample reads the pixel it falls on, the next one, and the two below.
    /// On the last row or column those run off the picture, where they count
    /// for nothing — the sample is exactly on the edge — but are still read.
    /// The spare pixels are what is read there, so [`sample_row`] needs no
    /// special case for an edge.
    fn new(width: usize, height: usize, y: Vec<u8>, u: Vec<u8>, v: Vec<u8>) -> Canvas {
        let spare = |mut plane: Vec<u8>, width: usize| {
            plane.resize(plane.len() + width + 2, 0);
            plane
        };
        Canvas {
            width,
            height,
            y: spare(y, width),
            u: spare(u, width / 2),
            v: spare(v, width / 2),
        }
    }

    /// The luma and both colours, each with its size, without the spare pixels.
    pub(crate) fn planes(&self) -> [(&[u8], usize, usize); 3] {
        let (w, h) = (self.width, self.height);
        let half = (w / 2, h / 2);
        [(&self.y, (w, h)), (&self.u, half), (&self.v, half)]
            .map(|(plane, (w, h))| (&plane[..w * h], w, h))
    }

    /// Draw what is at the edge of a part of it out to the edge of all of it, so
    /// that a pixel sampled across that edge has the picture on both sides. The
    /// part begins and ends on even pixels.
    fn drawn_out(&mut self, (x, y, w, h): (usize, usize, usize, usize)) {
        let all = (self.width, self.height);
        let halves = |(a, b): (usize, usize)| (a / 2, b / 2);
        for (plane, (wide, high), (x, y), (w, h)) in [
            (&mut self.y, all, (x, y), (w, h)),
            (&mut self.u, halves(all), halves((x, y)), halves((w, h))),
            (&mut self.v, halves(all), halves((x, y)), halves((w, h))),
        ] {
            for line in plane.chunks_exact_mut(wide).take(high).skip(y).take(h) {
                let (first, last) = (line[x], line[x + w - 1]);
                line[..x].fill(first);
                line[x + w..].fill(last);
            }
            for row in (0..y).chain(y + h..high) {
                let edge = row.clamp(y, y + h - 1) * wide;
                plane.copy_within(edge..edge + wide, row * wide);
            }
        }
    }

    /// The same picture, each pixel the average of what it covers.
    fn smaller(&self, width: usize, height: usize) -> Canvas {
        let (cw, ch) = (self.width / 2, self.height / 2);
        let half = (width / 2, height / 2);
        Canvas::new(
            width,
            height,
            shrunk(&self.y, (self.width, self.height), (width, height)),
            shrunk(&self.u, (cw, ch), half),
            shrunk(&self.v, (cw, ch), half),
        )
    }
}

/// A plane made smaller, each pixel the average of the ones it covers, a pixel
/// covered in part counting in part.
#[allow(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss
)]
fn shrunk(plane: &[u8], (w, h): (usize, usize), (to_w, to_h): (usize, usize)) -> Vec<u8> {
    // Which pixels each one covers along one side, and how much of each.
    let covers = |from: usize, to: usize| -> Vec<(usize, Vec<f32>)> {
        let each = from as f64 / to as f64;
        (0..to)
            .map(|k| {
                let (start, end) = (k as f64 * each, (k + 1) as f64 * each);
                let first = start as usize;
                let last = (end.ceil() as usize).min(from);
                let share = |p: usize| {
                    let covered = end.min((p + 1) as f64) - start.max(p as f64);
                    (covered.max(0.0) / each) as f32
                };
                (first, (first..last).map(share).collect())
            })
            .collect()
    };
    let (across, down) = (covers(w, to_w), covers(h, to_h));
    let mut out = Vec::with_capacity(to_w * to_h);
    let mut sums = vec![0f32; w];
    for (first, shares) in &down {
        sums.fill(0.0);
        for (row, share) in shares.iter().enumerate() {
            let line = &plane[(first + row) * w..][..w];
            for (sum, px) in sums.iter_mut().zip(line) {
                *sum += share * f32::from(*px);
            }
        }
        out.extend(across.iter().map(|(first, shares)| {
            let covered = sums[*first..].iter().zip(shares);
            (covered.map(|(sum, share)| sum * share).sum::<f32>() + 0.5) as u8
        }));
    }
    out
}

/// The reference's vignette (D-224) for one size of frame: how much of its
/// light each pixel keeps, of 255.
pub(crate) struct Vignette {
    width: usize,
    height: usize,
    luma: Vec<u8>,
    /// Both colours', which are the same.
    chroma: Vec<u8>,
}

/// Black, and no colour: what the vignette takes the planes toward.
const BLACK: u16 = 16;
const NEUTRAL: u16 = 128;

impl Vignette {
    fn new(width: usize, height: usize) -> Vignette {
        let plane = |w: usize, h: usize| -> Vec<u8> {
            #[allow(clippy::cast_precision_loss)]
            let kept = |x: usize, y: usize| {
                255.0 * motion::vignette(x as f64, y as f64, w as f64, h as f64)
            };
            // The fraction is cut off, as FFmpeg's `geq` cuts it.
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            (0..w * h).map(|k| kept(k % w, k / w) as u8).collect()
        };
        Vignette {
            width,
            height,
            luma: plane(width, height),
            chroma: plane(width / 2, height / 2),
        }
    }

    /// The one for this size: worked out once, and kept while the frames stay
    /// that size, because every scene of a film has the same one.
    pub(crate) fn for_size(width: usize, height: usize) -> Arc<Vignette> {
        static LAST: Mutex<Option<Arc<Vignette>>> = Mutex::new(None);
        let mut last = LAST.lock().unwrap_or_else(PoisonError::into_inner);
        match &*last {
            Some(kept) if (kept.width, kept.height) == (width, height) => Arc::clone(kept),
            _ => Arc::clone(last.insert(Arc::new(Vignette::new(width, height)))),
        }
    }

    /// Lay it over a frame: the last thing done to one, after the transition,
    /// because it belongs to the lens and not to either picture.
    pub(crate) fn over(&self, frame: &mut [u8]) {
        let (luma, chroma) = frame.split_at_mut(self.width * self.height);
        let (cb, cr) = chroma.split_at_mut(self.chroma.len());
        darken(luma, &self.luma, BLACK);
        darken(cb, &self.chroma, NEUTRAL);
        darken(cr, &self.chroma, NEUTRAL);
    }
}

/// Darken pixels by the vignette's: each value moved toward `toward`, keeping
/// `kept` 255ths of its distance, the fraction cut off.
///
/// In whole numbers, which sixteen bits hold: the sum is a share of 255
/// between two bytes, so at most 255², and dividing it by 255 is the two
/// additions and shifts below — exact for every number under 65 535.
fn darken(line: &mut [u8], kept: &[u8], toward: u16) {
    for (px, kept) in line.iter_mut().zip(kept) {
        let kept = u16::from(*kept);
        let of_255 = u16::from(*px) * kept + toward * (255 - kept);
        #[allow(clippy::cast_possible_truncation)]
        {
            *px = ((of_255 + 1 + (of_255 >> 8)) >> 8) as u8;
        }
    }
}

/// The two edges a panel (D-240) has inside the canvas.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Beside {
    /// Left and right of a panel narrower than the frame.
    Across,
    /// Above and below one that is wider.
    Down,
}

/// How much of the depth travel the point `v` of the way across a panel
/// takes: all of it well inside, none at the edge or beyond it, and level at
/// both ends so that nothing bends where it starts.
fn hold(v: f32) -> f32 {
    #[allow(clippy::cast_possible_truncation)]
    let t = (v.min(1.0 - v) / living::PANEL_HOLD as f32).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// What a camera sees at one moment.
#[derive(Debug, Clone, Copy)]
pub(crate) struct View {
    /// The part of the canvas in the frame.
    window: Window,
    /// The turn, in degrees.
    angle: f64,
    /// Where the near parts are.
    depth: living::Depth,
    /// Which panel of a page is being told (D-255).
    light: Light,
}

impl View {
    /// The same view `times` closer, with one place of the screen staying
    /// where it is. From further back (below 1) there may be no picture at the
    /// edges, and what is there is mirrored.
    pub(crate) fn zoomed(&self, times: f64, (x, y): (f64, f64)) -> View {
        let own = self.window;
        let w = own.w / times;
        View {
            window: Window {
                w,
                x: own.x + (x - 0.5) * (own.w - w),
                y: own.y + (y - 0.5) * (own.w - w),
            },
            ..*self
        }
    }

    /// What it sees half way from here to another view.
    fn halfway(&self, other: &View) -> View {
        let mid = |a: f64, b: f64| f64::midpoint(a, b);
        let (a, b) = (self, other);
        View {
            window: a.window.toward(&b.window, 0.5),
            angle: mid(a.angle, b.angle),
            depth: living::Depth {
                sx: mid(a.depth.sx, b.depth.sx),
                sy: mid(a.depth.sy, b.depth.sy),
                grow: mid(a.depth.grow, b.depth.grow),
            },
            light: b.light,
        }
    }

    /// Where a place of the canvas is on the screen, 0 to 1 when it is on it.
    pub(crate) fn on_screen(&self, (x, y): (f64, f64)) -> (f64, f64) {
        let Window { w, x: cx, y: cy } = self.window;
        ((x - cx) / w + 0.5, (y - cy) / w + 0.5)
    }
}

/// The part of a picture that fills the frame, in fractions of the picture: how
/// far in it begins, across and down, and how wide and high it is. The two are
/// the shapes of the picture and of the frame, width over height.
#[allow(clippy::cast_possible_truncation)]
fn cover_crop(source: SourceGeometry, picture: f64, frame: f64) -> [f32; 4] {
    let (left, top) = source.off_the_middle().unwrap_or((0.5, 0.5));
    if picture > frame {
        let w = (frame / picture) as f32;
        [(1.0 - w) * left as f32, 0.0, w, 1.0]
    } else {
        let h = (picture / frame) as f32;
        [0.0, (1.0 - h) * top as f32, 1.0, h]
    }
}

/// One shot, ready to draw what it looks like at any moment.
#[derive(Debug)]
pub(crate) struct Drawer {
    /// The still, and then its smaller copies, if it has more in it than a
    /// frame can show.
    canvases: Vec<Canvas>,
    /// How many pixels across there is something to see in, on the first.
    detail: f64,
    depth: Option<DepthMap>,
    living: Living,
    shot: Shot,
    fps: f64,
    out_w: usize,
    out_h: usize,
    /// Where the canvas sits in the whole picture, as fractions: the
    /// cover-fit crop, or for a panel (D-240) the canvas around it.
    crop: [f32; 4],
    /// Which way a panel leaves room beside it: across, or down.
    beside: Option<Beside>,
    /// The corners of the panels of a page, on the canvas, in the order the
    /// shot counts them in (D-255).
    panels: Vec<Vec<(f64, f64)>>,
    /// What is behind the picture and stays there, for a Story shot (D-259).
    /// What is behind any other is part of its canvas.
    backdrop: Option<Backdrop>,
    /// What the picture does once in the scene.
    beat: Option<Beat>,
}

/// How a still is made into what a shot is drawn from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Finish {
    /// Graded, and with what is around it on the canvas: the Recap camera's.
    Graded,
    /// As it is, over a background that stays: the Story camera's (D-259).
    AsItIs,
}

impl Drawer {
    /// Enlarge the still, and read its map if it has one.
    ///
    /// # Errors
    ///
    /// The map cannot be read, or FFmpeg cannot enlarge the still.
    pub(crate) fn new(
        tools: &Tools,
        image: &Path,
        source: SourceGeometry,
        (output, fit, finish): (OutputSpec, Fit, Finish),
        shot: Shot,
        living_shot: Option<&LivingShot>,
    ) -> Result<Drawer, MediaError> {
        let depth = living_shot
            .map(|shot| {
                let map = DepthMap::read(&shot.depth);
                map.map(|map| map.still(&shot.still, shot.living.focus))
            })
            .transpose()?;
        let living = living_shot.map_or(Living::FLAT, |shot| shot.living);
        let (out_w, out_h) = (f64::from(output.width()), f64::from(output.height()));
        let turned = living::turn_cover(living.most_turned(), out_w / out_h);
        let scale = (shot.closest() * turned).clamp(1.0, MAX_CANVAS);
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let even = |v: f64| ((v / 2.0).ceil() as u32 * 2).max(2);
        let (cw, ch) = (even(out_w * scale), even(out_h * scale));
        let filter = match finish {
            Finish::Graded => motion::drawn_canvas_filter(source, output, fit, cw, ch),
            Finish::AsItIs => motion::picture_canvas_filter(source, output, fit, cw, ch),
        };
        let mut first = canvas(tools, image, &filter, cw, ch)?;

        let panel = source.panel(&output, fit);
        let backdrop = (finish == Finish::AsItIs).then(|| {
            let part = panel.map_or((0, 0, cw, ch), |panel| panel.pixels(cw, ch));
            let (x, y, w, h) = part;
            first.drawn_out((x as usize, y as usize, w as usize, h as usize));
            let (across, down) = (f64::from(cw), f64::from(ch));
            let picture = [
                f64::from(x) / across,
                f64::from(y) / down,
                f64::from(x + w) / across,
                f64::from(y + h) / down,
            ];
            let size = (output.width() as usize, output.height() as usize);
            Backdrop::behind(&first, picture, size)
        });
        let (num, den) = source.sar();
        let wide = f64::from(source.width()) * f64::from(num) / f64::from(den);
        let high = f64::from(source.height());
        // The still's own pixels across the canvas: all there is to see on it.
        let detail = match panel {
            Some(panel) => (wide / panel.width).max(high / panel.height * out_w / out_h),
            None => wide.min(high * out_w / out_h),
        };
        let detail = detail.min(f64::from(cw));
        let mut canvases = vec![first];
        let mut across = detail / SMALLER;
        while across * SMALLER > DETAIL * out_w {
            let size = (even(across) as usize, even(across * out_h / out_w) as usize);
            let next = canvases[canvases.len() - 1].smaller(size.0, size.1);
            canvases.push(next);
            across /= SMALLER;
        }

        #[allow(clippy::cast_possible_truncation)]
        let crop = if let Some(panel) = panel {
            let (x, y, w, h) = panel.pixels(cw, ch);
            let share = |v: u32, of: u32| (f64::from(v) / f64::from(of)) as f32;
            [-share(x, w), -share(y, h), share(cw, w), share(ch, h)]
        } else {
            cover_crop(source, wide / high, out_w / out_h)
        };
        Ok(Drawer {
            canvases,
            detail,
            depth,
            living,
            shot,
            fps: f64::from(output.fps()),
            out_w: output.width() as usize,
            out_h: output.height() as usize,
            crop,
            beside: panel.map(|panel| {
                if panel.width < 1.0 {
                    Beside::Across
                } else {
                    Beside::Down
                }
            }),
            panels: Vec::new(),
            backdrop,
            beat: None,
        })
    }

    /// The same, doing something once on the way (D-259).
    pub(crate) fn with_beat(mut self, beat: Option<Beat>) -> Drawer {
        self.beat = beat;
        self
    }

    /// How much of the frame is white, `seconds` into the shot.
    pub(crate) fn white(&self, seconds: f64) -> f64 {
        self.beat.map_or(0.0, |beat| beat.white(seconds))
    }

    /// The same, of a page: these are the corners of its panels, on the canvas.
    pub(crate) fn with_panels(mut self, panels: &[Vec<(f64, f64)>]) -> Drawer {
        self.panels = panels.to_vec();
        self
    }

    /// How many pixels wide and high a frame is.
    pub(crate) fn size(&self) -> (usize, usize) {
        (self.out_w, self.out_h)
    }

    /// The shot it draws.
    pub(crate) fn shot(&self) -> &Shot {
        &self.shot
    }

    /// The canvas it draws from and how many smaller ones, for the log.
    pub(crate) fn describe(&self) -> String {
        let first = &self.canvases[0];
        let more = self.canvases.len() - 1;
        format!("{}x{}+{more}", first.width, first.height)
    }

    /// Give it a depth, for a test.
    #[cfg(test)]
    pub(crate) fn know(&mut self, depth: DepthMap) {
        self.depth = Some(depth);
    }

    /// What the camera sees `seconds` into the shot.
    pub(crate) fn view(&self, seconds: f64) -> View {
        let share = seconds / self.shot.seconds();
        let window = self.shot.at(seconds);
        let angle = self.living.angle(share);
        #[allow(clippy::cast_precision_loss)]
        let (w, h) = (self.out_w as f64, self.out_h as f64);
        let view = View {
            // The turned frame's corners are then where the straight one's were.
            window: Window {
                w: window.w / living::turn_cover(angle, w / h),
                ..window
            },
            angle,
            depth: self.living.at(&window, share, w),
            light: self.shot.light(seconds),
        };
        let Some(pose) = self.beat.and_then(|beat| beat.pose(seconds)) else {
            return view;
        };
        let mut view = view.zoomed(pose.zoom, (0.5, 0.5));
        view.window.x -= pose.aside.0 * view.window.w;
        view.window.y -= pose.aside.1 * view.window.w;
        view
    }

    /// Draw the frame `seconds` into the shot, as `yuv420p`: what the shutter
    /// sees while it is open around that moment.
    pub(crate) fn frame(&self, seconds: f64, out: &mut [u8], scratch: &mut Scratch) {
        let half = SHUTTER / 2.0 / self.fps;
        let (opens, closes) = (seconds - half, seconds + half);
        if self.shot.cuts_within(opens, closes) {
            let view = self.view(seconds);
            return self.draw(&view, &view, out, scratch);
        }
        self.draw(&self.view(opens), &self.view(closes), out, scratch);
    }

    /// How far, at most, a place on the screen goes from one view to another,
    /// in pixels of the frame. It is one of the corners that goes the furthest.
    fn goes(&self, from: &View, to: &View) -> f64 {
        #[allow(clippy::cast_precision_loss)]
        let (w, h) = (self.out_w as f64, self.out_h as f64);
        let corners = [(0.0, 0.0), (w, 0.0), (0.0, h), (w, h)];
        let far = corners.map(|(x, y)| {
            let (a, b) = (self.place(from, x, y), self.place(to, x, y));
            f64::hypot((a.0 - b.0) * w, (a.1 - b.1) * h) / from.window.w.min(to.window.w)
        });
        far.into_iter().fold(0.0, f64::max)
    }

    /// Where on the canvas, as fractions of it, a pixel of the frame is.
    #[inline(always)]
    fn place(&self, view: &View, x: f64, y: f64) -> (f64, f64) {
        #[allow(clippy::cast_precision_loss)]
        let (w, h) = (self.out_w as f64, self.out_h as f64);
        let (sin, cos) = view.angle.to_radians().sin_cos();
        let (a, b) = (x - w / 2.0, y - h / 2.0);
        let (a, b) = (a * cos - b * sin, a * sin + b * cos);
        let Window {
            w: seen,
            x: cx,
            y: cy,
        } = view.window;
        (cx + a * seen / w, cy + b * seen / h)
    }

    /// Where in the frame, in its pixels, a place of the canvas is seen: what
    /// [`Drawer::place`] does, the other way.
    fn seen_at(&self, view: &View, (u, v): (f64, f64)) -> (f64, f64) {
        #[allow(clippy::cast_precision_loss)]
        let (w, h) = (self.out_w as f64, self.out_h as f64);
        let (sin, cos) = view.angle.to_radians().sin_cos();
        let Window { w: seen, x, y } = view.window;
        let (a, b) = ((u - x) * w / seen, (v - y) * h / seen);
        (w / 2.0 + a * cos + b * sin, h / 2.0 - a * sin + b * cos)
    }

    /// How many nodes the map has across and down: one past the edge, so that
    /// every pixel has one on both sides.
    pub(crate) fn nodes(&self) -> (usize, usize) {
        (self.out_w / STEP + 2, self.out_h / STEP + 2)
    }

    /// Where on the canvas what is seen at every node is.
    fn map(&self, view: &View, nodes: &mut Nodes) {
        let (gw, gh) = self.nodes();
        nodes.x.resize(gw * gh, 0.0);
        nodes.y.resize(gw * gh, 0.0);
        let first = &self.canvases[0];
        #[allow(clippy::cast_precision_loss)]
        let (cw, ch) = (first.width as f64, first.height as f64);
        #[allow(clippy::cast_precision_loss)]
        let (half_w, half_h) = (self.out_w as f64 / 2.0, self.out_h as f64 / 2.0);
        // The pieces of [`Drawer::place`] that are the same for every node.
        let (sin, cos) = view.angle.to_radians().sin_cos();
        let Window { w: seen, x, y } = view.window;
        let (per_x, per_y) = (seen / (2.0 * half_w), seen / (2.0 * half_h));
        let place = |px: f64, py: f64| {
            let (a, b) = (px - half_w, py - half_h);
            (
                x + (a * cos - b * sin) * per_x,
                y + (a * sin + b * cos) * per_y,
            )
        };
        let [x0, y0, fw, fh] = self.crop;
        #[allow(clippy::cast_possible_truncation)]
        let (focus, clip) = (self.living.focus as f32, living::DEPTH_CLIP as f32);
        let d = view.depth;

        for gy in 0..gh {
            #[allow(clippy::cast_precision_loss)]
            let py = (gy * STEP) as f64;
            for gx in 0..gw {
                #[allow(clippy::cast_precision_loss)]
                let px = (gx * STEP) as f64;
                let (mut u, mut v) = place(px, py);
                if let Some(depth) = &self.depth {
                    #[allow(clippy::cast_possible_truncation)]
                    let (dx, dy) = (x0 + u as f32 * fw, y0 + v as f32 * fh);
                    let share = match self.beside {
                        None => 1.0,
                        Some(Beside::Across) => hold(dx),
                        Some(Beside::Down) => hold(dy),
                    };
                    // The blur beside a panel does not travel, so what its
                    // depth would be is not looked up.
                    if share > 0.0 {
                        let near = (depth.at(dx, dy) - focus).clamp(-clip, clip);
                        let near = f64::from(share * near);
                        let ox = near * (-d.sx - d.grow * (px - half_w));
                        let oy = near * (-d.sy - d.grow * (py - half_h));
                        (u, v) = place(px + ox, py + oy);
                    }
                }
                #[allow(clippy::cast_possible_truncation)]
                {
                    nodes.x[gy * gw + gx] = (u * cw) as f32;
                    nodes.y[gy * gw + gx] = (v * ch) as f32;
                }
            }
        }
    }

    /// How near what is seen at every node is, 0 far to 1 near; nothing when
    /// the picture's depth is not known.
    pub(crate) fn nearness(&self, view: &View) -> Option<Vec<f32>> {
        let depth = self.depth.as_ref()?;
        let (gw, gh) = self.nodes();
        let [x0, y0, fw, fh] = self.crop;
        let mut near = Vec::with_capacity(gw * gh);
        for gy in 0..gh {
            for gx in 0..gw {
                #[allow(clippy::cast_precision_loss)]
                let (u, v) = self.place(view, (gx * STEP) as f64, (gy * STEP) as f64);
                #[allow(clippy::cast_possible_truncation)]
                near.push(depth.at(x0 + u as f32 * fw, y0 + v as f32 * fh));
            }
        }
        Some(near)
    }

    /// Which of the canvases a view this wide is drawn from, and how much of
    /// the next smaller one is in it.
    fn canvas_for(&self, w: f64) -> (usize, f32) {
        #[allow(clippy::cast_precision_loss)]
        let too_much = self.detail * w / (self.out_w as f64 * DETAIL);
        let last = self.canvases.len() - 1;
        if last == 0 || too_much <= 1.0 {
            return (0, 0.0);
        }
        let down = too_much.ln() / SMALLER.ln();
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let which = down as usize;
        if which >= last {
            return (last, 0.0);
        }
        #[allow(clippy::cast_possible_truncation)]
        let more = down.fract() as f32;
        (which, more)
    }

    /// Draw what is seen from one view to another, `yuv420p`: one picture when
    /// nothing goes far, and the average of several along the way when it does.
    ///
    /// # Panics
    ///
    /// When `out` is not a frame long.
    pub(crate) fn draw(&self, from: &View, to: &View, out: &mut [u8], scratch: &mut Scratch) {
        let (w, h) = (self.out_w, self.out_h);
        assert_eq!(out.len(), w * h * 3 / 2);
        #[allow(clippy::cast_precision_loss)]
        let goes = self.goes(from, to) / w as f64;
        let moments = if goes < SHARP {
            1.0
        } else {
            (goes / APART).ceil().clamp(2.0, MOST_MOMENTS)
        };
        if moments < 2.0 {
            // Half way between them, where the middle of several would be: a
            // picture that begins to go fast must not step.
            self.map(&from.halfway(to), &mut scratch.from);
        } else {
            self.map(from, &mut scratch.from);
            self.map(to, &mut scratch.to);
        }

        // From which canvases, and how much of the row each moment of each is.
        let (which, more) = self.canvas_for((from.window.w * to.window.w).sqrt());
        let layers = [(which, 1.0 - more), (which + 1, more)];
        let layers = &layers[..if more > 0.0 { 2 } else { 1 }];
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let rows = Rows {
            drawer: self,
            layers,
            moments: moments as usize,
        };

        let (luma, chroma) = out.split_at_mut(w * h);
        let (cb, cr) = chroma.split_at_mut((w / 2) * (h / 2));
        for (y, line) in luma.chunks_exact_mut(w).enumerate() {
            rows.draw(y / STEP, LUMA_FX[y % STEP], LUMA_FX, scratch, [line]);
        }
        let half = w / 2;
        for (y, (cb, cr)) in (cb.chunks_exact_mut(half).zip(cr.chunks_exact_mut(half))).enumerate()
        {
            rows.draw(y / 2, CHROMA_FX[y % 2], CHROMA_FX, scratch, [cb, cr]);
        }
        if let Some(backdrop) = &self.backdrop {
            let [left, top, right, bottom] = backdrop.picture();
            let edges = |view: &View| -> Edges {
                let (a, b) = (
                    self.seen_at(view, (left, top)),
                    self.seen_at(view, (right, bottom)),
                );
                [a.0, a.1, b.0, b.1]
            };
            backdrop.around(out, edges(from), edges(to));
        }
        if !self.panels.is_empty() {
            let view = from.halfway(to);
            let corners = |panel: &Vec<(f64, f64)>| {
                let corners = panel.iter().map(|at| self.seen_at(&view, *at));
                corners.collect()
            };
            let panels: Vec<Vec<(f64, f64)>> = self.panels.iter().map(corners).collect();
            light::over(out, (w, h), &panels, view.light);
        }
    }
}

/// How the rows of one frame are drawn.
struct Rows<'a> {
    drawer: &'a Drawer,
    /// Which canvases, and how much of each.
    layers: &'a [(usize, f32)],
    /// How many moments between the two maps are averaged.
    moments: usize,
}

impl Rows<'_> {
    /// Draw one row: the luma's, or both colours', which fall on the same
    /// places.
    ///
    /// `node` is the row of the map above it, `down` how far it is to the next,
    /// and `along` the same for the pixels between two nodes.
    fn draw<const N: usize, const PLANES: usize>(
        &self,
        node: usize,
        down: f32,
        along: [f32; N],
        scratch: &mut Scratch,
        mut lines: [&mut [u8]; PLANES],
    ) {
        let (gw, _) = self.drawer.nodes();
        let wide = lines[0].len();
        let Scratch {
            from,
            to,
            row: [nodes, _],
            at,
            here: [here_x, here_y],
            sums,
            line: drawn,
        } = scratch;
        // Where every pixel of it is, as the shutter opens and as it closes.
        let moves = self.moments > 1;
        for (k, map) in [&from.x, &from.y, &to.x, &to.y].into_iter().enumerate() {
            if k > 1 && !moves {
                break;
            }
            nodes.resize(gw, 0.0);
            let (above, below) = (&map[node * gw..][..gw], &map[(node + 1) * gw..][..gw]);
            for ((node, above), below) in nodes.iter_mut().zip(above).zip(below) {
                *node = above + (below - above) * down;
            }
            at[k].resize(wide, 0.0);
            positions(nodes, along, &mut at[k]);
        }
        here_x.resize(wide, 0.0);
        here_y.resize(wide, 0.0);

        let first = &self.drawer.canvases[0];
        let chroma = PLANES == 2;
        let alone = self.moments == 1 && self.layers.len() == 1;
        for sum in &mut sums[..PLANES] {
            sum.clear();
            sum.resize(wide, 0.0);
        }
        for (which, share) in self.layers {
            let canvas = &self.drawer.canvases[*which];
            let (cw, ch) = if chroma {
                (canvas.width / 2, canvas.height / 2)
            } else {
                (canvas.width, canvas.height)
            };
            #[allow(clippy::cast_precision_loss)]
            let (per_x, per_y) = (
                cw as f32 / first.width as f32,
                ch as f32 / first.height as f32,
            );
            #[allow(clippy::cast_precision_loss)]
            let (max_x, max_y) = ((cw - 1) as f32, (ch - 1) as f32);
            #[allow(clippy::cast_precision_loss)]
            let each = share / self.moments as f32;
            for moment in 0..self.moments {
                #[allow(clippy::cast_precision_loss)]
                let when = (moment as f32 + 0.5) / self.moments as f32;
                for (here, k, per) in [(&mut *here_x, 0, per_x), (&mut *here_y, 1, per_y)] {
                    if moves {
                        for ((here, a), b) in here.iter_mut().zip(&at[k]).zip(&at[k + 2]) {
                            *here = (a + (b - a) * when) * per - 0.5;
                        }
                    } else {
                        for (here, a) in here.iter_mut().zip(&at[k]) {
                            *here = a * per - 0.5;
                        }
                    }
                }
                mirror(here_x, max_x);
                mirror(here_y, max_y);
                let planes: [&[u8]; 2] = if chroma {
                    [&canvas.u, &canvas.v]
                } else {
                    [&canvas.y, &canvas.y]
                };
                if alone {
                    for (plane, line) in planes.iter().zip(&mut lines) {
                        sample_row(cw, ch, here_x, here_y, plane, line);
                    }
                    return;
                }
                for ((plane, sum), drawn) in
                    planes.iter().zip(&mut *sums).zip(&mut *drawn).take(PLANES)
                {
                    drawn.resize(wide, 0);
                    sample_row(cw, ch, here_x, here_y, plane, drawn);
                    for (sum, px) in sum.iter_mut().zip(&*drawn) {
                        *sum += each * f32::from(*px);
                    }
                }
            }
        }
        for (line, sum) in lines.iter_mut().zip(&*sums) {
            for (px, sum) in line.iter_mut().zip(sum) {
                #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                {
                    *px = (sum + 0.5) as u8;
                }
            }
        }
    }
}

/// Fold the places past either end of a line back onto it: the near parts of a
/// picture that travel look a few pixels past its edge, and a transition far
/// past it. Holding the last pixel instead draws it out into a streak.
fn mirror(at: &mut [f32], max: f32) {
    for at in at {
        *at = max - (max - at.abs()).abs();
    }
}

/// The still, put by FFmpeg on a `width` by `height` canvas.
fn canvas(
    tools: &Tools,
    image: &Path,
    filter: &str,
    width: u32,
    height: u32,
) -> Result<Canvas, MediaError> {
    let mut command = FfmpegCommand::new(tools.ffmpeg());
    command
        .args(["-hide_banner", "-nostats", "-loglevel", "error"])
        .input(image)
        .arg("-vf")
        .arg(filter)
        .args(["-frames:v", "1", "-f", "rawvideo", "-"]);
    let finished = command.spawn()?.wait_until(CANVAS_TIMEOUT)?.ok()?;
    let (w, h) = (width as usize, height as usize);
    let want = w * h * 3 / 2;
    if finished.stdout.len() != want {
        return Err(MediaError::UnusableInput {
            path: image.to_path_buf(),
            detail: format!(
                "enlarged to {} bytes, not the {want} of a {width}x{height} picture",
                finished.stdout.len()
            ),
        });
    }
    let mut bytes = finished.stdout;
    let v = bytes.split_off(w * h + (w / 2) * (h / 2));
    let u = bytes.split_off(w * h);
    Ok(Canvas::new(w, h, bytes, u, v))
}

/// Where each pixel of a row is, along one axis: `along` is how far each of a
/// block's pixels is from one node of the map to the next.
#[inline(always)]
pub(crate) fn positions<const N: usize>(nodes: &[f32], along: [f32; N], out: &mut [f32]) {
    let mut blocks = out.chunks_exact_mut(N);
    let mut steps = nodes.windows(2);
    for (block, step) in (&mut blocks).zip(&mut steps) {
        let by = step[1] - step[0];
        for (at, far) in block.iter_mut().zip(along) {
            *at = step[0] + by * far;
        }
    }
    if let Some(step) = steps.next() {
        let by = step[1] - step[0];
        for (at, far) in blocks.into_remainder().iter_mut().zip(along) {
            *at = step[0] + by * far;
        }
    }
}

/// Sample a row of pixels from one of a [`Canvas`]'s planes, `w` by `h` and the
/// spare row after them, bilinearly, with the edges held.
fn sample_row(w: usize, h: usize, xs: &[f32], ys: &[f32], plane: &[u8], line: &mut [u8]) {
    let (runs_x, rest_x) = xs.as_chunks::<RUN>();
    let (runs_y, rest_y) = ys.as_chunks::<RUN>();
    let (lines, rest) = line.as_chunks_mut::<RUN>();
    for ((x, y), out) in runs_x.iter().zip(runs_y).zip(lines) {
        *out = Falls::on(w, h, x, y).sample(plane, w);
    }
    if !rest_x.is_empty() {
        let (mut x, mut y) = ([0f32; RUN], [0f32; RUN]);
        x[..rest_x.len()].copy_from_slice(rest_x);
        y[..rest_y.len()].copy_from_slice(rest_y);
        let out = Falls::on(w, h, &x, &y).sample(plane, w);
        rest.copy_from_slice(&out[..rest_x.len()]);
    }
}

/// Where a run of samples falls: the first of the four pixels each one lies
/// between, and how far in from it, across and down.
struct Falls {
    first: [u32; RUN],
    across: [f32; RUN],
    down: [f32; RUN],
}

impl Falls {
    #[inline(always)]
    fn on(w: usize, h: usize, x: &[f32; RUN], y: &[f32; RUN]) -> Falls {
        #[allow(clippy::cast_precision_loss)]
        let (max_x, max_y) = ((w - 1) as f32, (h - 1) as f32);
        #[allow(clippy::cast_possible_truncation)]
        let stride = w as u32;
        let mut falls = Falls {
            first: [0; RUN],
            across: [0.0; RUN],
            down: [0.0; RUN],
        };
        for k in 0..RUN {
            let (x, y) = (x[k].clamp(0.0, max_x), y[k].clamp(0.0, max_y));
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            let (x0, y0) = (x as u32, y as u32);
            #[allow(clippy::cast_precision_loss)]
            {
                falls.across[k] = x - x0 as f32;
                falls.down[k] = y - y0 as f32;
            }
            falls.first[k] = y0 * stride + x0;
        }
        falls
    }

    #[inline(always)]
    fn sample(&self, plane: &[u8], w: usize) -> [u8; RUN] {
        let mut four = [0u32; RUN];
        for (four, first) in four.iter_mut().zip(self.first) {
            let from = &plane[first as usize..][..w + 2];
            *four = u32::from_le_bytes([from[0], from[1], from[w], from[w + 1]]);
        }
        let mut out = [0u8; RUN];
        for k in 0..RUN {
            let [p00, p10, p01, p11] = four[k].to_le_bytes().map(f32::from);
            let top = p00 + (p10 - p00) * self.across[k];
            let bottom = p01 + (p11 - p01) * self.across[k];
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            {
                out[k] = (top + (bottom - top) * self.down[k] + 0.5) as u8;
            }
        }
        out
    }
}

/// Pictures that are made up and drawers over them, with no FFmpeg: for the
/// tests here and those of the transitions.
#[cfg(test)]
pub(crate) mod made {
    use super::*;

    /// A picture whose planes are worked out from each pixel's place.
    pub(crate) fn picture(
        (w, h): (usize, usize),
        luma: impl Fn(usize, usize) -> u8,
        colour: impl Fn(usize, usize) -> (u8, u8),
    ) -> Canvas {
        let y = (0..w * h).map(|k| luma(k % w, k / w)).collect();
        let half = w / 2;
        let (u, v) = (0..half * (h / 2))
            .map(|k| colour(k % half, k / half))
            .unzip();
        Canvas::new(w, h, y, u, v)
    }

    /// Drawing it, `size` pixels wide and high at 30 frames a second. It has as
    /// much detail as it has pixels, no depth, and no smaller copies.
    pub(crate) fn drawer(picture: Canvas, size: (usize, usize), shot: Shot) -> Drawer {
        #[allow(clippy::cast_precision_loss)]
        let detail = picture.width as f64;
        Drawer {
            canvases: vec![picture],
            detail,
            depth: None,
            living: Living::FLAT,
            shot,
            fps: 30.0,
            out_w: size.0,
            out_h: size.1,
            crop: [0.0, 0.0, 1.0, 1.0],
            panels: Vec::new(),
            beside: None,
            backdrop: None,
            beat: None,
        }
    }

    /// A shot that goes evenly from one window to another.
    pub(crate) fn shot(from: Window, to: Window, seconds: f64) -> Shot {
        use spoonstill_core::shot::{Key, ShotKind};
        let keys = [Key { t: 0.0, at: from }, Key { t: seconds, at: to }];
        Shot::new(ShotKind::Drift, &keys, 0.0)
    }

    /// One frame of a drawer.
    pub(crate) fn frame(drawer: &Drawer, seconds: f64) -> Vec<u8> {
        let (w, h) = drawer.size();
        let mut out = vec![0; w * h * 3 / 2];
        drawer.frame(seconds, &mut out, &mut Scratch::default());
        out
    }
}

#[cfg(test)]
mod tests {
    use super::made::{drawer, frame, picture, shot};
    use super::*;

    /// What is near in a picture is where the picture is (D-255): the part of it
    /// that depth is read from is the part that is on the frame, whichever part
    /// a film keeps.
    #[test]
    fn depth_is_read_from_the_part_of_the_picture_that_is_kept() {
        use spoonstill_core::Aspect;

        for (aspect, (w, h)) in [
            (Aspect::Landscape16x9, (1448, 1086)),
            (Aspect::Portrait9x16, (1376, 768)),
            (Aspect::Landscape16x9, (1376, 768)),
            (Aspect::Landscape16x9, (1920, 1080)),
        ] {
            let out = OutputSpec::new(aspect, 1080, 30).expect("a size it renders");
            let whole = SourceGeometry::new(w, h, 1, 1).expect("a size");
            for at in [(0.5, 0.5), (0.0, 0.0), (1.0, 1.0), (0.2, 0.35)] {
                let source = whole.kept_at(at);
                let crop = cover_crop(
                    source,
                    f64::from(w) / f64::from(h),
                    f64::from(out.width()) / f64::from(out.height()),
                );
                let [x, y, wide, high] = crop.map(f64::from);
                let corners = [(x, y), (x + wide, y + high)];
                for (read, frame) in corners.into_iter().zip([(0.0, 0.0), (1.0, 1.0)]) {
                    let there = source.on_picture(&out, Fit::Crop, frame);
                    assert!(
                        (read.0 - there.0).abs() < 1e-4 && (read.1 - there.1).abs() < 1e-4,
                        "{w}x{h} kept at {at:?}: {read:?}, not {there:?}"
                    );
                }
            }
        }
    }

    /// Speckled all over, and never the same twice near each other.
    fn speckled(size: (usize, usize)) -> Canvas {
        picture(
            size,
            |x, y| 16 + ((x * 37 + y * 101 + (x * y) % 13 * 7) % 220) as u8,
            |x, y| {
                (
                    ((x * 19 + y * 47) % 200 + 28) as u8,
                    ((x * 53 + y * 31) % 200 + 28) as u8,
                )
            },
        )
    }

    #[test]
    fn bilinear_lands_on_pixels_and_between_them() {
        let canvas = Canvas::new(2, 2, vec![0, 100, 200, 50], vec![0], vec![0]);
        let sample = |x: f32, y: f32| {
            let mut out = [0u8; 1];
            sample_row(2, 2, &[x], &[y], &canvas.y, &mut out);
            out[0]
        };
        assert_eq!(sample(0.0, 0.0), 0);
        assert_eq!(sample(1.0, 0.0), 100);
        assert_eq!(sample(0.5, 0.0), 50);
        assert_eq!(sample(0.5, 0.5), 88);
        // Held at the edges: the spare pixels past them never show.
        assert_eq!(sample(-3.0, 9.0), 200);
        assert_eq!(sample(9.0, 9.0), 50);
        assert_eq!(sample(9.0, 0.5), 75);
    }

    /// What a frame should be, a pixel at a time and nothing clever: every
    /// moment the shutter is open for, on every canvas, sampled and averaged.
    fn by_hand(drawer: &Drawer, from: &View, to: &View, moments: usize) -> Vec<u8> {
        let (w, h) = drawer.size();
        let (gw, gh) = drawer.nodes();
        let first = &drawer.canvases[0];
        let [x0, y0, fw, fh] = drawer.crop;
        let node = |view: &View, gx: usize, gy: usize| {
            let (x, y) = ((gx * STEP) as f64, (gy * STEP) as f64);
            let (u, v) = drawer.place(view, x, y);
            let (u, v) = match &drawer.depth {
                None => (u, v),
                Some(depth) => {
                    let (dx, dy) = (x0 + u as f32 * fw, y0 + v as f32 * fh);
                    let share = match drawer.beside {
                        None => 1.0,
                        Some(Beside::Across) => hold(dx),
                        Some(Beside::Down) => hold(dy),
                    };
                    let clip = living::DEPTH_CLIP as f32;
                    let near = depth.at(dx, dy) - drawer.living.focus as f32;
                    let near = f64::from(share * near.clamp(-clip, clip));
                    let d = view.depth;
                    let ox = near * (-d.sx - d.grow * (x - w as f64 / 2.0));
                    let oy = near * (-d.sy - d.grow * (y - h as f64 / 2.0));
                    drawer.place(view, x + ox, y + oy)
                }
            };
            (
                (u * first.width as f64) as f32,
                (v * first.height as f64) as f32,
            )
        };
        let map = |view: &View| -> Vec<(f32, f32)> {
            (0..gw * gh).map(|k| node(view, k % gw, k / gw)).collect()
        };
        let (from_map, to_map) = (map(from), map(to));
        let between = |map: &[(f32, f32)], x: f32, y: f32| {
            let (gx, gy) = (x as usize, y as usize);
            let (fx, fy) = (x.fract(), y.fract());
            let at = |gx: usize, gy: usize| map[gy * gw + gx];
            let mix = |a: (f32, f32), b: (f32, f32), t: f32| {
                (a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t)
            };
            let line = |gx: usize| mix(at(gx, gy), at(gx, gy + 1), fy);
            mix(line(gx), line(gx + 1), fx)
        };
        let folded = |at: f32, most: f32| most - (most - at.abs()).abs();
        let bilinear = |plane: &[u8], cw: usize, ch: usize, x: f32, y: f32| {
            let x = folded(x, (cw - 1) as f32).clamp(0.0, (cw - 1) as f32);
            let y = folded(y, (ch - 1) as f32).clamp(0.0, (ch - 1) as f32);
            let (left, top) = (x as usize, y as usize);
            let (right, below) = ((left + 1).min(cw - 1), (top + 1).min(ch - 1));
            let px = |x: usize, y: usize| f32::from(plane[y * cw + x]);
            let a = px(left, top) + (px(right, top) - px(left, top)) * x.fract();
            let b = px(left, below) + (px(right, below) - px(left, below)) * x.fract();
            // A moment is a picture of its own, in whole levels.
            (a + (b - a) * y.fract() + 0.5).floor()
        };
        let (which, more) = drawer.canvas_for((from.window.w * to.window.w).sqrt());
        let mut out = Vec::new();
        for plane in 0..3 {
            let (pw, ph) = if plane == 0 { (w, h) } else { (w / 2, h / 2) };
            let each = if plane == 0 { 1.0 } else { 2.0 };
            for k in 0..pw * ph {
                let at = |v: usize| (v as f32 + 0.5) * each / STEP as f32;
                let (x, y) = (at(k % pw), at(k / pw));
                let (a, b) = (between(&from_map, x, y), between(&to_map, x, y));
                let mut sum = 0.0;
                for (which, share) in [(which, 1.0 - more), (which + 1, more)] {
                    if share == 0.0 {
                        continue;
                    }
                    let canvas = &drawer.canvases[which];
                    let (cw, ch) = if plane == 0 {
                        (canvas.width, canvas.height)
                    } else {
                        (canvas.width / 2, canvas.height / 2)
                    };
                    let pixels = [&canvas.y, &canvas.u, &canvas.v][plane];
                    for moment in 0..moments {
                        let t = (moment as f32 + 0.5) / moments as f32;
                        let x = (a.0 + (b.0 - a.0) * t) * cw as f32 / first.width as f32 - 0.5;
                        let y = (a.1 + (b.1 - a.1) * t) * ch as f32 / first.height as f32 - 0.5;
                        sum += share / moments as f32 * bilinear(pixels, cw, ch, x, y);
                    }
                }
                out.push((sum + 0.5) as u8);
            }
        }
        out
    }

    /// Every way a frame can be drawn, against [`by_hand`]: one moment and
    /// several, one canvas and two, with depth and turned, on a panel, off the
    /// edge, and in a size whose rows are no whole number of runs.
    #[test]
    fn a_frame_is_what_it_is_worked_out_to_be_a_pixel_at_a_time() {
        let near: Vec<f32> = (0..64 * 36)
            .map(|k| ((k * 29) % 100) as f32 / 100.0)
            .collect();
        let depth = DepthMap::of(64, 36, near);
        let living = Living {
            amp: 0.0085,
            dx: 1.0,
            dy: -0.22,
            focus: 0.42,
            dolly: 0.05,
            level: 0.4,
            rot: 0.62,
        };
        let (left, right) = (
            Window::close(1.5, (0.4, 0.45)),
            Window::close(1.2, (0.6, 0.55)),
        );
        for (what, size, large, blurred) in [
            ("slow", (320, 180), (386, 218), false),
            ("odd rows", (322, 182), (386, 218), false),
            ("fast", (320, 180), (386, 218), true),
            ("a large still", (320, 180), (1100, 620), false),
            ("a large still, fast", (320, 180), (1100, 620), true),
        ] {
            for (beside, crop) in [
                (None, [0.02, 0.0, 0.96, 1.0]),
                (Some(Beside::Across), [-1.0, 0.0, 3.0, 1.0]),
                (Some(Beside::Down), [0.0, -0.5, 1.0, 2.0]),
            ] {
                let seconds = if blurred { 0.6 } else { 30.0 };
                let mut drawer = drawer(speckled(large), size, shot(left, right, seconds));
                while drawer.canvases[drawer.canvases.len() - 1].width > 400 {
                    let last = &drawer.canvases[drawer.canvases.len() - 1];
                    let next = last.smaller(last.width / 3 * 2, last.height / 3 * 2);
                    drawer.canvases.push(next);
                }
                drawer.depth = Some(depth.clone());
                drawer.living = living;
                drawer.crop = crop;
                drawer.beside = beside;
                let mut scratch = Scratch::default();
                let mut out = vec![0; size.0 * size.1 * 3 / 2];
                for share in [0.0, 0.31, 0.5, 1.0] {
                    let when = share * seconds;
                    let mut views = [
                        drawer.view(when - 1.0 / 120.0),
                        drawer.view(when + 1.0 / 120.0),
                    ];
                    if share == 0.31 {
                        // Off the edge, as a transition may look.
                        views = views.map(|view| view.zoomed(0.6, (0.7, 0.4)));
                    }
                    let [from, to] = &views;
                    drawer.draw(from, to, &mut out, &mut scratch);
                    let goes = drawer.goes(from, to) / size.0 as f64;
                    let moments = if goes < SHARP {
                        1
                    } else {
                        (goes / APART).ceil().clamp(2.0, MOST_MOMENTS) as usize
                    };
                    assert_eq!(
                        moments > 1,
                        blurred,
                        "{what} {beside:?} at {share}: {moments} moments"
                    );
                    let hand = by_hand(&drawer, from, to, moments);
                    let most = out.iter().zip(&hand).map(|(a, b)| a.abs_diff(*b)).max();
                    // Sums in another order round another way now and then.
                    assert!(
                        most <= Some(1),
                        "{what} {beside:?} at {share}: {most:?} levels off"
                    );
                }
            }
        }
    }

    /// A camera that stands still over a picture the size of the frame shows
    /// that picture, every pixel of it.
    #[test]
    fn a_camera_that_stands_still_shows_the_picture_itself() {
        let size = (320, 180);
        let still = speckled(size);
        let (w, h) = size;
        let wanted = [
            &still.y[..w * h],
            &still.u[..w * h / 4],
            &still.v[..w * h / 4],
        ]
        .concat();
        let drawer = drawer(still, size, shot(Window::WHOLE, Window::WHOLE, 4.0));
        for seconds in [0.0, 1.7, 4.0, 5.0] {
            assert_eq!(frame(&drawer, seconds), wanted, "at {seconds}");
        }
    }

    /// Brightness of a frame's row, black being 0.
    fn row(frame: &[u8], (w, _): (usize, usize), y: usize) -> Vec<f64> {
        frame[y * w..][..w]
            .iter()
            .map(|px| f64::from(*px) - 16.0)
            .collect()
    }

    /// D-254. A white line that goes by is a stripe as wide as it goes while
    /// the shutter is open, and as bright in all as when it stands still.
    /// Without that a pan is a row of separate lines.
    #[test]
    fn what_goes_by_is_blurred_along_its_way_and_keeps_its_light() {
        let size = (640, 360);
        let line = || {
            picture(
                (1280, 720),
                |x, _| if (638..642).contains(&x) { 235 } else { 16 },
                |_, _| (128, 128),
            )
        };
        let (a, b) = (
            Window::close(2.0, (0.35, 0.5)),
            Window::close(2.0, (0.65, 0.5)),
        );
        let still = drawer(
            line(),
            size,
            shot(
                Window::close(2.0, (0.5, 0.5)),
                Window::close(2.0, (0.5, 0.5)),
                1.0,
            ),
        );
        let light = |frame: &[u8]| row(frame, size, 180).iter().sum::<f64>();
        let wide = |frame: &[u8]| row(frame, size, 180).iter().filter(|px| **px > 1.5).count();
        let standing = frame(&still, 0.5);
        assert!(
            (4..=5).contains(&wide(&standing)),
            "{} wide",
            wide(&standing)
        );
        for seconds in [2.0, 1.0, 0.5] {
            let moving = drawer(line(), size, shot(a, b, seconds));
            let blurred = frame(&moving, seconds / 2.0);
            // 0.3 of the canvas is 0.6 of the frame, at half its speed twice
            // over in the middle of an even shot with eased ends.
            let (opens, closes) = (
                moving.view(seconds / 2.0 - 1.0 / 120.0),
                moving.view(seconds / 2.0 + 1.0 / 120.0),
            );
            let goes = moving.goes(&opens, &closes);
            assert!(goes > 3.0, "it goes {goes:.1} px");
            let stripe = wide(&blurred) as f64;
            assert!(
                (stripe - goes - 4.0).abs() < 2.5,
                "goes {goes:.1} px and is {stripe} wide"
            );
            let kept = light(&blurred) / light(&standing);
            assert!((kept - 1.0).abs() < 0.04, "{kept:.3} of its light");
            // No gaps in it: every pixel between its ends has some.
            let row = row(&blurred, size, 180);
            let first = row.iter().position(|px| *px > 1.5).unwrap();
            assert!(
                row[first..first + stripe as usize]
                    .iter()
                    .all(|px| *px > 1.5)
            );
        }
    }

    /// D-254. A still far larger than the frame has lines finer than a pixel,
    /// which flicker as a wide view goes over them if pixels are skipped. From
    /// its smaller copies the same view is even, wherever the camera is.
    #[test]
    fn the_fine_lines_of_a_large_still_do_not_flicker() {
        let size = (320, 180);
        // One pixel white, one black, at four times the frame's size.
        let fine = picture(
            (1280, 720),
            |x, _| if x % 2 == 0 { 235 } else { 16 },
            |_, _| (128, 128),
        );
        let pan = shot(
            Window::close(1.1, (0.46, 0.5)),
            Window::close(1.1, (0.54, 0.5)),
            8.0,
        );
        let mut drawer = drawer(fine, size, pan);
        let far = |frame: &[u8]| {
            let row = row(frame, size, 90);
            let mean = row.iter().sum::<f64>() / row.len() as f64;
            row.iter().map(|px| (px - mean).abs()).fold(0.0, f64::max)
        };
        let skipped = far(&frame(&drawer, 4.0));
        for across in [852, 568, 378] {
            let next = drawer.canvases[drawer.canvases.len() - 1].smaller(across, across / 16 * 9);
            drawer.canvases.push(next);
        }
        for seconds in [0.0, 1.3, 4.0, 6.1, 8.0] {
            let even = far(&frame(&drawer, seconds));
            assert!(
                even < skipped / 5.0,
                "{even:.1} levels at {seconds}, {skipped:.1} skipping"
            );
        }
        assert!(skipped > 60.0, "the test would show it: {skipped:.1}");
    }

    /// Which copy a view is drawn from changes a little at a time, so nothing
    /// is seen to go soft at one frame of a zoom.
    #[test]
    fn a_zoom_goes_from_one_copy_to_the_next_without_a_step() {
        let size = (320, 180);
        let whole = shot(Window::WHOLE, Window::close(4.0, (0.5, 0.5)), 4.0);
        let mut drawer = drawer(speckled((1280, 720)), size, whole);
        for across in [852, 568, 378] {
            let next = drawer.canvases[drawer.canvases.len() - 1].smaller(across, across / 16 * 9);
            drawer.canvases.push(next);
        }
        let mut last = drawer.canvas_for(1.0);
        assert!(last.0 >= 2, "the whole of it from a small copy: {last:?}");
        for k in 1..=400 {
            let w = 1.0 - 0.75 * f64::from(k) / 400.0;
            let now = drawer.canvas_for(w);
            let place = |(which, more): (usize, f32)| which as f32 + more;
            assert!(
                (place(now) - place(last)).abs() < 0.02,
                "{last:?} to {now:?} at {w}"
            );
            last = now;
        }
        assert_eq!(last, (0, 0.0), "the closest from the still itself");
    }

    #[test]
    fn a_smaller_copy_is_the_average_of_what_it_covers() {
        // Two by two, exactly; three into two, a pixel shared.
        assert_eq!(shrunk(&[0, 100, 50, 250], (2, 2), (1, 1)), [100]);
        assert_eq!(shrunk(&[0, 90, 240], (3, 1), (2, 1)), [30, 190]);
        // Even stays even, whatever the sizes.
        let even = shrunk(&[77; 45 * 31], (45, 31), (29, 17));
        assert!(even.iter().all(|px| *px == 77));
        // And as bright in all as it was.
        let still = speckled((900, 506));
        let mean =
            |plane: &[u8]| plane.iter().map(|px| f64::from(*px)).sum::<f64>() / plane.len() as f64;
        let small = still.smaller(600, 338);
        let (a, b) = (mean(&still.y[..900 * 506]), mean(&small.y[..600 * 338]));
        assert!((a - b).abs() < 0.6, "{a:.2} and {b:.2}");
        assert_eq!((small.width, small.height), (600, 338));
    }

    /// Outside the picture is the picture again, the other way round: a
    /// transition may look past the edge, and black there would be seen.
    #[test]
    fn past_the_edges_is_the_picture_mirrored() {
        let size = (320, 180);
        let bright = picture(size, |x, _| 40 + (x / 2) as u8, |_, _| (128, 128));
        let drawer = drawer(bright, size, shot(Window::WHOLE, Window::WHOLE, 2.0));
        let view = drawer.view(1.0).zoomed(0.8, (0.5, 0.5));
        let mut out = vec![0; 320 * 180 * 3 / 2];
        drawer.draw(&view, &view, &mut out, &mut Scratch::default());
        let row = &out[90 * 320..][..320];
        // The canvas is 256 pixels of it, 32 in from the left.
        for off in 1..30 {
            assert!(
                row[32 + off].abs_diff(row[31 - off]) <= 2,
                "{off} from the left"
            );
            assert!(
                row[287 - off].abs_diff(row[288 + off]) <= 2,
                "{off} from the right"
            );
        }
        assert!(
            out[..320 * 180].iter().all(|px| *px >= 39),
            "nothing is black"
        );
    }

    /// A pan that starts from rest goes past where it begins to be blurred, and
    /// nothing is seen to step there: the line is always where the camera's
    /// path puts it at that moment, sharp or not.
    #[test]
    fn what_begins_to_go_fast_does_not_step() {
        use spoonstill_core::shot::{Key, ShotKind};
        let size = (640, 360);
        let line = picture(
            (1280, 720),
            |x, _| if (636..644).contains(&x) { 235 } else { 16 },
            |_, _| (128, 128),
        );
        let (left, right) = (
            Window::close(2.0, (0.32, 0.5)),
            Window::close(2.0, (0.68, 0.5)),
        );
        let key = |t: f64, at: Window| Key { t, at };
        let keys = [
            key(0.0, left),
            key(0.7, left),
            key(2.1, right),
            key(2.8, right),
        ];
        let drawer = drawer(line, size, Shot::new(ShotKind::Slide, &keys, 0.8));
        let (mut sharp, mut blurred) = (0, 0);
        for i in 0..84 {
            let seconds = f64::from(i) / 30.0;
            let view = drawer.view(seconds);
            let (wanted, _) = view.on_screen((0.5, 0.5));
            if !(0.05..0.95).contains(&wanted) {
                continue;
            }
            let ends = [-1.0, 1.0].map(|way| drawer.view(seconds + way / 120.0));
            if drawer.goes(&ends[0], &ends[1]) / 640.0 < SHARP {
                sharp += 1;
            } else {
                blurred += 1;
            }
            let row = row(&frame(&drawer, seconds), size, 180);
            let light: f64 = row.iter().sum();
            let at = row.iter().zip(0..).map(|(px, x)| px * (f64::from(x) + 0.5));
            let at = at.sum::<f64>() / light / 640.0;
            assert!(
                (at - wanted).abs() * 640.0 < 0.25,
                "frame {i}: {:.2} px away",
                (at - wanted) * 640.0
            );
        }
        assert!(
            sharp > 3 && blurred > 10,
            "{sharp} sharp and {blurred} blurred"
        );
    }

    /// A shot that cuts to another place of the picture does so between two
    /// frames: the shutter never sees both.
    #[test]
    fn a_cut_inside_a_shot_is_not_blurred_over() {
        use spoonstill_core::shot::{Key, ShotKind};
        let size = (320, 180);
        let two = picture(
            (640, 360),
            |x, _| if x < 320 { 60 } else { 200 },
            |_, _| (128, 128),
        );
        let (dark, bright) = (
            Window::close(2.0, (0.25, 0.5)),
            Window::close(2.0, (0.75, 0.5)),
        );
        let cut = Shot::new(
            ShotKind::CutIn,
            &[
                Key { t: 0.0, at: dark },
                Key { t: 1.0, at: dark },
                Key { t: 1.0, at: bright },
                Key { t: 2.0, at: bright },
            ],
            0.0,
        );
        assert_eq!(cut.cuts_at(), Some(1.0), "the shot this is about");
        let drawer = drawer(two, size, cut);
        for i in 0..60 {
            let frame = frame(&drawer, f64::from(i) / 30.0);
            let luma = &frame[..320 * 180];
            let wanted = if i < 30 { 60 } else { 200 };
            assert!(
                luma.iter().all(|px| *px == wanted),
                "frame {i} is not all {wanted}"
            );
        }
    }

    /// D-247. The vignette is worked out in whole numbers, and comes to what it
    /// does in full ones for every level and every share there is; and what
    /// each pixel keeps is what [`motion::vignette`] says of its place.
    #[test]
    fn the_vignette_takes_away_exactly_what_it_says() {
        for toward in [BLACK, NEUTRAL] {
            for kept in 0..=255_u8 {
                let mut line: Vec<u8> = (0..=255).collect();
                darken(&mut line, &[kept; 256], toward);
                for (px, got) in (0..=255_u8).zip(line) {
                    let (from, to) = (f64::from(px), f64::from(toward));
                    let whole = i32::from(px) * i32::from(kept)
                        + i32::from(toward) * (255 - i32::from(kept));
                    assert_eq!(i32::from(got), whole / 255, "{px} keeping {kept}");
                    assert!(
                        (f64::from(got) - (to + (from - to) * f64::from(kept) / 255.0)).abs() < 1.0
                    );
                }
            }
        }
        for (w, h) in [(1280, 720), (720, 1280), (720, 720)] {
            let mut frame = vec![235; w * h * 3 / 2];
            let vignette = Vignette::for_size(w, h);
            vignette.over(&mut frame);
            for (x, y) in [(0, 0), (w / 2, h / 2), (w - 1, 3), (w / 4, h - 1)] {
                let kept = motion::vignette(x as f64, y as f64, w as f64, h as f64);
                let wanted = 16.0 + 219.0 * kept;
                let got = f64::from(frame[y * w + x]);
                assert!(
                    (got - wanted).abs() <= 2.0,
                    "{w}x{h} at {x},{y}: {got}, not {wanted:.1}"
                );
            }
            assert!(
                frame[0] < 200 && frame[h / 2 * w + w / 2] > 233,
                "it darkens the corners"
            );
        }
    }

    /// A white picture 270 pixels wide on the grey of its blurred background,
    /// with black bars down it (D-240), and what is near in it.
    fn panel(
        bars: &[usize],
        near: impl Fn(f64, f64) -> bool,
        living: Living,
        shot: Shot,
    ) -> Drawer {
        let size = (960, 540);
        let inside = |x: usize| (345..615).contains(&x);
        let still = picture(
            size,
            |x, _| match x {
                x if !inside(x) => 130,
                x if bars.iter().any(|bar| x.abs_diff(*bar) < 5) => 16,
                _ => 235,
            },
            |_, _| (128, 128),
        );
        let mut drawer = drawer(still, size, shot);
        let place = |k: usize| ((k % 64) as f64 / 64.0, (k / 64) as f64 / 128.0);
        let depth = (0..64 * 128).map(|k| f32::from(u8::from(near(place(k).0, place(k).1))));
        drawer.depth = Some(DepthMap::of(64, 128, depth.collect()));
        drawer.living = living;
        drawer.crop = [-345.0 / 270.0, 0.0, 960.0 / 270.0, 1.0];
        drawer.beside = Some(Beside::Across);
        drawer
    }

    /// The middle of what is dark in part of a row.
    fn bar(row: &[f64], from: usize, to: usize) -> f64 {
        let dark = |x: &usize| 219.0 - row[*x];
        let all: f64 = (from..to).map(|x| dark(&x)).sum();
        (from..to).map(|x| dark(&x) * (x as f64 + 0.5)).sum::<f64>() / all
    }

    /// D-240. A place in a picture that does not fill the frame moves by the
    /// depth of that place, and not by that of wherever it happens to be on the
    /// canvas.
    #[test]
    fn a_panels_depth_is_read_where_the_picture_is() {
        let living = Living {
            amp: living::PANEL_AMPLITUDE,
            dx: 1.0,
            ..Living::FLAT
        };
        // A quarter and three quarters across the picture, which are 0.43 and
        // 0.57 of the canvas; what is near is the left of the picture.
        let still = shot(Window::WHOLE, Window::WHOLE, 2.0);
        let drawer = panel(&[412, 547], |x, _| x < 0.4, living, still);
        let bars = |seconds: f64| {
            let row = row(&frame(&drawer, seconds), (960, 540), 270);
            (bar(&row, 380, 450), bar(&row, 510, 580))
        };
        let ((near, far), (near_end, far_end)) = (bars(0.0), bars(2.0));
        let want = 2.0 * living::DEPTH_CLIP * drawer.view(2.0).depth.sx;
        assert!(want > 6.0, "{want}");
        assert!(
            (near_end - near - want).abs() < 0.3,
            "{near} to {near_end}, not by {want}"
        );
        assert!((far - far_end).abs() < 0.05, "{far} to {far_end}");
    }

    /// D-240. The depth inside a panel moves and its edges do not: every row of
    /// every frame has them where the flat camera puts them.
    #[test]
    fn a_living_panels_edges_stay_straight() {
        let slide = || {
            shot(
                Window::close(1.1, (0.46, 0.5)),
                Window::close(1.1, (0.54, 0.5)),
                2.0,
            )
        };
        let living = Living {
            amp: living::PANEL_AMPLITUDE,
            dx: 1.0,
            dy: 0.3,
            focus: 0.5,
            dolly: 0.06,
            level: 1.05,
            rot: 0.0,
        };
        // Near above and far below: the halves of an edge want to go apart.
        let near = |_: f64, y: f64| y < 0.5;
        let (living, flat) = (
            panel(&[480], near, living, slide()),
            panel(&[480], near, Living::FLAT, slide()),
        );
        let edges = |row: &[f64]| {
            let level = 169.0;
            let cross = |i: usize, j: usize| {
                i as f64 + (level - row[i]) / (row[j] - row[i]) * (j as f64 - i as f64)
            };
            let left = row.iter().position(|px| *px > level).expect("a panel");
            let right = row.iter().rposition(|px| *px > level).expect("a panel");
            (cross(left - 1, left), cross(right + 1, right))
        };
        let (mut bent, mut moved): (f64, f64) = (0.0, 0.0);
        for i in (0..=60).step_by(6) {
            let (a, b) = (
                frame(&living, f64::from(i) / 30.0),
                frame(&flat, f64::from(i) / 30.0),
            );
            for y in (4..538).step_by(7) {
                let (a, b) = (row(&a, (960, 540), y), row(&b, (960, 540), y));
                let ((l, r), (fl, fr)) = (edges(&a), edges(&b));
                bent = bent.max((l - fl).abs()).max((r - fr).abs());
                moved = moved.max((bar(&a, 420, 540) - bar(&b, 420, 540)).abs());
            }
        }
        assert!(bent <= 0.35, "an edge moved {bent:.2} px");
        assert!(moved >= 2.4, "the depth moved only {moved:.2} px");
    }

    /// How long a frame takes, on one core. Not a check: `cargo test --release
    /// -p spoonstill-media --lib -- --ignored --nocapture a_frame_takes`.
    #[test]
    #[ignore = "a timing, not a check"]
    fn how_long_a_frame_takes() {
        let size = (1920, 1080);
        let near: Vec<f32> = (0..640 * 360)
            .map(|k| ((k * 29) % 100) as f32 / 100.0)
            .collect();
        for (what, large, seconds) in [
            ("sharp", (2880, 1620), 40.0),
            ("blurred", (2880, 1620), 1.0),
            ("a large still", (3840, 2160), 40.0),
        ] {
            let pan = shot(
                Window::close(1.5, (0.4, 0.5)),
                Window::close(1.5, (0.6, 0.5)),
                seconds,
            );
            let mut drawer = drawer(speckled(large), size, pan);
            if large.0 > 3000 {
                let next = drawer.canvases[0].smaller(2560, 1440);
                drawer.canvases.push(next);
            }
            drawer.depth = Some(DepthMap::of(640, 360, near.clone()));
            drawer.living.amp = 0.0085;
            let (mut out, mut scratch) = (vec![0; 1920 * 1080 * 3 / 2], Scratch::default());
            let started = std::time::Instant::now();
            for i in 0..40 {
                drawer.frame(
                    seconds / 2.0 + f64::from(i) / 3000.0,
                    &mut out,
                    &mut scratch,
                );
            }
            println!("{what}: {:.2} ms", started.elapsed().as_secs_f64() * 25.0);
        }
    }

    /// D-259. What is behind a Story picture stays where it is, frame after
    /// frame, while the picture comes closer over it; and no pixel of the
    /// picture's edge is darker or brighter than what is on its two sides.
    #[test]
    fn a_picture_comes_closer_over_a_background_that_stays() {
        let (w, h) = (640, 360);
        // A bright picture down the middle of a canvas: what is beside it is
        // drawn out from its edge.
        let mut canvas = picture(
            (w, h),
            |x, y| 150 + ((x / 7 + y / 5) % 40) as u8,
            |_, _| (110, 150),
        );
        canvas.drawn_out((220, 0, 200, h));
        assert_eq!(canvas.y[0], canvas.y[220], "as its edge is");
        assert_eq!(canvas.y[w - 1], canvas.y[419]);
        let part = [220.0 / 640.0, 0.0, 420.0 / 640.0, 1.0];
        let size = (w, h);
        let backdrop = Backdrop::behind(&canvas, part, size);
        let push = shot(Window::WHOLE, Window::close(1.3, (0.5, 0.5)), 2.0);
        let mut drawer = drawer(canvas, size, push);
        drawer.backdrop = Some(backdrop);
        let film: Vec<Vec<u8>> = (0..60)
            .map(|i| frame(&drawer, f64::from(i) / 30.0))
            .collect();
        let edge = |at: usize| {
            let zoom = drawer.shot.at(at as f64 / 30.0).zoom();
            320.0 - 100.0 * zoom
        };
        for (at, frame) in film.iter().enumerate() {
            for y in [3, h / 2, h - 4] {
                let (row, first) = (&frame[y * w..][..w], &film[0][y * w..][..w]);
                let until = edge(at.max(1) + 1) as usize - 2;
                assert_eq!(row[..until], first[..until], "row {y} of frame {at}");
                assert_eq!(
                    row[w - until..],
                    first[w - until..],
                    "row {y} of frame {at}"
                );
            }
        }
        // Out of focus: next to nothing between one pixel and the next, where
        // the picture has a pattern.
        let row = &film[0][(h / 2) * w..][..w];
        let rough = |part: &[u8]| part.windows(2).map(|two| two[0].abs_diff(two[1])).max();
        assert!(rough(&row[..200]) <= Some(1) && rough(&row[230..400]) > Some(3));
    }

    /// D-259. A picture that has the frame's shape has no background to show,
    /// and is drawn as it would be without one.
    #[test]
    fn a_picture_that_fills_the_frame_shows_no_background() {
        let size = (320, 180);
        let made = || {
            picture(
                size,
                |x, y| 60 + ((x + 2 * y) % 90) as u8,
                |_, _| (110, 150),
            )
        };
        let push = shot(Window::WHOLE, Window::close(1.2, (0.4, 0.6)), 2.0);
        let plain = drawer(made(), size, push);
        let mut backed = drawer(made(), size, push);
        backed.backdrop = Some(Backdrop::behind(&made(), [0.0, 0.0, 1.0, 1.0], size));
        for i in [0, 7, 59] {
            let t = f64::from(i) / 30.0;
            assert_eq!(frame(&plain, t), frame(&backed, t), "frame {i}");
        }
    }
}
