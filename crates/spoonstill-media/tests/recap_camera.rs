//! The recap camera, rendered by real FFmpeg (D-220).
//!
//! `spoonstill-core` pins the expressions as strings; these tests check what
//! FFmpeg makes of them: that the shot really opens too close and settles in
//! the time it says, and that no move, punched, ever shows anything outside
//! the picture (D-034).

mod common;

use spoonstill_core::motion::{Anchor, Camera, MotionKind, MotionSpec, punch_frames};
use spoonstill_core::{Aspect, Fit, OutputSpec};
use spoonstill_media::scene::{Cancel, SceneRequest, render_scene};

/// Render one recap shot into `dir`, which belongs to one test: `out_dir`
/// empties its directory on entry, so two tests sharing one would delete each
/// other's segments mid-render.
fn render(
    dir: &std::path::Path,
    motion: MotionSpec,
    image: std::path::PathBuf,
    output: OutputSpec,
    name: &str,
    seconds: f64,
) -> (std::path::PathBuf, u32) {
    let out = dir.join(format!("{name}.mp4"));
    let mut request = SceneRequest::new(image, common::narration(seconds), out.clone(), output);
    request.motion = Some(motion);
    // The camera on a picture that fills the frame; `panel.rs` has the others.
    request.fit = Fit::Crop;
    request.encode.preset = "veryfast".to_string();
    let rendered = render_scene(
        &common::tools(),
        &request,
        &Cancel::new(),
        &spoonstill_core::diagnostics::Noop,
        &mut |_| {},
    )
    .unwrap_or_else(|e| panic!("{name}: {e}"));
    assert_eq!(rendered.motion.camera, Camera::Recap, "{name}");
    (out, rendered.frames)
}

/// The width of the white run in one row — the rectangle, on screen.
fn white_width(row: &[u8]) -> usize {
    row.iter().filter(|&&v| v > 128).count()
}

/// The punch, measured: the first frame is the punch's size too close, the
/// frame the punch ends on is back on the move, and the move then eases on to
/// its own span. Without the punch, frame 0 and frame T are the same size;
/// with a linear clock, the push grows as fast early in the shot as in its
/// middle.
///
/// At 1080p, because the ease is a difference of a few pixels: 1600x900 into
/// 1920x1080 is a cover scale of 1.2, so the 400-pixel box is 480 pixels wide
/// at zoom 1 and the whole 10% push is 48 pixels.
#[test]
fn the_shot_opens_too_close_and_settles_onto_an_eased_push() {
    let output = OutputSpec::new(Aspect::Landscape16x9, 1080, 30).unwrap();
    let motion =
        MotionSpec::new(MotionKind::ZoomIn, 0.10, Anchor::Center).with_camera(Camera::Recap);
    assert!((motion.punch() - 0.10).abs() < 1e-12);
    let dir = common::out_dir("recap-camera-punch");
    let (video, frames) = render(
        &dir,
        motion,
        common::boxed_still(1600, 900, 400, 300),
        output,
        "punch",
        3.0,
    );
    assert_eq!(frames, 90);

    let rows = common::row_luma(&video, output.width(), output.height() / 2);
    assert_eq!(rows.len(), 90, "one row per frame");
    let width = |frame: usize| white_width(&rows[frame]) as f64;
    let t = punch_frames(30) as usize;

    let opened = width(0) / width(t);
    assert!(
        (opened - 1.10).abs() < 0.01,
        "frame 0 is {opened:.3}x frame {t}, not 1.10x"
    );
    // Decelerating: most of the punch is spent in its first half.
    assert!(
        width(0) - width(t / 2) > (width(0) - width(t)) * 0.6,
        "{:?}",
        (0..=t).map(width).collect::<Vec<_>>()
    );
    // The push ends on its own span.
    let pushed = width(89) / width(t);
    assert!(
        (pushed - 1.10).abs() < 0.01,
        "the last frame is {pushed:.3}x, not 1.10x"
    );
    // On an eased clock: over frames 10-25 the push grows about 0.15 of its
    // span (7 pixels), over the same length at mid-shot, 37-52, about 0.27
    // (13 pixels). A linear clock grows 0.17 in both.
    let early = width(25) - width(10);
    let middle = width(52) - width(37);
    assert!(
        early < 0.75 * middle,
        "the push grew {early} pixels early in the shot and {middle} in its middle — \
         an even pace, not an ease"
    );
}

/// Every move, punched, at an anchor in a corner and in the middle, never
/// shows a black edge — on the punch frames above all, where the window is
/// smallest and moving fastest (D-034).
#[test]
fn no_punched_move_ever_leaves_the_picture() {
    let output = OutputSpec::new(Aspect::Landscape16x9, 360, 30).unwrap();
    let image = common::still(4000, 3000);
    let dir = common::out_dir("recap-camera-edges");
    for kind in MotionKind::ALL {
        for anchor in [Anchor::Center, Anchor::NorthEast, Anchor::SouthWest] {
            let name = format!("{kind}-{anchor}");
            let motion = MotionSpec::new(kind, 0.12, anchor).with_camera(Camera::Recap);
            let (video, frames) = render(&dir, motion, image.clone(), output, &name, 1.0);
            let last = frames - 1;
            let probe = [0, 1, 3, 6, last / 2, last];
            let minima =
                common::border_luma_minima(&video, output.width(), output.height(), &probe);
            for (frame, minimum) in probe.iter().zip(&minima) {
                assert!(
                    *minimum > common::VIDEO_BLACK,
                    "{name}: frame {frame} has a black border"
                );
            }
        }
    }
}

/// D-223, D-224. A planned shot goes where its keys say: a white box in the
/// top right of a black picture, pushed toward, starts small near that corner
/// and finishes larger and nearer the middle; travelled to, it starts on the
/// far side and crosses.
#[test]
fn a_planned_shot_moves_to_its_point() {
    use spoonstill_core::shot::{Ease, Key, Shot, ShotKind};
    let tools = common::tools();
    let still = common::media_dir().join("bubble-corner-1600x900.png");
    if !still.exists() {
        let mut c = spoonstill_media::command::FfmpegCommand::new(tools.ffmpeg());
        c.args(["-hide_banner", "-loglevel", "error", "-y", "-f", "lavfi"])
            .arg("-i")
            .arg("color=black:s=1600x900,drawbox=x=1150:y=110:w=300:h=200:color=white:t=fill")
            .args(["-frames:v", "1"])
            .arg(&still);
        let done = c
            .spawn()
            .expect("ffmpeg starts")
            .wait()
            .expect("ffmpeg runs");
        assert!(done.status.success(), "{}", done.stderr);
    }
    let key = |t: f64, z: f64, cx: f64, cy: f64| Key { t, z, cx, cy };
    let push = Shot {
        kind: ShotKind::Push,
        keys: [
            key(0.0, 1.0, 0.5, 0.5),
            key(1.0, 1.35, 0.75, 0.29),
            key(1.0, 1.35, 0.75, 0.29),
        ],
        count: 2,
        ease: Ease::InOutSine,
        bubble: true,
    };
    let travel = Shot {
        kind: ShotKind::Travel,
        keys: [
            key(0.0, 1.2, 0.25, 0.5),
            key(1.0, 1.25, 0.81, 0.23),
            key(1.0, 1.25, 0.81, 0.23),
        ],
        count: 2,
        ease: Ease::InOutSine,
        bubble: true,
    };
    for (name, shot) in [("push", push), ("travel", travel)] {
        let dir = common::out_dir(&format!("shot-{name}"));
        let mut request = SceneRequest::new(
            still.clone(),
            common::narration(2.0),
            dir.join("segment.mp4"),
            OutputSpec::new(Aspect::Landscape16x9, 360, 30).expect("360p"),
        );
        request.encode.preset = "veryfast".to_string();
        request.motion = Some(MotionSpec {
            camera: Camera::Recap,
            punch_in: false,
            shot: Some(shot),
            ..MotionSpec::new(MotionKind::ZoomIn, 0.1, Anchor::Center)
        });
        let rendered = render_scene(
            &tools,
            &request,
            &Cancel::new(),
            &spoonstill_core::diagnostics::Noop,
            &mut |_| {},
        )
        .unwrap_or_else(|e| panic!("{e}"));
        let frames = rendered.frames as usize;
        // The box's share of the frame and where its middle is, first and last.
        let rows: Vec<Vec<Vec<u8>>> = (0..360)
            .step_by(4)
            .map(|y| common::row_luma(&rendered.path, 640, y))
            .collect();
        let measure = |frame: usize| {
            let (mut n, mut sx, mut sy) = (0usize, 0f64, 0f64);
            for (i, row) in rows.iter().enumerate() {
                for (x, l) in row[frame].iter().enumerate() {
                    if *l > 128 {
                        n += 1;
                        sx += x as f64;
                        sy += (i * 4) as f64;
                    }
                }
            }
            (
                n,
                sx / n.max(1) as f64 / 640.0,
                sy / n.max(1) as f64 / 360.0,
            )
        };
        let (n0, x0, y0) = measure(0);
        let (n1, x1, y1) = measure(frames - 1);
        assert!(n1 > 0, "{name}: the box is in frame at the end");
        let off = |x: f64, y: f64| ((x - 0.5).powi(2) + (y - 0.5).powi(2)).sqrt();
        if name == "push" {
            assert!(
                n1 as f64 > 1.5 * n0 as f64,
                "{name}: it grows: {n0} -> {n1}"
            );
            assert!(
                off(x1, y1) < off(x0, y0) + 0.02,
                "{name}: ({x0:.2},{y0:.2}) -> ({x1:.2},{y1:.2})"
            );
        } else {
            // Starting on the left, the box is out of frame or at its right
            // edge; at the end it is well inside.
            assert!(n0 == 0 || x0 > 0.85, "{name}: starts away: {n0} at {x0:.2}");
            assert!(x1 < 0.85 && n1 > n0, "{name}: ends on it: {n1} at {x1:.2}");
        }
        // The reference's vignette: a black corner stays black, so read it
        // on the box's own frame — the middle of the white box is brighter
        // than its edge nearest the frame's corner.
        let last = &rows[(y1 * 90.0) as usize][frames - 1];
        assert!(
            last.iter().any(|&l| l > 200),
            "{name}: the box is drawn bright"
        );
    }
}

/// D-224. The reference's vignette, measured: on a flat grey picture the
/// corners come out a fifth darker than the middle and the middle of each
/// side about 6% — Recap Forge's `make_vignette` at 0.2 gives 0.80 and 0.94.
#[test]
fn the_vignette_is_the_references() {
    use spoonstill_core::shot::{Ease, Key, Shot, ShotKind};
    let tools = common::tools();
    let still = common::media_dir().join("flat-grey-1600x900.png");
    if !still.exists() {
        let mut c = spoonstill_media::command::FfmpegCommand::new(tools.ffmpeg());
        c.args(["-hide_banner", "-loglevel", "error", "-y", "-f", "lavfi"])
            .arg("-i")
            .arg("color=0x909090:s=1600x900")
            .args(["-frames:v", "1"])
            .arg(&still);
        let done = c
            .spawn()
            .expect("ffmpeg starts")
            .wait()
            .expect("ffmpeg runs");
        assert!(done.status.success(), "{}", done.stderr);
    }
    let hold = Key {
        t: 0.0,
        z: 1.0,
        cx: 0.5,
        cy: 0.5,
    };
    let dir = common::out_dir("vignette");
    let mut request = SceneRequest::new(
        still,
        common::narration(0.5),
        dir.join("segment.mp4"),
        OutputSpec::new(Aspect::Landscape16x9, 360, 30).expect("360p"),
    );
    request.encode.preset = "veryfast".to_string();
    request.motion = Some(MotionSpec {
        camera: Camera::Recap,
        punch_in: false,
        shot: Some(Shot {
            kind: ShotKind::Drift,
            keys: [hold, Key { t: 1.0, ..hold }, Key { t: 1.0, ..hold }],
            count: 2,
            ease: Ease::InOutSine,
            bubble: false,
        }),
        ..MotionSpec::new(MotionKind::ZoomIn, 0.1, Anchor::Center)
    });
    let rendered = render_scene(
        &tools,
        &request,
        &Cancel::new(),
        &spoonstill_core::diagnostics::Noop,
        &mut |_| {},
    )
    .unwrap_or_else(|e| panic!("{e}"));
    let middle_row = common::row_luma(&rendered.path, 640, 180)[0].clone();
    let top_row = common::row_luma(&rendered.path, 640, 2)[0].clone();
    // Luma above black, so a ratio is a ratio of light.
    let light = |l: u8| f64::from(l) - 16.0;
    let centre = light(middle_row[320]);
    let side = light(middle_row[2]) / centre;
    let corner = light(top_row[2]) / centre;
    eprintln!("side {side:.3}, corner {corner:.3}");
    assert!(
        (0.76..=0.84).contains(&corner),
        "corner {corner:.3}, the reference's 0.80"
    );
    assert!(
        (0.90..=0.97).contains(&side),
        "side {side:.3}, the reference's 0.94"
    );
}
