//! Living pictures, rendered by real FFmpeg from frames spoonstill draws
//! (D-225).
//!
//! Two things are measured off the segments, one row of pixels a frame:
//!
//! - **The camera is `zoompan`'s.** With the depth travel at zero, a drawn
//!   pan puts a white box where `zoompan`'s pan puts it, frame for frame.
//! - **Near moves against far.** A white box marked near on a black field
//!   marked far slides across the shot by the amount Recap Forge's formula
//!   gives, while the field stays where it is.

mod common;

use std::path::{Path, PathBuf};

use spoonstill_core::living::Living;
use spoonstill_core::motion::{Anchor, Camera, MotionKind, MotionSpec};
use spoonstill_core::shot::{Ease, Key, Shot, ShotKind};
use spoonstill_core::{Aspect, Fit, OutputSpec};
use spoonstill_media::living::LivingShot;
use spoonstill_media::scene::{Cancel, SceneRequest, render_scene};

const W: u32 = 1600;
const H: u32 = 900;
const BOX_W: u32 = 400;
const BOX_H: u32 = 300;

/// A depth map in the kit's format: the centred box near (1), the rest far
/// (0), sharp-edged so the box moves as one piece.
fn depth_map(dir: &Path) -> PathBuf {
    let (mw, mh) = (640usize, 360usize);
    let near = |x: f64, y: f64| {
        let (bx, by) = (
            f64::from(BOX_W) / f64::from(W),
            f64::from(BOX_H) / f64::from(H),
        );
        ((x - 0.5).abs() < bx / 2.0 + 0.01 && (y - 0.5).abs() < by / 2.0 + 0.01) as u8 as f64
    };
    let mut bytes = b"SSDEPTH1".to_vec();
    bytes.extend((mw as u32).to_le_bytes());
    bytes.extend((mh as u32).to_le_bytes());
    for y in 0..mh {
        for x in 0..mw {
            let v = near((x as f64 + 0.5) / mw as f64, (y as f64 + 0.5) / mh as f64);
            bytes.extend(((v * 65535.0) as u16).to_le_bytes());
        }
    }
    for y in 0..64 {
        for x in 0..64 {
            let v = near((f64::from(x) + 0.5) / 64.0, (f64::from(y) + 0.5) / 64.0);
            bytes.extend(((v * 65535.0) as u16).to_le_bytes());
        }
    }
    let path = dir.join("box.depth");
    std::fs::write(&path, bytes).expect("map written");
    path
}

fn pan() -> Shot {
    let key = |t, cx| Key {
        t,
        z: 1.2,
        cx,
        cy: 0.5,
    };
    Shot {
        kind: ShotKind::Pan,
        keys: [key(0.0, 0.3), key(1.0, 0.7), key(1.0, 0.7)],
        count: 2,
        ease: Ease::InOutSine,
        bubble: false,
    }
}

fn still_shot() -> Shot {
    let key = |t| Key {
        t,
        z: 1.1,
        cx: 0.5,
        cy: 0.5,
    };
    Shot {
        kind: ShotKind::Drift,
        keys: [key(0.0), key(1.0), key(1.0)],
        count: 2,
        ease: Ease::InOutSine,
        bubble: false,
    }
}

fn render(
    dir: &Path,
    name: &str,
    shot: Shot,
    living: Option<LivingShot>,
) -> (PathBuf, u32, OutputSpec) {
    let output = OutputSpec::new(Aspect::Landscape16x9, 1080, 30).unwrap();
    let out = dir.join(format!("{name}.mp4"));
    let mut request = SceneRequest::new(
        common::boxed_still(W, H, BOX_W, BOX_H),
        common::narration(3.0),
        out.clone(),
        output,
    );
    let mut motion =
        MotionSpec::new(MotionKind::ZoomIn, 0.1, Anchor::Center).with_camera(Camera::Recap);
    motion.shot = Some(shot);
    request.motion = Some(motion);
    request.living = living;
    request.encode.preset = "veryfast".to_string();
    let rendered = render_scene(
        &common::tools(),
        &request,
        &Cancel::new(),
        &spoonstill_core::diagnostics::Noop,
        &mut |_| {},
    )
    .unwrap_or_else(|e| panic!("{name}: {e}"));
    (out, rendered.frames, output)
}

/// The white run's middle on one row, in pixels.
fn middle(row: &[u8]) -> f64 {
    let white: Vec<usize> = (0..row.len()).filter(|&x| row[x] > 128).collect();
    assert!(!white.is_empty(), "the box is on screen");
    (white[0] + white[white.len() - 1]) as f64 / 2.0
}

fn flat(focus: f64) -> Living {
    Living {
        amp: 0.0,
        dx: 1.0,
        dy: 0.0,
        focus,
        phase: 0.0,
        breath: 0.0,
        rot: 0.0,
    }
}

#[test]
fn with_no_depth_travel_the_drawn_camera_is_zoompans() {
    let dir = common::out_dir("living-camera");
    let depth = depth_map(&dir);
    let (zoompan, frames, output) = render(&dir, "zoompan", pan(), None);
    let (drawn, drawn_frames, _) = render(
        &dir,
        "drawn",
        pan(),
        Some(LivingShot {
            depth,
            living: flat(0.0),
        }),
    );
    assert_eq!(frames, drawn_frames);
    let a = common::row_luma(&zoompan, output.width(), output.height() / 2);
    let b = common::row_luma(&drawn, output.width(), output.height() / 2);
    assert_eq!(a.len(), b.len());
    let mut worst: f64 = 0.0;
    for (i, (ra, rb)) in a.iter().zip(&b).enumerate() {
        let gap = (middle(ra) - middle(rb)).abs();
        worst = worst.max(gap);
        assert!(
            gap <= 1.5,
            "frame {i}: zoompan {} drawn {}",
            middle(ra),
            middle(rb)
        );
    }
    // And the pan really moved, or the comparison proves nothing.
    assert!((middle(&a[0]) - middle(&a[a.len() - 1])).abs() > 300.0);
    eprintln!("largest gap between the cameras: {worst:.2} px");
}

#[test]
fn the_near_box_slides_against_the_far_field_by_recap_forges_amount() {
    let dir = common::out_dir("living-depth");
    let depth = depth_map(&dir);
    let living = Living {
        amp: spoonstill_core::living::AMPLITUDE,
        ..flat(0.0)
    };
    let (video, frames, output) = render(
        &dir,
        "living",
        still_shot(),
        Some(LivingShot { depth, living }),
    );
    let rows = common::row_luma(&video, output.width(), output.height() / 2);
    let centre = f64::from(output.width()) / 2.0;
    for (i, row) in rows.iter().enumerate() {
        // Recap Forge: offset −dd·sx, dd the depth difference clipped at
        // 0.55; a pixel shows what lies `offset` to its side, so the box
        // appears moved by +0.55·sx.
        let d = living.at(i as u32, frames, output.fps(), output.width());
        let expected = centre + 0.55 * d.sx;
        let got = middle(row);
        assert!(
            (got - expected).abs() <= 1.5,
            "frame {i}: box middle {got:.1}, Recap Forge's formula {expected:.1}"
        );
    }
    let travel = middle(&rows[rows.len() - 1]) - middle(&rows[0]);
    assert!(travel > 15.0, "the box crossed {travel:.1} px");
    // The far field does not move: away from the box, every frame's row is
    // the same black.
    for row in &rows {
        assert!(
            row[..200]
                .iter()
                .chain(&row[row.len() - 200..])
                .all(|&v| v < 40)
        );
    }
}

/// How long one 1080p frame takes to draw, single-threaded. Not a gate;
/// `cargo test --release -- --ignored --nocapture` prints it.
#[test]
#[ignore = "a timing, not a check"]
fn time_one_frame() {
    use spoonstill_core::SourceGeometry;
    use spoonstill_media::living::Drawer;
    let dir = common::out_dir("living-timing");
    let depth = depth_map(&dir);
    let output = OutputSpec::new(Aspect::Landscape16x9, 1080, 30).unwrap();
    let motion =
        MotionSpec::new(MotionKind::ZoomIn, 0.1, Anchor::Center).with_camera(Camera::Recap);
    let living = Living {
        amp: 0.0085,
        rot: 0.6,
        breath: 0.0035,
        ..flat(0.2)
    };
    let drawer = Drawer::new(
        &common::tools(),
        &common::boxed_still(W, H, BOX_W, BOX_H),
        SourceGeometry::new(W, H, 1, 1).unwrap(),
        output,
        Fit::Crop,
        motion,
        pan(),
        &LivingShot { depth, living },
        120,
    )
    .unwrap();
    let mut frame = vec![0u8; drawer.frame_len()];
    let started = std::time::Instant::now();
    for i in 0..60 {
        drawer.draw(i, &mut frame);
    }
    eprintln!(
        "{:.1} ms a frame",
        started.elapsed().as_secs_f64() * 1000.0 / 60.0
    );
}
