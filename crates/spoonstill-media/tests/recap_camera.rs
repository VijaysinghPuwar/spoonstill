//! The recap camera, rendered by real FFmpeg (D-220, D-249).
//!
//! `spoonstill-core` pins the expressions as strings; these tests check what
//! FFmpeg makes of them, and what spoonstill's own drawer does with the same
//! shot: that a scene opens at its own size and not too close, that a move
//! waits, travels and lands when it says, and that none ever shows anything
//! outside the picture (D-034).

mod common;

use std::path::{Path, PathBuf};

use spoonstill_core::bubble::SceneEnergy;
use spoonstill_core::living::Living;
use spoonstill_core::motion::{Anchor, Camera, MotionKind, MotionSpec};
use spoonstill_core::shot::{self, Shot, ShotInput, ShotKind};
use spoonstill_core::{Aspect, Fit, OutputSpec};
use spoonstill_media::living::LivingShot;
use spoonstill_media::scene::{Cancel, SceneRequest, render_scene};

/// Render one recap shot into `dir`, which belongs to one test: `out_dir`
/// empties its directory on entry, so two tests sharing one would delete each
/// other's segments mid-render.
fn render(
    dir: &Path,
    motion: MotionSpec,
    depth: Option<&Path>,
    image: PathBuf,
    output: OutputSpec,
    name: &str,
    seconds: f64,
) -> (PathBuf, u32) {
    let out = dir.join(format!("{name}.mp4"));
    let mut request = SceneRequest::new(image, common::narration(seconds), out.clone(), output);
    request.motion = Some(motion);
    // The camera on a picture that fills the frame; `panel.rs` has the others.
    request.fit = Fit::Crop;
    request.encode.preset = "veryfast".to_string();
    request.living = depth.map(|depth| LivingShot {
        depth: depth.to_path_buf(),
        living: STILL,
    });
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

/// A living picture that does not travel, so that the drawer draws the camera
/// and nothing else.
const STILL: Living = Living {
    amp: 0.0,
    dx: 1.0,
    dy: 0.0,
    focus: 0.5,
    phase: 0.0,
    breath: 0.0,
    rot: 0.0,
};

/// A depth map with nothing in it, for the drawer to be handed.
fn flat_depth(dir: &Path) -> PathBuf {
    let mut bytes = b"SSDEPTH1".to_vec();
    for size in [64_u32, 64] {
        bytes.extend(size.to_le_bytes());
    }
    bytes.extend([0_u8; 64 * 64 * 2 * 2]);
    let path = dir.join("flat.depth");
    std::fs::write(&path, bytes).expect("map written");
    path
}

/// The planner's own shot of this kind, for a picture whose interest is up and
/// to the right.
fn planned(kind: ShotKind, seconds: f64) -> Shot {
    (0..4000)
        .map(|seed| {
            let blow = kind == ShotKind::Context;
            let before = ShotInput {
                seconds,
                points: [(0.75, 0.3); 2],
                bubble: None,
                energy: if blow {
                    SceneEnergy::Impact
                } else {
                    SceneEnergy::Normal
                },
                panel: None,
                to_read: kind == ShotKind::Steady,
                stacked: false,
                turn: (kind == ShotKind::Reveal).then_some(0.4),
                settles: kind == ShotKind::Settle,
                seed: seed + 9000,
            };
            let scene = ShotInput {
                energy: SceneEnergy::Normal,
                turn: before.turn,
                seed,
                ..before
            };
            // The reveal is alone: two together are not both one.
            if blow {
                shot::plan(&[before, scene])[1]
            } else {
                shot::plan(&[scene])[0]
            }
        })
        .find(|shot| shot.kind == kind)
        .unwrap_or_else(|| panic!("{kind:?} is never planned"))
}

fn recap(shot: Shot) -> MotionSpec {
    MotionSpec {
        shot: Some(shot),
        ..MotionSpec::new(MotionKind::ZoomIn, 0.1, Anchor::Center).with_camera(Camera::Recap)
    }
}

/// The width of the white run in the widest of the rows — the rectangle, on
/// screen, wherever the camera has it.
fn white_widths(video: &Path, output: OutputSpec) -> Vec<f64> {
    let middle = output.height() / 2;
    common::row_luma(video, output.width(), middle)
        .iter()
        .map(|row| {
            // To a fraction of a pixel: the edge pixels count for what they are.
            row.iter()
                .map(|&v| (f64::from(v) - 16.0).clamp(0.0, 219.0) / 219.0)
                .sum()
        })
        .collect()
}

/// D-249, and what fails against the camera before it: a scene begins at the
/// size its move begins at. The old one opened every scene 10-14% too close
/// and let go over a quarter of a second — an effect on every cut, whatever
/// the cut was called.
///
/// Both ways a frame is made are measured: by `zoompan`, and by the drawer
/// that a picture with a depth map gets.
#[test]
fn a_scene_opens_at_its_own_size_and_never_jumps() {
    let output = OutputSpec::new(Aspect::Landscape16x9, 1080, 30).unwrap();
    let dir = common::out_dir("recap-camera-opens");
    let depth = flat_depth(&dir);
    // The camera a recap scene with no plan gets, and a planned push.
    let unplanned =
        MotionSpec::new(MotionKind::ZoomIn, 0.10, Anchor::Center).with_camera(Camera::Recap);
    let push = planned(ShotKind::Push, 3.0);
    for (name, motion, depth, ends) in [
        ("unplanned", unplanned, None, 1.10),
        ("push", recap(push), None, push.last().z),
        (
            "push-drawn",
            recap(push),
            Some(depth.as_path()),
            push.last().z,
        ),
    ] {
        // 1600x900 into 1920x1080 is a cover scale of 1.2, so a box 400 wide
        // is 480 on screen when the whole picture is.
        let still = common::boxed_still(1600, 900, 400, 700);
        let (video, frames) = render(&dir, motion, depth, still, output, name, 3.0);
        assert_eq!(frames, 90);
        let width = white_widths(&video, output);
        assert_eq!(width.len(), 90, "one row per frame");
        assert!(
            (width[0] / 480.0 - 1.0).abs() < 0.006,
            "{name}: it opens at {:.3} of its size",
            width[0] / 480.0
        );
        assert!(
            (width[89] / 480.0 - ends).abs() < 0.006,
            "{name}: it ends at {:.3}, not {ends:.3}",
            width[89] / 480.0
        );
        // It only ever goes the way it is going, and no step of it is a jump:
        // the old punch gave back 3% of the frame's width in one frame.
        for (i, pair) in width.windows(2).enumerate() {
            let step = pair[1] - pair[0];
            assert!(
                (-0.6..=2.0).contains(&step),
                "{name}: {step:.2} pixels at frame {i}"
            );
        }
    }
}

/// D-249. A reveal stands still until the line turns and then goes closer; a
/// blow lands in four tenths of a second and all but stops.
#[test]
fn a_reveal_waits_and_a_blow_lands_when_they_say() {
    let output = OutputSpec::new(Aspect::Landscape16x9, 1080, 30).unwrap();
    let dir = common::out_dir("recap-camera-times");
    let depth = flat_depth(&dir);
    let still = || common::boxed_still(1600, 900, 400, 700);

    let reveal = planned(ShotKind::Reveal, 5.0);
    for depth in [None, Some(depth.as_path())] {
        let name = if depth.is_some() {
            "waits-drawn"
        } else {
            "waits"
        };
        let (video, frames) = render(&dir, recap(reveal), depth, still(), output, name, 5.0);
        let width = white_widths(&video, output);
        let turn = (0.4 * f64::from(frames - 1)).floor() as usize;
        for (i, w) in width[..=turn].iter().enumerate() {
            assert!((w - width[0]).abs() < 0.3, "{name}: it moved at frame {i}");
        }
        let grown = width[frames as usize - 1] / width[0];
        assert!(
            (grown - reveal.last().z).abs() < 0.006,
            "{name}: {grown:.3}"
        );
    }

    let blow = planned(ShotKind::Settle, 4.0).lasting(4.0);
    for depth in [None, Some(depth.as_path())] {
        let name = if depth.is_some() {
            "lands-drawn"
        } else {
            "lands"
        };
        let (video, frames) = render(&dir, recap(blow), depth, still(), output, name, 4.0);
        let width = white_widths(&video, output);
        let zoom = |i: usize| width[i] / width[0];
        let landed = (shot::LANDING_SECONDS * 30.0).ceil() as usize;
        assert!((zoom(landed) - 1.055).abs() < 0.006, "{:.3}", zoom(landed));
        // Most of it in the first half: quick, and then coming to rest.
        assert!(
            zoom(landed / 2) - 1.0 > 0.8 * (zoom(landed) - 1.0),
            "{name}"
        );
        let after = zoom(frames as usize - 1) - zoom(landed);
        assert!(
            (0.0..=0.035).contains(&after),
            "{name}: {after:.3} after it"
        );
    }
}

/// Every move the planner makes, and every one a scene without a plan gets,
/// drawn both ways, never shows anything outside the picture (D-034). The
/// picture is white to its edges, so the darkest an edge may be is what the
/// vignette leaves in a corner.
#[test]
fn no_move_ever_leaves_the_picture() {
    let output = OutputSpec::new(Aspect::Landscape16x9, 360, 30).unwrap();
    let image = common::boxed_still(1600, 1200, 1600, 1200);
    let dir = common::out_dir("recap-camera-edges");
    let depth = flat_depth(&dir);
    let mut moves: Vec<(String, MotionSpec, Option<&Path>)> = Vec::new();
    for kind in MotionKind::ALL {
        for anchor in [Anchor::Center, Anchor::NorthEast, Anchor::SouthWest] {
            let motion = MotionSpec::new(kind, 0.12, anchor).with_camera(Camera::Recap);
            moves.push((format!("{kind}-{anchor}"), motion, None));
        }
    }
    for kind in [
        ShotKind::Push,
        ShotKind::Pull,
        ShotKind::Pan,
        ShotKind::Drift,
        ShotKind::Reveal,
        ShotKind::Context,
        ShotKind::Steady,
        ShotKind::Settle,
    ] {
        let motion = recap(planned(kind, 6.0));
        moves.push((kind.as_str().to_string(), motion, None));
        moves.push((format!("{}-drawn", kind.as_str()), motion, Some(&depth)));
    }
    for (name, motion, depth) in moves {
        let (video, frames) = render(&dir, motion, depth, image.clone(), output, &name, 1.0);
        let last = frames - 1;
        let probe = [0, 1, 3, 6, last / 2, last];
        let minima = common::border_luma_minima(&video, output.width(), output.height(), &probe);
        for (frame, minimum) in probe.iter().zip(&minima) {
            assert!(*minimum > 180, "{name}: frame {frame} reads {minimum}");
        }
    }
}

/// D-223, D-224. A planned shot goes where its keys say: a white box in the
/// top right of a black picture, pushed toward, starts small near that corner
/// and finishes larger and nearer the middle; panned to, it comes in from the
/// right without changing size.
#[test]
fn a_planned_shot_moves_to_its_point() {
    use spoonstill_core::shot::{Ease, Key};
    let tools = common::tools();
    let still = common::media_dir().join("bubble-corner-1600x900.png");
    if !still.exists() {
        let mut c = spoonstill_media::command::FfmpegCommand::new(tools.ffmpeg());
        c.args(["-hide_banner", "-loglevel", "error", "-y", "-f", "lavfi"])
            .arg("-i")
            .arg("color=black:s=1600x900,drawbox=x=1150:y=110:w=300:h=200:color=white:t=fill")
            .args(["-frames:v", "1"])
            .arg(&still);
        common::run(c);
    }
    let key = |t: f64, z: f64, cx: f64, cy: f64| Key { t, z, cx, cy };
    let shot = |kind, from, to| Shot {
        kind,
        keys: [from, to, to],
        count: 2,
        eases: [Ease::Even; 2],
        bubble: true,
    };
    let push = shot(
        ShotKind::Push,
        key(0.0, 1.0, 0.5, 0.5),
        key(1.0, 1.35, 0.62, 0.38),
    );
    let pan = shot(
        ShotKind::Pan,
        key(0.0, 1.2, 0.5, 0.45),
        key(1.0, 1.2, 0.58, 0.45),
    );
    let output = OutputSpec::new(Aspect::Landscape16x9, 360, 30).expect("360p");
    for (name, shot) in [("push", push), ("pan", pan)] {
        let dir = common::out_dir(&format!("shot-{name}"));
        let (video, frames) = render(&dir, recap(shot), None, still.clone(), output, name, 2.0);
        // The box's share of the frame and where its middle is, first and last.
        let rows: Vec<Vec<Vec<u8>>> = (0..360)
            .step_by(4)
            .map(|y| common::row_luma(&video, 640, y))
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
            let n = n as f64;
            (n, sx / n / 640.0, sy / n / 360.0)
        };
        let (n0, x0, y0) = measure(0);
        let (n1, x1, y1) = measure(frames as usize - 1);
        // Where a place in the picture is on screen, by the shot's own key.
        let on_screen = |k: Key| {
            let (x, y) = (1300.0 / 1600.0, 210.0 / 900.0);
            (0.5 + (x - k.cx) * k.z, 0.5 + (y - k.cy) * k.z)
        };
        for (k, x, y) in [(shot.keys[0], x0, y0), (shot.last(), x1, y1)] {
            let (wx, wy) = on_screen(k);
            assert!(
                (x - wx).abs() < 0.01 && (y - wy).abs() < 0.012,
                "{name}: the box is at {x:.3},{y:.3}, not {wx:.3},{wy:.3}"
            );
        }
        let grown = (shot.last().z / shot.keys[0].z).powi(2);
        assert!((n1 / n0 - grown).abs() < 0.06, "{name}: {}", n1 / n0);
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
        shot: Some(Shot {
            kind: ShotKind::Drift,
            keys: [hold, Key { t: 1.0, ..hold }, Key { t: 1.0, ..hold }],
            count: 2,
            eases: [Ease::Even; 2],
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
