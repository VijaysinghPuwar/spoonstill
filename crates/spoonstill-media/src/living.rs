//! Drawing a living shot's frames (D-225).
//!
//! `zoompan` crops and scales; it cannot move one part of a picture against
//! another, and it cannot turn. A shot with a depth map therefore has its
//! frames drawn here — Recap Forge's `_camera_and_depth`: the camera's
//! window, the turn and the depth travel folded into one map per frame, and
//! the still sampled once through it — given the vignette every other frame
//! gets, and handed to FFmpeg raw for the same colour tail and encoder.
//!
//! The still is enlarged once, by FFmpeg (Lanczos, graded), to the size the
//! shot's closest frame needs, so no frame is enlarged a second time. The
//! map is worked out on every other pixel and filled in between, as Recap
//! Forge does: it is smooth, and that halves the work.
//!
//! Single-threaded on purpose, like the caption rasterizer: each scene runs
//! inside the worker pool, which already shares the cores out (D-076).

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use spoonstill_core::geometry::{Fit, OutputSpec, SourceGeometry};
use spoonstill_core::living::{self, Living};
use spoonstill_core::motion;
use spoonstill_core::shot::Shot;

use crate::command::FfmpegCommand;
use crate::error::MediaError;
use crate::tools::Tools;

/// A living shot: its depth map and its move.
#[derive(Debug, Clone, PartialEq)]
pub struct LivingShot {
    /// The map the kit wrote for this picture.
    pub depth: PathBuf,
    /// How its depth travels.
    pub living: Living,
}

/// The largest the still is ever enlarged to, as a multiple of the frame: the
/// closest a tall panel is read down at.
const MAX_CANVAS: f64 = 1.6;

/// The spacing, in output pixels, of the points the map is worked out at.
const STEP: usize = 4;

/// Exact IEEE-754 fractional offsets within a [`STEP`]-wide block for luma
/// (`(x + 0.5) / 4 - floor(x / 4)`) and chroma (`(2x + 1) / 4 - floor(...)`).
const LUMA_FX: [f32; STEP] = [0.125, 0.375, 0.625, 0.875];
const CHROMA_FX: [f32; 2] = [0.25, 0.75];

/// How many pixels are sampled together (D-247). One at a time was four fifths
/// of what a Recap scene's thread did, and its encoder waited for it; written
/// as loops over sixteen, the compiler uses the machine's vector instructions.
const RUN: usize = 16;

/// Reusable per-frame grid and row buffers so [`Drawer::stream`] allocates no
/// vectors per frame.
#[derive(Default)]
struct Scratch {
    map_x: Vec<f32>,
    map_y: Vec<f32>,
    row_x: Vec<f32>,
    row_y: Vec<f32>,
    /// Where each pixel of the row being drawn is sampled on the canvas.
    at_x: Vec<f32>,
    at_y: Vec<f32>,
}

/// How long FFmpeg may take to enlarge one still.
const CANVAS_TIMEOUT: Duration = Duration::from_secs(60);

/// A depth map as the kit writes it.
#[derive(Debug, Clone)]
pub struct DepthMap {
    width: usize,
    height: usize,
    /// Near parts grown and blurred, 0 far to 1 near, rows top down.
    near: Vec<f32>,
    /// The map before that, averaged down to 64 by 64.
    grid: Vec<f32>,
}

impl DepthMap {
    /// Read a map the kit wrote.
    ///
    /// # Errors
    ///
    /// The file is missing, short, or not a map.
    pub fn read(path: &Path) -> Result<DepthMap, MediaError> {
        let bad = |detail: &str| MediaError::UnusableInput {
            path: path.to_path_buf(),
            detail: detail.to_owned(),
        };
        let bytes = std::fs::read(path).map_err(|e| bad(&format!("cannot be read: {e}")))?;
        if bytes.len() < 16 || &bytes[..8] != b"SSDEPTH1" {
            return Err(bad("is not a depth map"));
        }
        let word = |at: usize| {
            u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
        };
        let (width, height) = (word(8) as usize, word(12) as usize);
        let cells = width * height;
        if width < 2 || height < 2 || bytes.len() != 16 + 2 * cells + 2 * 64 * 64 {
            return Err(bad("is the wrong size for a depth map"));
        }
        let read16 = |from: usize, n: usize| -> Vec<f32> {
            bytes[from..from + 2 * n]
                .chunks_exact(2)
                .map(|b| f32::from(u16::from_le_bytes([b[0], b[1]])) / 65535.0)
                .collect()
        };
        let map = DepthMap {
            width,
            height,
            near: read16(16, cells),
            grid: read16(16 + 2 * cells, 64 * 64),
        };
        if map.has_a_hole() {
            return Err(bad("has a stretch of zeros where the picture has depth"));
        }
        Ok(map)
    }

    /// Whether part of the file came back as zeros with its length intact, as a
    /// disk that lost power can leave it.
    ///
    /// The two halves tell of one picture: `near` is the picture's depth grown
    /// and blurred, and `grid` the depth itself. So where `near` is nothing at
    /// all, `grid` has nothing either — true of all 576 maps this was tried on
    /// — and a stretch of zeros in either half is one the other contradicts.
    fn has_a_hole(&self) -> bool {
        let nothing = |values: &[f32]| values.iter().all(|value| *value == 0.0);
        let near_at = |cell: usize| {
            let across = (2 * (cell % 64) + 1) * self.width / 128;
            let down = (2 * (cell / 64) + 1) * self.height / 128;
            self.near[down * self.width + across]
        };
        (nothing(&self.grid) && !nothing(&self.near))
            || (self.grid.iter().enumerate())
                .any(|(cell, depth)| *depth > 0.01 && near_at(cell) == 0.0)
    }

    /// The depth at a point of the picture, before growing and blurring —
    /// where Recap Forge reads the subject's.
    #[must_use]
    pub fn subject(&self, x: f64, y: f64) -> f64 {
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let cell = |v: f64| ((v * 64.0).max(0.0) as usize).min(63);
        f64::from(self.grid[cell(y) * 64 + cell(x)])
    }

    /// The grown, blurred depth at a point of the picture (fractions).
    fn at(&self, x: f32, y: f32) -> f32 {
        bilinear_f32(
            &self.near,
            self.width,
            self.height,
            x * self.width as f32 - 0.5,
            y * self.height as f32 - 0.5,
        )
    }
}

/// The still, enlarged and graded, as three planes.
struct Canvas {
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
}

/// The reference's vignette (D-224) for one size of frame: how much of its
/// light each pixel keeps, of 255.
struct Vignette {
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
    fn for_size(width: usize, height: usize) -> Arc<Vignette> {
        static LAST: Mutex<Option<Arc<Vignette>>> = Mutex::new(None);
        let mut last = LAST.lock().unwrap_or_else(PoisonError::into_inner);
        match &*last {
            Some(kept) if (kept.width, kept.height) == (width, height) => Arc::clone(kept),
            _ => Arc::clone(last.insert(Arc::new(Vignette::new(width, height)))),
        }
    }
}

/// Darken a row by its row of the vignette: each value moved toward `toward`,
/// keeping `kept` 255ths of its distance, the fraction cut off.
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
    let t = (v.min(1.0 - v) / living::PANEL_HOLD as f32).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// One living shot, ready to draw any of its frames.
pub struct Drawer {
    canvas: Canvas,
    vignette: Arc<Vignette>,
    depth: DepthMap,
    shot: Shot,
    living: Living,
    frames: u32,
    fps: u32,
    out_w: usize,
    out_h: usize,
    /// Where the canvas sits in the whole picture, as fractions: the
    /// cover-fit crop, or for a panel (D-240) the canvas around it.
    crop: [f32; 4],
    /// Which way a panel leaves room beside it: across, or down.
    beside: Option<Beside>,
    /// The largest zoom any frame uses, the canvas's own enlargement.
    scale: f64,
}

impl Drawer {
    /// Enlarge the still and read its map.
    ///
    /// # Errors
    ///
    /// The map cannot be read, or FFmpeg cannot enlarge the still.
    #[allow(clippy::too_many_arguments)] // each is one of the scene's own facts
    pub fn new(
        tools: &Tools,
        image: &Path,
        source: SourceGeometry,
        output: OutputSpec,
        fit: Fit,
        shot: Shot,
        living_shot: &LivingShot,
        frames: u32,
    ) -> Result<Drawer, MediaError> {
        let depth = DepthMap::read(&living_shot.depth)?;
        let living = living_shot.living;
        let (out_w, out_h) = (output.width() as usize, output.height() as usize);
        let aspect = f64::from(output.width()) / f64::from(output.height());
        let zmax = shot.keys().iter().map(|k| k.z).fold(1.0, f64::max);
        let scale = (zmax * living::turn_cover(living.rot / 2.0, aspect)).clamp(1.0, MAX_CANVAS);
        let even = |v: f64| {
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            let n = (v / 2.0).ceil() as u32 * 2;
            n.max(2)
        };
        let (cw, ch) = (
            even(f64::from(output.width()) * scale),
            even(f64::from(output.height()) * scale),
        );
        let filter = motion::drawn_canvas_filter(source, output, fit, cw, ch);
        let canvas = canvas(tools, image, &filter, cw, ch)?;

        // The cover-fit crop, in fractions of the picture.
        let panel = source.panel(&output, fit);
        let (num, den) = source.sar();
        let picture = f64::from(source.width()) * f64::from(num)
            / f64::from(den)
            / f64::from(source.height());
        #[allow(clippy::cast_possible_truncation)]
        let crop = if let Some(panel) = panel {
            let (x, y, w, h) = panel.pixels(cw, ch);
            let share = |v: u32, of: u32| (f64::from(v) / f64::from(of)) as f32;
            [-share(x, w), -share(y, h), share(cw, w), share(ch, h)]
        } else if picture > aspect {
            let w = (aspect / picture) as f32;
            [(1.0 - w) / 2.0, 0.0, w, 1.0]
        } else {
            let h = (picture / aspect) as f32;
            [0.0, (1.0 - h) / 2.0, 1.0, h]
        };
        Ok(Drawer {
            canvas,
            vignette: Vignette::for_size(out_w, out_h),
            depth,
            shot,
            living,
            frames: frames.max(1),
            fps: output.fps(),
            out_w,
            out_h,
            crop,
            beside: panel.map(|panel| {
                if panel.width < 1.0 {
                    Beside::Across
                } else {
                    Beside::Down
                }
            }),
            scale,
        })
    }

    /// Bytes in one frame.
    #[must_use]
    pub fn frame_len(&self) -> usize {
        self.out_w * self.out_h * 3 / 2
    }

    /// The camera at a frame: zoom, the window's middle, the turn.
    fn camera(&self, i: u32) -> (f64, f64, f64, f64) {
        let p = living::progress(i, self.frames);
        let (z, cx, cy) = living::camera(&self.shot, p);
        let angle = self.living.angle(i, self.frames);
        let aspect = self.out_w as f64 / self.out_h as f64;
        let z = z * living::turn_cover(angle, aspect);
        let (cx, cy) = living::clamp(z, cx, cy);
        (z, cx, cy, angle)
    }

    /// Draw frame `i` into `out`, `yuv420p`.
    ///
    /// # Panics
    ///
    /// When `out` is not [`Drawer::frame_len`] long.
    pub fn draw(&self, i: u32, out: &mut [u8]) {
        let mut scratch = Scratch::default();
        self.draw_with(i, out, &mut scratch);
    }

    fn draw_with(&self, i: u32, out: &mut [u8], scratch: &mut Scratch) {
        assert_eq!(out.len(), self.frame_len());
        let (w, h) = (self.out_w, self.out_h);
        let (z, cx, cy, angle) = self.camera(i);
        let d = self.living.at(i, self.frames, self.fps, self.out_w as u32);
        let (sin, cos) = angle.to_radians().sin_cos();
        let (cw, ch) = (self.canvas.width as f64, self.canvas.height as f64);
        let [x0, y0, fw, fh] = self.crop;
        let focus = self.living.focus as f32;
        let clip = living::DEPTH_CLIP as f32;

        let half_w = w as f64 / 2.0;
        let half_h = h as f64 / 2.0;
        let wz = w as f64 * z;
        let hz = h as f64 * z;

        // The window in output pixels → canvas fractions.
        let to_canvas = |x: f64, y: f64| {
            let (a, b) = (x - half_w, y - half_h);
            let (a, b) = (a * cos - b * sin, a * sin + b * cos);
            (cx + a / wz, cy + b / hz)
        };

        // The map every STEP pixels, one node past the edge so every pixel
        // has nodes on both sides. Recap Forge works it out on every other
        // pixel; its depth is blurred over 1.4% of the width — 27 pixels at
        // 1080p — and the rest of the map is a straight line, so a node every
        // four pixels draws the same frame for half the work.
        let (gw, gh) = (w / STEP + 2, h / STEP + 2);
        scratch.map_x.resize(gw * gh, 0.0);
        scratch.map_y.resize(gw * gh, 0.0);
        scratch.row_x.resize(gw, 0.0);
        scratch.row_y.resize(gw, 0.0);
        let map_x = &mut scratch.map_x[..gw * gh];
        let map_y = &mut scratch.map_y[..gw * gh];
        let row_x = &mut scratch.row_x[..gw];
        let row_y = &mut scratch.row_y[..gw];

        for gy in 0..gh {
            let y = (gy * STEP) as f64;
            let dy_mid = y - half_h;
            let row_off = gy * gw;
            for gx in 0..gw {
                let x = (gx * STEP) as f64;
                let (mut u, mut v) = to_canvas(x, y);
                #[allow(clippy::cast_possible_truncation)]
                let (px, py) = (x0 + u as f32 * fw, y0 + v as f32 * fh);
                let share = f64::from(match self.beside {
                    None => 1.0,
                    Some(Beside::Across) => hold(px),
                    Some(Beside::Down) => hold(py),
                });
                // The blur beside a panel does not travel, so what its depth
                // would be is not looked up.
                if share > 0.0 {
                    let here = self.depth.at(px, py);
                    let dd = (here - focus).clamp(-clip, clip);
                    let here64 = f64::from(here);
                    let dd64 = f64::from(dd);
                    let ox = share * (dd64 * -d.sx - d.breath * here64 * (x - half_w));
                    let oy = share * (dd64 * -d.sy - d.breath * here64 * dy_mid);
                    (u, v) = to_canvas(x + ox, y + oy);
                }
                #[allow(clippy::cast_possible_truncation)]
                {
                    map_x[row_off + gx] = (u * cw) as f32;
                    map_y[row_off + gx] = (v * ch) as f32;
                }
            }
        }

        let (luma, chroma) = out.split_at_mut(w * h);
        let (cb, cr) = chroma.split_at_mut((w / 2) * (h / 2));
        let c = &self.canvas;
        let fill = |j: usize, fy: f32, rx: &mut [f32], ry: &mut [f32], mx: &[f32], my: &[f32]| {
            let mx0 = &mx[j * gw..(j + 1) * gw];
            let mx1 = &mx[(j + 1) * gw..(j + 2) * gw];
            let my0 = &my[j * gw..(j + 1) * gw];
            let my1 = &my[(j + 1) * gw..(j + 2) * gw];
            for i in 0..gw {
                rx[i] = mx0[i] + (mx1[i] - mx0[i]) * fy;
                ry[i] = my0[i] + (my1[i] - my0[i]) * fy;
            }
        };

        // Luma: pixel centre (X+½, Y+½) is grid position ((X+½)/STEP, …).
        // A row at a time: where every pixel of it falls, then the pixels,
        // [`RUN`] together.
        scratch.at_x.resize(w, 0.0);
        scratch.at_y.resize(w, 0.0);
        let at_x = &mut scratch.at_x[..w];
        let at_y = &mut scratch.at_y[..w];
        for y in 0..h {
            fill(y / STEP, LUMA_FX[y & 3], row_x, row_y, map_x, map_y);
            positions(row_x, LUMA_FX, at_x, |at| at - 0.5);
            positions(row_y, LUMA_FX, at_y, |at| at - 0.5);
            let row = y * w..(y + 1) * w;
            let line = &mut luma[row.clone()];
            sample_row(c.width, c.height, at_x, at_y, [(&c.y, line)]);
            darken(&mut luma[row.clone()], &self.vignette.luma[row], BLACK);
        }

        // Chroma: sample (X, Y) sits at luma (2X+1, 2Y+1), and Cb and Cr share
        // the exact same coordinates, clamped indices, and bilinear weights.
        let (hw, hh) = (w / 2, h / 2);
        let (at_x, at_y) = (&mut at_x[..hw], &mut at_y[..hw]);
        for y in 0..hh {
            fill(y / 2, CHROMA_FX[y & 1], row_x, row_y, map_x, map_y);
            positions(row_x, CHROMA_FX, at_x, |at| at * 0.5 - 0.5);
            positions(row_y, CHROMA_FX, at_y, |at| at * 0.5 - 0.5);
            let row = y * hw..(y + 1) * hw;
            let (cb, cr) = (&mut cb[row.clone()], &mut cr[row.clone()]);
            let planes = [(&c.u[..], &mut *cb), (&c.v[..], &mut *cr)];
            sample_row(c.width / 2, c.height / 2, at_x, at_y, planes);
            let kept = &self.vignette.chroma[row];
            darken(cb, kept, NEUTRAL);
            darken(cr, kept, NEUTRAL);
        }
    }

    /// The enlargement the still was drawn at, for the log.
    #[must_use]
    pub fn scale(&self) -> f64 {
        self.scale
    }

    /// Write every frame to `sink`, stopping early when `stop` says so or the
    /// sink refuses. Returns how many frames went.
    pub fn stream(&self, sink: &mut dyn Write, stop: &dyn Fn() -> bool) -> u32 {
        let mut buffer = vec![0u8; self.frame_len()];
        let mut scratch = Scratch::default();
        for i in 0..self.frames {
            if stop() {
                return i;
            }
            self.draw_with(i, &mut buffer, &mut scratch);
            if sink.write_all(&buffer).is_err() {
                return i;
            }
        }
        let _ = sink.flush();
        self.frames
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

/// Where each pixel of a row is sampled, along one axis: `along` is how far
/// each of a block's pixels is from one node of the map to the next.
#[inline(always)]
fn positions<const N: usize>(
    nodes: &[f32],
    along: [f32; N],
    out: &mut [f32],
    place: impl Fn(f32) -> f32,
) {
    let mut blocks = out.chunks_exact_mut(N);
    let mut steps = nodes.windows(2);
    for (block, step) in (&mut blocks).zip(&mut steps) {
        let by = step[1] - step[0];
        for (at, far) in block.iter_mut().zip(along) {
            *at = place(step[0] + by * far);
        }
    }
    if let Some(step) = steps.next() {
        let by = step[1] - step[0];
        for (at, far) in blocks.into_remainder().iter_mut().zip(along) {
            *at = place(step[0] + by * far);
        }
    }
}

/// Sample a row of pixels from planes that share their size and positions —
/// the luma alone, or both colours — bilinearly, with the edges held.
///
/// The planes are a [`Canvas`]'s: `w` by `h`, and the spare row after them.
fn sample_row<const PLANES: usize>(
    w: usize,
    h: usize,
    xs: &[f32],
    ys: &[f32],
    mut planes: [(&[u8], &mut [u8]); PLANES],
) {
    let (runs_x, rest_x) = xs.as_chunks::<RUN>();
    let (runs_y, rest_y) = ys.as_chunks::<RUN>();
    for (run, (x, y)) in runs_x.iter().zip(runs_y).enumerate() {
        let from = run * RUN;
        let falls = Falls::on(w, h, x, y);
        for (plane, line) in &mut planes {
            line[from..from + RUN].copy_from_slice(&falls.sample(plane, w));
        }
    }
    if !rest_x.is_empty() {
        let from = runs_x.len() * RUN;
        let (mut x, mut y) = ([0f32; RUN], [0f32; RUN]);
        x[..rest_x.len()].copy_from_slice(rest_x);
        y[..rest_y.len()].copy_from_slice(rest_y);
        let falls = Falls::on(w, h, &x, &y);
        for (plane, line) in &mut planes {
            line[from..].copy_from_slice(&falls.sample(plane, w)[..rest_x.len()]);
        }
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
            falls.across[k] = x - x0 as f32;
            falls.down[k] = y - y0 as f32;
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

#[inline(always)]
fn bilinear_f32(plane: &[f32], w: usize, h: usize, x: f32, y: f32) -> f32 {
    let x = x.clamp(0.0, (w - 1) as f32);
    let y = y.clamp(0.0, (h - 1) as f32);
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let (x0, y0) = (x as usize, y as usize);
    let (x1, y1) = ((x0 + 1).min(w - 1), (y0 + 1).min(h - 1));
    let (fx, fy) = (x - x0 as f32, y - y0 as f32);
    let r0 = &plane[y0 * w..y0 * w + w];
    let r1 = &plane[y1 * w..y1 * w + w];
    let top = r0[x0] + (r0[x1] - r0[x0]) * fx;
    let bottom = r1[x0] + (r1[x1] - r1[x0]) * fx;
    top + (bottom - top) * fy
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bilinear_lands_on_pixels_and_between_them() {
        let canvas = Canvas::new(2, 2, vec![0, 100, 200, 50], vec![0], vec![0]);
        let sample = |x: f32, y: f32| {
            let mut out = [0u8; 1];
            sample_row(2, 2, &[x], &[y], [(&canvas.y, &mut out)]);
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

    #[test]
    fn a_map_that_is_not_a_map_is_refused() {
        let dir =
            std::env::temp_dir().join(format!("spoonstill-depth-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("bad.bin");
        std::fs::write(&path, b"SSDEPTH1\x02\x00\x00\x00\x02\x00\x00\x00").unwrap();
        assert!(DepthMap::read(&path).is_err());
        let mut good = b"SSDEPTH1".to_vec();
        good.extend(2u32.to_le_bytes());
        good.extend(2u32.to_le_bytes());
        good.extend([0xffu8; 8]);
        good.extend(vec![0xffu8; 2 * 4096]);
        std::fs::write(&path, &good).unwrap();
        let map = DepthMap::read(&path).unwrap();
        assert!((map.subject(0.3, 0.9) - 1.0).abs() < 1e-6);

        // Any part of it given back as zeros, and the length intact.
        for hole in [16..18, 22..24, 24..24 + 8192] {
            let mut damaged = good.clone();
            damaged[hole.clone()].fill(0);
            std::fs::write(&path, &damaged).unwrap();
            assert!(DepthMap::read(&path).is_err(), "zeros at {hole:?}");
        }
        // A picture with no depth at all is zeros throughout, and whole.
        good[16..].fill(0);
        std::fs::write(&path, &good).unwrap();
        assert!(DepthMap::read(&path).is_ok());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A drawer over a canvas of noise and a map as uneven, part way through a
    /// push that turns and breathes.
    fn noisy((out_w, out_h): (usize, usize), crop: [f32; 4], beside: Option<Beside>) -> Drawer {
        use spoonstill_core::shot::{Ease, Key, ShotKind};

        let (cw, ch) = (out_w + 64, out_h + 36);
        let y: Vec<u8> = (0..cw * ch)
            .map(|k| ((k * 37 + (k / cw) * 13) & 0xff) as u8)
            .collect();
        let u: Vec<u8> = (0..(cw / 2) * (ch / 2))
            .map(|k| ((k * 19 + 41) & 0xff) as u8)
            .collect();
        let v: Vec<u8> = (0..(cw / 2) * (ch / 2))
            .map(|k| ((k * 53 + 97) & 0xff) as u8)
            .collect();
        let near: Vec<f32> = (0..64 * 36)
            .map(|k| ((k * 29) % 100) as f32 / 100.0)
            .collect();
        Drawer {
            canvas: Canvas::new(cw, ch, y, u, v),
            vignette: Vignette::for_size(out_w, out_h),
            depth: DepthMap {
                width: 64,
                height: 36,
                near,
                grid: vec![0.5; 64 * 64],
            },
            shot: Shot {
                kind: ShotKind::Push,
                keys: [
                    Key {
                        t: 0.0,
                        z: 1.01,
                        cx: 0.5,
                        cy: 0.5,
                    },
                    Key {
                        t: 1.0,
                        z: 1.15,
                        cx: 0.68,
                        cy: 0.38,
                    },
                    Key {
                        t: 1.0,
                        z: 1.15,
                        cx: 0.68,
                        cy: 0.38,
                    },
                ],
                count: 2,
                eases: [Ease::Even; 2],
                bubble: true,
            },
            living: Living {
                amp: 0.0085,
                dx: 1.0,
                dy: -0.22,
                focus: 0.42,
                phase: 1.35,
                breath: 0.0035,
                rot: 0.62,
            },
            frames: 90,
            fps: 30,
            out_w,
            out_h,
            crop,
            beside,
            scale: 1.32,
        }
    }

    #[test]
    fn the_fast_frame_drawer_matches_the_pixel_by_pixel_reference() {
        fn bilinear_ref(plane: &[u8], w: usize, h: usize, x: f32, y: f32) -> u8 {
            let x = x.clamp(0.0, (w - 1) as f32);
            let y = y.clamp(0.0, (h - 1) as f32);
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            let (x0, y0) = (x as usize, y as usize);
            let (x1, y1) = ((x0 + 1).min(w - 1), (y0 + 1).min(h - 1));
            let (fx, fy) = (x - x0 as f32, y - y0 as f32);
            let p = |xx: usize, yy: usize| f32::from(plane[yy * w + xx]);
            let top = p(x0, y0) + (p(x1, y0) - p(x0, y0)) * fx;
            let bottom = p(x0, y1) + (p(x1, y1) - p(x0, y1)) * fx;
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            let v = (top + (bottom - top) * fy + 0.5) as u8;
            v
        }

        fn draw_reference(drawer: &Drawer, i: u32, out: &mut [u8]) {
            let (w, h) = (drawer.out_w, drawer.out_h);
            let (z, cx, cy, angle) = drawer.camera(i);
            let d = drawer.living.at(i, drawer.frames, drawer.fps, w as u32);
            let (sin, cos) = angle.to_radians().sin_cos();
            let (cw, ch) = (drawer.canvas.width as f64, drawer.canvas.height as f64);
            let [x0, y0, fw, fh] = drawer.crop;
            let focus = drawer.living.focus as f32;
            let clip = living::DEPTH_CLIP as f32;
            let to_canvas = |x: f64, y: f64| {
                let (a, b) = (x - w as f64 / 2.0, y - h as f64 / 2.0);
                let (a, b) = (a * cos - b * sin, a * sin + b * cos);
                (cx + a / (w as f64 * z), cy + b / (h as f64 * z))
            };
            let (gw, gh) = (w / STEP + 2, h / STEP + 2);
            let mut map_x = vec![0f32; gw * gh];
            let mut map_y = vec![0f32; gw * gh];
            for gy in 0..gh {
                for gx in 0..gw {
                    let (x, y) = ((gx * STEP) as f64, (gy * STEP) as f64);
                    let (u, v) = to_canvas(x, y);
                    #[allow(clippy::cast_possible_truncation)]
                    let (px, py) = (x0 + u as f32 * fw, y0 + v as f32 * fh);
                    let here = drawer.depth.at(px, py);
                    let share = f64::from(match drawer.beside {
                        None => 1.0,
                        Some(Beside::Across) => hold(px),
                        Some(Beside::Down) => hold(py),
                    });
                    let dd = (here - focus).clamp(-clip, clip);
                    let ox =
                        f64::from(dd) * -d.sx - d.breath * f64::from(here) * (x - w as f64 / 2.0);
                    let oy =
                        f64::from(dd) * -d.sy - d.breath * f64::from(here) * (y - h as f64 / 2.0);
                    let (u, v) = to_canvas(x + share * ox, y + share * oy);
                    #[allow(clippy::cast_possible_truncation)]
                    {
                        map_x[gy * gw + gx] = (u * cw) as f32;
                        map_y[gy * gw + gx] = (v * ch) as f32;
                    }
                }
            }
            let (luma, chroma) = out.split_at_mut(w * h);
            let (cb, cr) = chroma.split_at_mut((w / 2) * (h / 2));
            let c = &drawer.canvas;
            let mut row_x = vec![0f32; gw];
            let mut row_y = vec![0f32; gw];
            let fill = |j: usize, fy: f32, row_x: &mut [f32], row_y: &mut [f32]| {
                let (a, b) = (j * gw, (j + 1) * gw);
                for i in 0..gw {
                    row_x[i] = map_x[a + i] + (map_x[b + i] - map_x[a + i]) * fy;
                    row_y[i] = map_y[a + i] + (map_y[b + i] - map_y[a + i]) * fy;
                }
            };
            let at = |p: usize| (p as f32 + 0.5) / STEP as f32;
            for y in 0..h {
                fill(y / STEP, at(y) - (y / STEP) as f32, &mut row_x, &mut row_y);
                let line = &mut luma[y * w..(y + 1) * w];
                for (x, px) in line.iter_mut().enumerate() {
                    let i = x / STEP;
                    let fx = at(x) - i as f32;
                    let sx = row_x[i] + (row_x[i + 1] - row_x[i]) * fx;
                    let sy = row_y[i] + (row_y[i + 1] - row_y[i]) * fx;
                    *px = bilinear_ref(&c.y, c.width, c.height, sx - 0.5, sy - 0.5);
                }
            }
            let (hw, hh) = (w / 2, h / 2);
            let (chw, chh) = (c.width / 2, c.height / 2);
            let at = |p: usize| (2 * p + 1) as f32 / STEP as f32;
            for y in 0..hh {
                let j = (2 * y + 1) / STEP;
                fill(j, at(y) - j as f32, &mut row_x, &mut row_y);
                for x in 0..hw {
                    let i = (2 * x + 1) / STEP;
                    let fx = at(x) - i as f32;
                    let sx = (row_x[i] + (row_x[i + 1] - row_x[i]) * fx) / 2.0;
                    let sy = (row_y[i] + (row_y[i + 1] - row_y[i]) * fx) / 2.0;
                    cb[y * hw + x] = bilinear_ref(&c.u, chw, chh, sx - 0.5, sy - 0.5);
                    cr[y * hw + x] = bilinear_ref(&c.v, chw, chh, sx - 0.5, sy - 0.5);
                }
            }

            // The vignette as FFmpeg's `geq` and `lut2` work it out (D-224).
            for (plane, pw, ph, toward) in [
                (&mut *luma, w, h, 16.0),
                (cb, hw, hh, 128.0),
                (cr, hw, hh, 128.0),
            ] {
                for (k, px) in plane.iter_mut().enumerate() {
                    let (x, y) = ((k % pw) as f64, (k / pw) as f64);
                    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                    let kept = (255.0 * motion::vignette(x, y, pw as f64, ph as f64)) as u8;
                    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                    {
                        *px = ((f64::from(*px) - toward) * f64::from(kept) / 255.0 + toward) as u8;
                    }
                }
            }
        }

        // The last two are panels (D-240): the canvas is wider than the
        // picture, then taller.
        let filled = [0.02, 0.0, 0.96, 1.0];
        for (out_w, out_h, crop, beside) in [
            (320usize, 180usize, filled, None),
            (322, 182, filled, None),
            (1920, 1080, filled, None),
            (320, 180, [-1.0, 0.0, 3.0, 1.0], Some(Beside::Across)),
            (320, 180, [0.0, -0.5, 1.0, 2.0], Some(Beside::Down)),
        ] {
            let drawer = noisy((out_w, out_h), crop, beside);

            let mut fast = vec![0u8; drawer.frame_len()];
            let mut slow = vec![0u8; drawer.frame_len()];
            let mut scratch = Scratch::default();
            let frames_to_check: &[u32] = if out_w == 1920 {
                &[0, 3, 45, 89]
            } else {
                &[0, 1, 4, 30, 89]
            };
            for &frame in frames_to_check {
                drawer.draw_with(frame, &mut fast, &mut scratch);
                draw_reference(&drawer, frame, &mut slow);
                assert_eq!(
                    fast, slow,
                    "{out_w}x{out_h} frame {frame}: fast drawer diverged from reference"
                );
            }

            if out_w == 1920 && !cfg!(debug_assertions) {
                let n = 20u32;
                let t0 = std::time::Instant::now();
                for f in 0..n {
                    draw_reference(&drawer, f, &mut slow);
                }
                let ref_ms = t0.elapsed().as_secs_f64() * 1000.0 / f64::from(n);
                let t1 = std::time::Instant::now();
                for f in 0..n {
                    drawer.draw_with(f, &mut fast, &mut scratch);
                }
                let fast_ms = t1.elapsed().as_secs_f64() * 1000.0 / f64::from(n);
                println!(
                    "1080p living Drawer: reference {ref_ms:.2} ms/frame -> fast {fast_ms:.2} ms/frame ({:.2}x)",
                    ref_ms / fast_ms
                );
            }
        }
    }

    /// D-247. The vignette was FFmpeg's, a mask it worked out again in every
    /// scene and laid over every frame, as it still does after `zoompan`. A
    /// frame drawn with it, and the same frame drawn without and given to that
    /// filter, are the same bytes.
    ///
    /// One frame for both, never two films: on Intel, FFmpeg's scaler leaves a
    /// row here and there a level off, and a film's still is enlarged by one
    /// amount for `zoompan` and by another for the drawer.
    #[test]
    fn the_drawn_vignette_is_ffmpegs_bit_for_bit() {
        use spoonstill_core::geometry::Aspect;
        use spoonstill_core::motion::{Anchor, Camera, MotionKind, MotionSpec};

        let dir = std::env::temp_dir().join(format!("spoonstill-vignette-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("a folder of its own");
        let raw = dir.join("plain.yuv");
        for aspect in [
            Aspect::Landscape16x9,
            Aspect::Portrait9x16,
            Aspect::Square1x1,
        ] {
            let output = OutputSpec::new(aspect, 720, 30).expect("a size");
            let (w, h) = (output.width() as usize, output.height() as usize);
            let mut drawer = noisy((w, h), [0.02, 0.0, 0.96, 1.0], None);
            let mut drawn = vec![0; drawer.frame_len()];
            drawer.draw(45, &mut drawn);
            // 255 of 255 is all of its light.
            drawer.vignette = Arc::new(Vignette {
                width: w,
                height: h,
                luma: vec![255; w * h],
                chroma: vec![255; (w / 2) * (h / 2)],
            });
            let mut plain = vec![0; drawer.frame_len()];
            drawer.draw(45, &mut plain);
            std::fs::write(&raw, &plain).expect("the plain frame");

            let mut spec =
                MotionSpec::new(MotionKind::ZoomIn, 0.1, Anchor::Center).with_camera(Camera::Recap);
            spec.shot = Some(drawer.shot);
            let still = SourceGeometry::new(1600, 900, 1, 1).expect("a size");
            let chain = motion::build_filter(still, output, Fit::Crop, spec, 1);
            let (_, vignette) = chain
                .split_once(",format=yuv420p[vg")
                .expect("what follows `zoompan` begins with the vignette");
            let mut command = FfmpegCommand::new(Tools::from_env().ffmpeg());
            command
                .args(["-hide_banner", "-loglevel", "error"])
                .args(["-f", "rawvideo", "-pixel_format", "yuv420p"])
                .arg("-video_size")
                .arg(format!("{w}x{h}"))
                .input(&raw)
                .arg("-vf")
                .arg(format!("format=yuv420p[vg{vignette}"))
                .args(["-f", "rawvideo", "-"]);
            let done = command.spawn().and_then(|child| child.wait());
            let filtered = done.and_then(|done| done.ok()).expect("it runs").stdout;

            let apart = |a: &[u8], b: &[u8]| {
                assert_eq!(a.len(), b.len(), "{aspect:?}");
                a.iter().zip(b).filter(|(a, b)| a != b).count()
            };
            assert_eq!(apart(&filtered, &drawn), 0, "{aspect:?}: bytes that differ");
            assert!(apart(&plain, &drawn) > 0, "{aspect:?}: a vignette shows");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
