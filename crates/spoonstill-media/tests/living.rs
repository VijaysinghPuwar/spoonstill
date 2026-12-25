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
use spoonstill_core::transition::Transition;
use spoonstill_core::{Aspect, Fit, OutputSpec, SourceGeometry};
use spoonstill_media::command::FfmpegCommand;
use spoonstill_media::living::LivingShot;
use spoonstill_media::scene::{Cancel, PreviousShot, SceneRequest, TransitionIn, render_scene};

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
        eases: [Ease::Even; 2],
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
        eases: [Ease::Even; 2],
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

/// How far apart two stretches of `yuv420p` frames are: the largest difference
/// between the averages of two 16 by 16 blocks in the same place.
fn furthest(a: &[u8], b: &[u8], (w, h): (usize, usize)) -> f64 {
    let planes = [
        (0, w, h),
        (w * h, w / 2, h / 2),
        (w * h * 5 / 4, w / 2, h / 2),
    ];
    let frame = w * h * 3 / 2;
    let mut most: f64 = 0.0;
    for (a, b) in a.chunks_exact(frame).zip(b.chunks_exact(frame)) {
        for (from, wide, high) in planes {
            for top in (0..high).step_by(16) {
                for left in (0..wide).step_by(16) {
                    let rows = top..(top + 16).min(high);
                    let across = left..(left + 16).min(wide);
                    let pixels = (rows.len() * across.len()) as f64;
                    let sum = |of: &[u8]| -> f64 {
                        let row = |y: usize| &of[from + y * wide..][across.clone()];
                        rows.clone().flat_map(row).map(|&v| f64::from(v)).sum()
                    };
                    most = most.max((sum(a) - sum(b)).abs() / pixels);
                }
            }
        }
    }
    most
}

/// D-247. After its camera a drawn picture gets what `zoompan`'s gets: the
/// grade, and one vignette. A picture of one colour looks the same wherever the
/// camera is, so those are all there is to see in it.
///
/// Block by block and not byte by byte, because on Intel FFmpeg's scaler leaves
/// such a picture a level off in a row here and there, and the two paths enlarge
/// it by different amounts. That the two vignettes are the same bytes is held in
/// `living.rs`, on one frame given to both.
#[test]
fn a_drawn_picture_has_the_grade_and_the_vignette_zoompans_has() {
    let dir = common::out_dir("living-vignette");
    let depth = depth_map(&dir);
    let output = OutputSpec::new(Aspect::Landscape16x9, 720, 30).unwrap();
    let (w, h) = (output.width() as usize, output.height() as usize);
    let frames_of = |segment: &Path| {
        let raw = segment.with_extension("yuv");
        let mut c = FfmpegCommand::new(common::tools().ffmpeg());
        c.args(["-hide_banner", "-loglevel", "error", "-y"])
            .input(segment)
            .args(["-map", "0:v", "-f", "rawvideo"])
            .arg(&raw);
        common::run(c);
        let frames = std::fs::read(&raw).expect("the frames");
        let _ = std::fs::remove_file(&raw);
        frames
    };
    for colour in ["0x8a5f3c", "0x1d3f86", "0xe9e4d8"] {
        let picture = dir.join(format!("{colour}.png"));
        let mut c = FfmpegCommand::new(common::tools().ffmpeg());
        c.args(["-hide_banner", "-loglevel", "error", "-y", "-f", "lavfi"])
            .arg("-i")
            .arg(format!("color=c={colour}:s=1600x900,format=rgb24"))
            .args(["-frames:v", "1"])
            .arg(&picture);
        common::run(c);
        let segment = |living: Option<LivingShot>| {
            let path = if living.is_some() {
                "drawn"
            } else {
                "filtered"
            };
            let out = dir.join(format!("{colour}-{path}.mp4"));
            let mut request =
                SceneRequest::new(picture.clone(), common::narration(0.5), out.clone(), output);
            let mut motion =
                MotionSpec::new(MotionKind::ZoomIn, 0.1, Anchor::Center).with_camera(Camera::Recap);
            motion.shot = Some(still_shot());
            request.motion = Some(motion);
            request.living = living;
            request.encode.preset = "veryfast".to_string();
            render_scene(
                &common::tools(),
                &request,
                &Cancel::new(),
                &spoonstill_core::diagnostics::Noop,
                &mut |_| {},
            )
            .unwrap_or_else(|e| panic!("{colour} {path}: {e}"));
            frames_of(&out)
        };
        let filtered = segment(None);
        let drawn = segment(Some(LivingShot {
            depth: depth.clone(),
            living: flat(0.0),
        }));
        assert_eq!(filtered.len(), drawn.len(), "{colour}");
        assert!(
            filtered.len() >= 15 * w * h * 3 / 2,
            "{colour}: half a second"
        );
        let apart = furthest(&filtered, &drawn, (w, h));
        println!("{colour}: no block's average is further apart than {apart:.2} levels");
        assert!(apart < 1.0, "{colour}: {apart:.2} levels apart");
        // The vignette is there to be compared: a corner keeps four fifths of
        // the light above black that the middle has.
        let light = |x: usize, y: usize| f64::from(drawn[y * w + x]) - 16.0;
        let corner = light(2, 2) / light(w / 2, h / 2);
        assert!((0.75..0.86).contains(&corner), "{colour}: {corner:.2}");
    }
}

/// D-250. An FFmpeg that takes its frames from us is not waited for on Stop.
///
/// The stand-in decodes the picture and then reads none of the frames, as an
/// FFmpeg does that is held up writing to a disk that has stalled. The bound is
/// the time the old ladder spent asking it to finish, which nothing can be
/// quicker than that asks first.
#[cfg(unix)]
#[test]
fn stop_does_not_wait_for_an_ffmpeg_that_cannot_be_asked() {
    use std::os::unix::fs::PermissionsExt;

    let dir = common::out_dir("living_stop");
    let started = dir.join("started");
    let stand_in = dir.join("ffmpeg");
    let script = format!(
        "#!/bin/sh\ncase \"$*\" in *pipe:0*) : >'{}'; exec sleep 30;; esac\nexec '{}' \"$@\"\n",
        started.display(),
        common::tools().ffmpeg().display()
    );
    std::fs::write(&stand_in, script).unwrap();
    std::fs::set_permissions(&stand_in, std::fs::Permissions::from_mode(0o755)).unwrap();
    let tools = spoonstill_media::Tools::at(&stand_in, common::tools().ffprobe());

    let mut request = SceneRequest::new(
        common::boxed_still(W, H, BOX_W, BOX_H),
        common::narration(3.0),
        dir.join("stopped.mp4"),
        OutputSpec::new(Aspect::Landscape16x9, 360, 30).unwrap(),
    );
    let mut motion =
        MotionSpec::new(MotionKind::ZoomIn, 0.1, Anchor::Center).with_camera(Camera::Recap);
    motion.shot = Some(still_shot());
    request.motion = Some(motion);
    request.living = Some(LivingShot {
        depth: depth_map(&dir),
        living: flat(0.5),
    });

    let cancel = Cancel::new();
    let (waited, error) = std::thread::scope(|scope| {
        let render = scope.spawn(|| {
            render_scene(
                &tools,
                &request,
                &cancel,
                &spoonstill_core::diagnostics::Noop,
                &mut |_| {},
            )
        });
        while !started.exists() && !render.is_finished() {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let asked = std::time::Instant::now();
        cancel.request();
        let outcome = render.join().expect("the render came back");
        (asked.elapsed(), outcome.expect_err("it was stopped"))
    });
    assert!(error.was_stopped(), "{error}");
    assert!(
        waited < spoonstill_media::command::CANCEL_GRACE,
        "Stop took {waited:?}"
    );
}

/// D-253. A scene whose living picture cannot be drawn is a scene all the same,
/// and is not left under the name of the one that was asked for. It used to be,
/// and stood flat in every film made after.
#[test]
fn a_scene_that_could_not_be_drawn_living_is_not_kept_as_one_that_was() {
    let dir = common::out_dir("living_stand_in");
    let still = common::boxed_still(W, H, BOX_W, BOX_H);
    let (asked, flat_one) = (dir.join("asked.mp4"), dir.join("flat.mp4"));
    let motion = MotionSpec {
        shot: Some(still_shot()),
        ..MotionSpec::new(MotionKind::ZoomIn, 0.1, Anchor::Center).with_camera(Camera::Recap)
    };
    let living = |depth: PathBuf| LivingShot {
        depth,
        living: flat(0.5),
    };
    let (there, gone) = (depth_map(&dir), dir.join("gone.depth"));
    let made = |own: &Path, before: &Path| {
        let _ = (
            std::fs::remove_file(&asked),
            std::fs::remove_file(&flat_one),
        );
        let mut request = SceneRequest::new(
            still.clone(),
            common::narration(0.5),
            asked.clone(),
            OutputSpec::new(Aspect::Landscape16x9, 360, 30).unwrap(),
        );
        request.stand_in = Some(flat_one.clone());
        request.motion = Some(motion);
        request.living = Some(living(own.to_path_buf()));
        request.transition = Some(TransitionIn {
            kind: Transition::Dissolve,
            frames: 6,
            previous: Some(PreviousShot {
                image: still.clone(),
                geometry: SourceGeometry::new(W, H, 1, 1).unwrap(),
                motion,
                living: Some(living(before.to_path_buf())),
            }),
        });
        let made = render_scene(
            &common::tools(),
            &request,
            &Cancel::new(),
            &spoonstill_core::diagnostics::Noop,
            &mut |_| {},
        )
        .expect("a scene all the same");
        assert_eq!(made.frames, 15);
        (made.path, asked.exists(), flat_one.exists())
    };
    assert_eq!(made(&there, &there), (asked.clone(), true, false));
    // Its own picture, and the one it dissolves out of.
    assert_eq!(made(&gone, &there), (flat_one.clone(), false, true));
    assert_eq!(made(&there, &gone), (flat_one.clone(), false, true));
}

/// How long one 1080p frame takes to draw, single-threaded. Not a gate;
/// `cargo test --release -- --ignored --nocapture` prints it.
#[test]
#[ignore = "a timing, not a check"]
fn time_one_frame() {
    use spoonstill_media::living::Drawer;
    let dir = common::out_dir("living-timing");
    let depth = depth_map(&dir);
    let output = OutputSpec::new(Aspect::Landscape16x9, 1080, 30).unwrap();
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
