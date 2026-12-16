//! Drawing a living shot's frames (D-225).
//!
//! `zoompan` crops and scales; it cannot move one part of a picture against
//! another, and it cannot turn. A shot with a depth map therefore has its
//! frames drawn here — Recap Forge's `_camera_and_depth`: the camera's
//! window, the cut's punch, the turn and the depth travel folded into one
//! map per frame, and the still sampled once through it — and handed to
//! FFmpeg raw, where they get the same vignette, colour tail and encoder as
//! every other frame.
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
use std::time::Duration;

use spoonstill_core::geometry::{OutputSpec, SourceGeometry};
use spoonstill_core::living::{self, Living};
use spoonstill_core::motion::{self, MotionSpec};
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

/// The largest the still is ever enlarged to, as a multiple of the frame:
/// enough for the closest reveal (1.30), a punch (1.14) and a turn (1.03).
const MAX_CANVAS: f64 = 1.6;

/// The spacing, in output pixels, of the points the map is worked out at.
const STEP: usize = 4;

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
        Ok(DepthMap {
            width,
            height,
            near: read16(16, cells),
            grid: read16(16 + 2 * cells, 64 * 64),
        })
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

/// One living shot, ready to draw any of its frames.
pub struct Drawer {
    canvas: Canvas,
    depth: DepthMap,
    shot: Shot,
    living: Living,
    punch: f64,
    punch_frames: u32,
    frames: u32,
    fps: u32,
    out_w: usize,
    out_h: usize,
    /// Where the canvas sits in the whole picture, as fractions: the
    /// cover-fit crop.
    crop: [f32; 4],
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
        motion: MotionSpec,
        shot: Shot,
        living_shot: &LivingShot,
        frames: u32,
    ) -> Result<Drawer, MediaError> {
        let depth = DepthMap::read(&living_shot.depth)?;
        let living = living_shot.living;
        let (out_w, out_h) = (output.width() as usize, output.height() as usize);
        let aspect = f64::from(output.width()) / f64::from(output.height());
        let punch = motion.punch();
        let zmax = shot.keys().iter().map(|k| k.z).fold(1.0, f64::max);
        let scale = (zmax * (1.0 + punch) * living::turn_cover(living.rot / 2.0, aspect))
            .clamp(1.0, MAX_CANVAS);
        let even = |v: f64| {
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            let n = (v / 2.0).ceil() as u32 * 2;
            n.max(2)
        };
        let (cw, ch) = (
            even(f64::from(output.width()) * scale),
            even(f64::from(output.height()) * scale),
        );
        let canvas = canvas(tools, image, source, cw, ch)?;

        // The cover-fit crop, in fractions of the picture.
        let (num, den) = source.sar();
        let picture = f64::from(source.width()) * f64::from(num)
            / f64::from(den)
            / f64::from(source.height());
        #[allow(clippy::cast_possible_truncation)]
        let crop = if picture > aspect {
            let w = (aspect / picture) as f32;
            [(1.0 - w) / 2.0, 0.0, w, 1.0]
        } else {
            let h = (picture / aspect) as f32;
            [0.0, (1.0 - h) / 2.0, 1.0, h]
        };
        Ok(Drawer {
            canvas,
            depth,
            shot,
            living,
            punch,
            punch_frames: motion::punch_frames(output.fps()),
            frames: frames.max(1),
            fps: output.fps(),
            out_w,
            out_h,
            crop,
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
        let q = (f64::from(i) / f64::from(self.punch_frames.max(1))).min(1.0);
        let angle = self.living.angle(i, self.frames);
        let aspect = self.out_w as f64 / self.out_h as f64;
        let z = z * (1.0 + self.punch * (1.0 - q).powi(3)) * living::turn_cover(angle, aspect);
        let (cx, cy) = living::clamp(z, cx, cy);
        (z, cx, cy, angle)
    }

    /// Draw frame `i` into `out`, `yuv420p`.
    ///
    /// # Panics
    ///
    /// When `out` is not [`Drawer::frame_len`] long.
    pub fn draw(&self, i: u32, out: &mut [u8]) {
        assert_eq!(out.len(), self.frame_len());
        let (w, h) = (self.out_w, self.out_h);
        let (z, cx, cy, angle) = self.camera(i);
        let d = self.living.at(i, self.frames, self.fps, self.out_w as u32);
        let (sin, cos) = angle.to_radians().sin_cos();
        let (cw, ch) = (self.canvas.width as f64, self.canvas.height as f64);
        let [x0, y0, fw, fh] = self.crop;
        let focus = self.living.focus as f32;
        let clip = living::DEPTH_CLIP as f32;

        // The window in output pixels → canvas fractions.
        let to_canvas = |x: f64, y: f64| {
            let (a, b) = (x - w as f64 / 2.0, y - h as f64 / 2.0);
            let (a, b) = (a * cos - b * sin, a * sin + b * cos);
            (cx + a / (w as f64 * z), cy + b / (h as f64 * z))
        };

        // The map every STEP pixels, one node past the edge so every pixel
        // has nodes on both sides. Recap Forge works it out on every other
        // pixel; its depth is blurred over 1.4% of the width — 27 pixels at
        // 1080p — and the rest of the map is a straight line, so a node every
        // four pixels draws the same frame for half the work.
        let (gw, gh) = (w / STEP + 2, h / STEP + 2);
        let mut map_x = vec![0f32; gw * gh];
        let mut map_y = vec![0f32; gw * gh];
        for gy in 0..gh {
            for gx in 0..gw {
                let (x, y) = ((gx * STEP) as f64, (gy * STEP) as f64);
                let (u, v) = to_canvas(x, y);
                #[allow(clippy::cast_possible_truncation)]
                let here = self.depth.at(x0 + u as f32 * fw, y0 + v as f32 * fh);
                let dd = (here - focus).clamp(-clip, clip);
                #[allow(clippy::cast_possible_truncation)]
                let ox = f64::from(dd) * -d.sx - d.breath * f64::from(here) * (x - w as f64 / 2.0);
                #[allow(clippy::cast_possible_truncation)]
                let oy = f64::from(dd) * -d.sy - d.breath * f64::from(here) * (y - h as f64 / 2.0);
                let (u, v) = to_canvas(x + ox, y + oy);
                #[allow(clippy::cast_possible_truncation)]
                {
                    map_x[gy * gw + gx] = (u * cw) as f32;
                    map_y[gy * gw + gx] = (v * ch) as f32;
                }
            }
        }

        let (luma, chroma) = out.split_at_mut(w * h);
        let (cb, cr) = chroma.split_at_mut((w / 2) * (h / 2));
        let c = &self.canvas;
        // The map along one row of output, interpolated from its two grid
        // rows once rather than at every pixel.
        let mut row_x = vec![0f32; gw];
        let mut row_y = vec![0f32; gw];
        let fill = |j: usize, fy: f32, row_x: &mut [f32], row_y: &mut [f32]| {
            let (a, b) = (j * gw, (j + 1) * gw);
            for i in 0..gw {
                row_x[i] = map_x[a + i] + (map_x[b + i] - map_x[a + i]) * fy;
                row_y[i] = map_y[a + i] + (map_y[b + i] - map_y[a + i]) * fy;
            }
        };
        // Luma: pixel centre (X+½, Y+½) is grid position ((X+½)/STEP, …).
        let at = |p: usize| (p as f32 + 0.5) / STEP as f32;
        for y in 0..h {
            fill(y / STEP, at(y) - (y / STEP) as f32, &mut row_x, &mut row_y);
            let line = &mut luma[y * w..(y + 1) * w];
            for (x, px) in line.iter_mut().enumerate() {
                let i = x / STEP;
                let fx = at(x) - i as f32;
                let sx = row_x[i] + (row_x[i + 1] - row_x[i]) * fx;
                let sy = row_y[i] + (row_y[i + 1] - row_y[i]) * fx;
                *px = bilinear_u8(&c.y, c.width, c.height, sx - 0.5, sy - 0.5);
            }
        }
        // Chroma: sample (X, Y) sits at luma (2X+1, 2Y+1).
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
                cb[y * hw + x] = bilinear_u8(&c.u, chw, chh, sx - 0.5, sy - 0.5);
                cr[y * hw + x] = bilinear_u8(&c.v, chw, chh, sx - 0.5, sy - 0.5);
            }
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
        for i in 0..self.frames {
            if stop() {
                return i;
            }
            self.draw(i, &mut buffer);
            if sink.write_all(&buffer).is_err() {
                return i;
            }
        }
        let _ = sink.flush();
        self.frames
    }
}

/// The still, enlarged by FFmpeg into a `width` by `height` canvas.
fn canvas(
    tools: &Tools,
    image: &Path,
    source: SourceGeometry,
    width: u32,
    height: u32,
) -> Result<Canvas, MediaError> {
    let mut command = FfmpegCommand::new(tools.ffmpeg());
    command
        .args(["-hide_banner", "-nostats", "-loglevel", "error"])
        .input(image)
        .arg("-vf")
        .arg(motion::drawn_canvas_filter(source, width, height))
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
    Ok(Canvas {
        width: w,
        height: h,
        y: bytes,
        u,
        v,
    })
}

/// Bilinear sample of a plane, edges held.
fn bilinear_u8(plane: &[u8], w: usize, h: usize, x: f32, y: f32) -> u8 {
    let x = x.clamp(0.0, (w - 1) as f32);
    let y = y.clamp(0.0, (h - 1) as f32);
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

fn bilinear_f32(plane: &[f32], w: usize, h: usize, x: f32, y: f32) -> f32 {
    let x = x.clamp(0.0, (w - 1) as f32);
    let y = y.clamp(0.0, (h - 1) as f32);
    let (x0, y0) = (x as usize, y as usize);
    let (x1, y1) = ((x0 + 1).min(w - 1), (y0 + 1).min(h - 1));
    let (fx, fy) = (x - x0 as f32, y - y0 as f32);
    let p = |xx: usize, yy: usize| plane[yy * w + xx];
    let top = p(x0, y0) + (p(x1, y0) - p(x0, y0)) * fx;
    let bottom = p(x0, y1) + (p(x1, y1) - p(x0, y1)) * fx;
    top + (bottom - top) * fy
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bilinear_lands_on_pixels_and_between_them() {
        let plane = [0u8, 100, 200, 50];
        assert_eq!(bilinear_u8(&plane, 2, 2, 0.0, 0.0), 0);
        assert_eq!(bilinear_u8(&plane, 2, 2, 1.0, 0.0), 100);
        assert_eq!(bilinear_u8(&plane, 2, 2, 0.5, 0.0), 50);
        assert_eq!(bilinear_u8(&plane, 2, 2, 0.5, 0.5), 88);
        // Held at the edges, never read past them.
        assert_eq!(bilinear_u8(&plane, 2, 2, -3.0, 9.0), 200);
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
        good.extend([0u8; 8]);
        good.extend(vec![0xffu8; 2 * 4096]);
        std::fs::write(&path, &good).unwrap();
        let map = DepthMap::read(&path).unwrap();
        assert!((map.subject(0.3, 0.9) - 1.0).abs() < 1e-6);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
