//! The depth of a picture, as the kit wrote it (D-225).
//!
//! Depth Anything reads how near every part of a still is; [`crate::draw`]
//! moves the near parts against the far ones while the camera moves.

use std::path::{Path, PathBuf};

use spoonstill_core::lettering::Area;
use spoonstill_core::living::Living;

use crate::error::MediaError;

/// A living shot: its depth map and its move.
#[derive(Debug, Clone, PartialEq)]
pub struct LivingShot {
    /// The map the kit wrote for this picture.
    pub depth: PathBuf,
    /// How its depth travels.
    pub living: Living,
    /// What is written in the picture, in shares of it: a balloon lies on the
    /// picture and is not in it, so it stays where it is while the picture
    /// moves behind it, and its lines stay straight.
    pub still: Vec<Area>,
}

/// How far from what is written the picture moves as it would without it, as a
/// share of its long edge.
const FEATHER: f32 = 0.05;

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

    /// The same picture with these parts of it at the depth that does not move.
    pub(crate) fn still(mut self, parts: &[Area], focus: f64) -> DepthMap {
        #[allow(clippy::cast_possible_truncation, clippy::cast_precision_loss)]
        let (w, h, focus) = (self.width as f32, self.height as f32, focus as f32);
        let feather = FEATHER * w.max(h);
        for part in parts {
            #[allow(clippy::cast_possible_truncation)]
            let [left, top, right, bottom] =
                [part.left, part.top, part.right, part.bottom].map(|edge| edge as f32);
            let (left, right) = (left * w - 0.5, right * w - 0.5);
            let (top, bottom) = (top * h - 0.5, bottom * h - 0.5);
            let reach = |from: f32, until: f32, all: usize| {
                #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                let (from, until) = (
                    (from - feather).max(0.0) as usize,
                    (until + feather).max(0.0) as usize + 2,
                );
                from.min(all)..until.min(all)
            };
            for y in reach(top, bottom, self.height) {
                for x in reach(left, right, self.width) {
                    #[allow(clippy::cast_precision_loss)]
                    let (px, py) = (x as f32, y as f32);
                    let dx = (left - px).max(px - right).max(0.0);
                    let dy = (top - py).max(py - bottom).max(0.0);
                    let t = (1.0 - dx.hypot(dy) / feather).max(0.0);
                    let share = t * t * (3.0 - 2.0 * t);
                    let near = &mut self.near[y * self.width + x];
                    *near += (focus - *near) * share;
                }
            }
        }
        self
    }

    /// One that no file holds, for a test.
    #[cfg(test)]
    pub(crate) fn of(width: usize, height: usize, near: Vec<f32>) -> DepthMap {
        assert_eq!(near.len(), width * height);
        DepthMap {
            width,
            height,
            near,
            grid: vec![0.5; 64 * 64],
        }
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
    pub(crate) fn at(&self, x: f32, y: f32) -> f32 {
        bilinear_f32(
            &self.near,
            self.width,
            self.height,
            x * self.width as f32 - 0.5,
            y * self.height as f32 - 0.5,
        )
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

    /// What is written is at the depth that stays, all of it, and a little way
    /// from it the picture is as deep as it was; between the two nothing steps.
    #[test]
    fn what_is_written_does_not_move() {
        let (w, h) = (160, 90);
        let map = DepthMap::of(w, h, vec![0.9; w * h]);
        let words = Area {
            left: 0.25,
            top: 0.0,
            right: 0.5,
            bottom: 0.4,
        };
        let held = map.clone().still(&[words], 0.3);
        for (x, y) in [(0.26, 0.01), (0.49, 0.39), (0.37, 0.2), (0.26, 0.39)] {
            assert!((held.at(x, y) - 0.3).abs() < 1e-4, "{x} {y}");
        }
        for (x, y) in [(0.15, 0.2), (0.6, 0.2), (0.37, 0.55), (0.9, 0.9)] {
            assert!((held.at(x, y) - 0.9).abs() < 1e-4, "{x} {y}");
        }
        let along: Vec<f32> = (0..w).map(|x| held.near[20 * w + x]).collect();
        assert!(along.windows(2).all(|two| (two[1] - two[0]).abs() < 0.13));
        assert_eq!(map.clone().still(&[], 0.3).near, map.near);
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
}
