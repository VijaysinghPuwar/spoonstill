//! Living pictures, on segments encoded from the frames spoonstill draws
//! (D-225, D-254).
//!
//! What is measured is one row of pixels a frame. A white box marked near on a
//! black field marked far slides across the shot by the amount its plan says,
//! while the field stays where it is; and a scene whose depth cannot be used is
//! drawn all the same, with near and far together.

mod common;

use std::path::{Path, PathBuf};

use spoonstill_core::living::Living;
use spoonstill_core::motion::{Anchor, Camera, MotionKind, MotionSpec};
use spoonstill_core::shot::{Key, Shot, ShotKind};
use spoonstill_core::transition::Transition;
use spoonstill_core::window::Window;
use spoonstill_core::{Aspect, OutputSpec, SourceGeometry};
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

/// The camera a little way in, and standing still.
fn still_shot() -> Shot {
    let at = Window::close(1.1, (0.5, 0.5));
    let keys = [Key { t: 0.0, at }, Key { t: 3.0, at }];
    Shot::new(ShotKind::Hold, &keys, 0.0)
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
        focus,
        dx: 1.0,
        ..Living::FLAT
    }
}

#[test]
fn the_near_box_slides_against_the_far_field_by_what_was_planned() {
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
        Some(LivingShot {
            depth,
            living,
            still: Vec::new(),
        }),
    );
    let rows = common::row_luma(&video, output.width(), output.height() / 2);
    let centre = f64::from(output.width() - 1) / 2.0;
    for (i, row) in rows.iter().enumerate() {
        // A pixel shows what is `-dd·sx` to its side, `dd` being how much
        // nearer it is than what stays still, up to 0.55: so the box is seen
        // moved by 0.55·sx.
        let share = i as f64 / f64::from(frames);
        let expected = centre + 0.55 * living.at(&Window::WHOLE, share, 1920.0).sx;
        let got = middle(row);
        assert!(
            (got - expected).abs() <= 1.5,
            "frame {i}: box middle {got:.1}, not {expected:.1}"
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

/// D-224. A drawn picture has the grade: a little more colour and contrast than
/// the file, the same as FFmpeg's `eq` gives it. Three flat colours, each read
/// in the middle, where the vignette takes nothing.
#[test]
fn a_drawn_picture_has_the_grade() {
    let dir = common::out_dir("living-grade");
    let output = OutputSpec::new(Aspect::Landscape16x9, 720, 30).unwrap();
    let (w, h) = (output.width() as usize, output.height() as usize);
    let middle = |raw: &Path| {
        let bytes = std::fs::read(raw).expect("the frames");
        let half = h / 4 * (w / 2) + w / 4;
        [
            bytes[h / 2 * w + w / 2],
            bytes[w * h + half],
            bytes[w * h * 5 / 4 + half],
        ]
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
        let raw = dir.join("one.yuv");
        let one = |input: &Path, filter: &str| {
            let mut c = FfmpegCommand::new(common::tools().ffmpeg());
            c.args(["-hide_banner", "-loglevel", "error", "-y"])
                .input(input)
                .args(["-map", "0:v", "-frames:v", "1", "-f", "rawvideo", "-vf"])
                .arg(filter)
                .arg(&raw);
            common::run(c);
            middle(&raw)
        };
        let scaled = format!("scale={w}:{h}:out_range=tv,format=yuv420p");
        let plain = one(&picture, &scaled);
        let graded = one(
            &picture,
            &format!("{scaled},eq=saturation=1.10:contrast=1.07:brightness=0.008"),
        );
        let out = dir.join(format!("{colour}.mp4"));
        let mut request =
            SceneRequest::new(picture.clone(), common::narration(0.5), out.clone(), output);
        request.motion = Some(MotionSpec {
            shot: Some(still_shot()),
            ..MotionSpec::new(MotionKind::ZoomIn, 0.1, Anchor::Center).with_camera(Camera::Recap)
        });
        request.encode.preset = "veryfast".to_string();
        render_scene(
            &common::tools(),
            &request,
            &Cancel::new(),
            &spoonstill_core::diagnostics::Noop,
            &mut |_| {},
        )
        .unwrap_or_else(|e| panic!("{colour}: {e}"));
        let drawn = one(&out, "format=yuv420p");
        for (drawn, graded) in drawn.iter().zip(graded) {
            assert!(
                drawn.abs_diff(graded) <= 2,
                "{colour}: {drawn} is not {graded} (from {plain:?})"
            );
        }
        assert_ne!(plain, graded, "{colour}: a grade that shows");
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
        still: Vec::new(),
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
        still: Vec::new(),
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
                shot: still_shot(),
                living: Some(living(before.to_path_buf())),
                panels: Vec::new(),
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
