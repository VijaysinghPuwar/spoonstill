//! A picture that is not the frame's shape, read back off rendered frames
//! (D-240): all of it there, on a darkened blur of itself, with edges that
//! stay straight while its depth moves, and its head still on screen when the
//! camera has been over it (D-249).

mod common;

use std::path::{Path, PathBuf};

use spoonstill_core::bubble::SceneEnergy;
use spoonstill_core::living::{Living, PANEL_AMPLITUDE, camera};
use spoonstill_core::motion::{build_filter, final_frame_filter};
use spoonstill_core::shot::{self, Ease, Key, Shot, ShotInput, ShotKind};
use spoonstill_core::transition::Transition;
use spoonstill_core::{
    Anchor, Aspect, Camera, Fit, MotionKind, MotionSpec, OutputSpec, SourceGeometry,
};
use spoonstill_media::command::FfmpegCommand;
use spoonstill_media::lettering;
use spoonstill_media::living::{Drawer, LivingShot};
use spoonstill_media::scene::{Cancel, PreviousShot, SceneRequest, TransitionIn, render_scene};

/// A 600x1200 picture, a flat colour with a black square in every corner, so
/// that a corner that is not on screen is seen to be missing.
fn cornered(dir: &Path, name: &str, colour: &str) -> PathBuf {
    let path = dir.join(name);
    let mut c = FfmpegCommand::new(common::tools().ffmpeg());
    c.args([
        "-hide_banner",
        "-loglevel",
        "error",
        "-y",
        "-f",
        "lavfi",
        "-i",
    ])
    .arg(format!(
        "color={colour}:s=600x1200,\
             drawbox=0:0:100:100:black:fill,drawbox=500:0:100:100:black:fill,\
             drawbox=0:1100:100:100:black:fill,drawbox=500:1100:100:100:black:fill"
    ))
    .args(["-frames:v", "1", "-q:v", "1"])
    .arg(&path);
    common::run(c);
    path
}

fn panel() -> SourceGeometry {
    SourceGeometry::new(600, 1200, 1, 1).expect("a real size")
}

/// Every frame `args` makes, as planes of `yuv444p`.
fn frames(dir: &Path, name: &str, input: &Path, filter: &str) -> Vec<u8> {
    let raw = dir.join(name);
    let mut c = FfmpegCommand::new(common::tools().ffmpeg());
    c.args(["-hide_banner", "-loglevel", "error", "-y"])
        .input(input)
        .arg("-filter_complex")
        .arg(format!("[0:v]{filter},format=yuv444p[v]"))
        .args(["-map", "[v]", "-f", "rawvideo"])
        .arg(&raw);
    common::run(c);
    std::fs::read(&raw).expect("the decoded frames")
}

/// One pixel of the first frame: `[Y, U, V]`.
fn at(frame: &[u8], output: OutputSpec, x: f64, y: f64) -> [i32; 3] {
    let (w, h) = (output.width() as usize, output.height() as usize);
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let i = (y * h as f64) as usize * w + (x * w as f64) as usize;
    [0, 1, 2].map(|plane| i32::from(frame[plane * w * h + i]))
}

#[test]
fn all_of_a_panel_is_on_screen_on_a_darker_copy_of_itself() {
    let dir = common::out_dir("panel-whole");
    let still = MotionSpec::new(MotionKind::ZoomIn, 0.1, Anchor::Center);
    // A full-range JPEG and an RGB PNG reach the scaler by different roads.
    for name in ["panel.jpg", "panel.png"] {
        let picture = cornered(&dir, name, "0x5AA0D0");
        for aspect in [Aspect::Landscape16x9, Aspect::Square1x1] {
            let output = OutputSpec::new(aspect, 360, 30).expect("360p");
            let first = |fit| {
                let filter = build_filter(panel(), output, fit, still, 1);
                frames(&dir, "first.yuv", &picture, &filter)
            };
            let (blurred, cropped) = (first(Fit::Blur), first(Fit::Crop));
            let share = 0.5 / output.width() as f64 * output.height() as f64;
            let across = |x: f64| 0.5 + (x - 0.5) * share;
            for (x, y) in [(0.08, 0.04), (0.92, 0.04), (0.08, 0.96), (0.92, 0.96)] {
                let [luma, ..] = at(&blurred, output, across(x), y);
                assert!(luma < 24, "{name} {aspect}: the corner {x},{y} is {luma}");
                let [luma, ..] = at(&cropped, output, x, y);
                assert!(luma > 90, "a crop that keeps its corners tests nothing");
            }
            // The panel is the colour a picture that fills the frame would be.
            let inside = at(&blurred, output, 0.5, 0.5);
            let filled = at(&cropped, output, 0.5, 0.5);
            for (a, b) in inside.iter().zip(filled) {
                assert!((a - b).abs() <= 1, "{name}: {inside:?} {filled:?}");
            }
            // And beside it, that colour at 55% of its light: no tint.
            for x in [0.05, 0.95] {
                let beside = at(&blurred, output, x, 0.5);
                let zero = [16, 128, 128];
                for plane in 0..3 {
                    let want = f64::from(inside[plane] - zero[plane]) * 0.55;
                    let got = f64::from(beside[plane] - zero[plane]);
                    assert!((got - want).abs() <= 1.5, "{name}: {inside:?} {beside:?}");
                }
            }
        }
    }
}

/// Wide in a tall frame: the room is above and below.
#[test]
fn a_landscape_picture_in_a_short_is_whole_too() {
    let dir = common::out_dir("panel-short");
    let output = OutputSpec::new(Aspect::Portrait9x16, 360, 30).expect("360p");
    let picture = common::boxed_still(1600, 900, 1600, 900);
    let still = MotionSpec::new(MotionKind::ZoomIn, 0.1, Anchor::Center);
    let source = SourceGeometry::new(1600, 900, 1, 1).expect("a real size");
    let filter = build_filter(source, output, Fit::Blur, still, 1);
    let frame = frames(&dir, "first.yuv", &picture, &filter);
    let luma = |y: f64| at(&frame, output, 0.02, y)[0];
    // 360 wide, so 202 of the 640 rows are the picture: 219 to 421.
    assert!(luma(0.36) > 225 && luma(0.64) > 225);
    assert!((130..=142).contains(&luma(0.33)), "{}", luma(0.33));
    assert!((130..=142).contains(&luma(0.67)), "{}", luma(0.67));
}

/// The frame a transition starts from is the frame the scene before ended on.
#[test]
fn a_held_panel_is_the_last_frame_of_its_own_scene() {
    let dir = common::out_dir("panel-held");
    let picture = cornered(&dir, "panel.png", "0x5AA0D0");
    let output = OutputSpec::new(Aspect::Landscape16x9, 360, 30).expect("360p");
    let mut recap =
        MotionSpec::new(MotionKind::PanRight, 0.1, Anchor::NorthWest).with_camera(Camera::Recap);
    let classic = MotionSpec::new(MotionKind::ZoomIn, 0.1, Anchor::West);
    let eased = recap;
    recap.shot = Some(slide());
    for motion in [classic, eased, recap] {
        let scene = build_filter(panel(), output, Fit::Blur, motion, 12);
        let all = frames(&dir, "scene.yuv", &picture, &scene);
        let held = final_frame_filter(panel(), output, Fit::Blur, motion);
        let held = frames(&dir, "held.yuv", &picture, &held);
        assert_eq!(all.len(), 12 * held.len());
        let last = &all[11 * held.len()..];
        let worst = last.iter().zip(&held).map(|(a, b)| a.abs_diff(*b)).max();
        assert!(worst <= Some(1), "{}: {worst:?}", motion.descriptor());
        assert_ne!(last, &all[..held.len()], "the shot moved");
    }
}

fn slide() -> Shot {
    let key = |t, cx| Key {
        t,
        z: 1.1,
        cx,
        cy: 0.5,
    };
    Shot {
        kind: ShotKind::Pan,
        keys: [key(0.0, 0.4), key(1.0, 0.6), key(1.0, 0.6)],
        count: 2,
        eases: [Ease::Even; 2],
        bubble: false,
    }
}

/// A depth map that is near where `near` says, by fractions of the picture.
fn depth_map(dir: &Path, name: &str, near: impl Fn(f64, f64) -> bool) -> PathBuf {
    let mut bytes = b"SSDEPTH1".to_vec();
    let (w, h) = (320u32, 640u32);
    bytes.extend(w.to_le_bytes());
    bytes.extend(h.to_le_bytes());
    for (w, h) in [(w, h), (64, 64)] {
        for (y, x) in (0..h).flat_map(|y| (0..w).map(move |x| (y, x))) {
            let share = |v: u32, of: u32| (f64::from(v) + 0.5) / f64::from(of);
            let depth = if near(share(x, w), share(y, h)) {
                u16::MAX
            } else {
                0
            };
            bytes.extend(depth.to_le_bytes());
        }
    }
    let path = dir.join(name);
    std::fs::write(&path, bytes).expect("map written");
    path
}

/// Near above, far below: the two halves of every edge want to travel opposite
/// ways.
fn split_depth(dir: &Path) -> PathBuf {
    depth_map(dir, "split.depth", |_, y| y < 0.5)
}

/// A place in the picture moves by the depth of that place, and not by that of
/// wherever it happens to be on the canvas.
#[test]
fn a_panels_depth_is_read_where_the_picture_is() {
    let dir = common::out_dir("panel-depth");
    let white = common::boxed_still(600, 1200, 600, 1200);
    let barred = dir.join("bars.png");
    let mut c = FfmpegCommand::new(common::tools().ffmpeg());
    c.args(["-hide_banner", "-loglevel", "error", "-y"])
        .input(&white)
        .args(["-vf"])
        .arg("drawbox=140:0:20:1200:black:fill,drawbox=440:0:20:1200:black:fill")
        .arg(&barred);
    common::run(c);
    let output = OutputSpec::new(Aspect::Landscape16x9, 1080, 30).expect("1080p");
    let key = |t| Key {
        t,
        z: 1.0,
        cx: 0.5,
        cy: 0.5,
    };
    let shot = Shot {
        keys: [key(0.0), key(1.0), key(1.0)],
        ..slide()
    };
    let living = Living {
        amp: PANEL_AMPLITUDE,
        dx: 1.0,
        dy: 0.0,
        focus: 0.0,
        phase: 0.0,
        breath: 0.0,
        rot: 0.0,
    };
    // The bars are at 0.25 and 0.75 of the picture, which are 0.43 and 0.57 of
    // the canvas.
    let depth = depth_map(&dir, "left.depth", |x, _| x < 0.4);
    let drawer = Drawer::new(
        &common::tools(),
        &barred,
        panel(),
        output,
        Fit::Blur,
        shot,
        &LivingShot { depth, living },
        30,
    )
    .expect("a drawer");
    let mut frame = vec![0; drawer.frame_len()];
    let mut bars = |i| {
        drawer.draw(i, &mut frame);
        let row = &frame[540 * 1920..541 * 1920];
        let middle = |from: usize, to: usize| {
            let dark: Vec<usize> = (from..to).filter(|&x| row[x] < 90).collect();
            dark.iter().sum::<usize>() as f64 / dark.len() as f64
        };
        (middle(720, 960), middle(960, 1200))
    };
    let ((near, far), (near_end, far_end)) = (bars(0), bars(29));
    let want = 2.0 * 0.55 * living.at(29, 30, 30, 1920).sx;
    assert!(want > 12.0, "{want}");
    assert!(
        (near_end - near - want).abs() <= 1.0,
        "{near} to {near_end}"
    );
    assert_eq!(far, far_end);
}

/// The depth inside a panel moves and its edges do not: every row of every
/// frame has them where the flat camera puts them.
#[test]
fn a_living_panels_edges_stay_straight() {
    let dir = common::out_dir("panel-living");
    // White, with a black bar down the middle to see the depth move by.
    let picture = common::boxed_still(600, 1200, 600, 1200);
    let barred = dir.join("barred.png");
    let mut c = FfmpegCommand::new(common::tools().ffmpeg());
    c.args(["-hide_banner", "-loglevel", "error", "-y"])
        .input(&picture)
        .args(["-vf", "drawbox=290:0:20:1200:black:fill"])
        .arg(&barred);
    common::run(c);
    let output = OutputSpec::new(Aspect::Landscape16x9, 1080, 30).expect("1080p");
    let depth = split_depth(&dir);
    let drawer = |amp: f64, breath: f64| {
        let living = Living {
            amp,
            dx: 1.0,
            dy: 0.3,
            focus: 0.5,
            phase: 1.0,
            breath,
            rot: 0.0,
        };
        Drawer::new(
            &common::tools(),
            &barred,
            panel(),
            output,
            Fit::Blur,
            slide(),
            &LivingShot {
                depth: depth.clone(),
                living,
            },
            60,
        )
        .expect("a drawer")
    };
    let (living, flat) = (drawer(PANEL_AMPLITUDE, 0.0035), drawer(0.0, 0.0));
    let width = output.width() as usize;
    let (mut a, mut b) = (vec![0; living.frame_len()], vec![0; flat.frame_len()]);
    // Where a row crosses half-way between the blur's grey and white, to a
    // fraction of a pixel, from the left and from the right.
    let edges = |row: &[u8]| {
        let level = 185.0;
        let cross = |i: usize, j: usize| {
            let (p, q) = (f64::from(row[i]), f64::from(row[j]));
            i as f64 + (level - p) / (q - p) * (j as f64 - i as f64)
        };
        let left = (0..width)
            .find(|&x| f64::from(row[x]) > level)
            .expect("a panel");
        let right = (0..width)
            .rfind(|&x| f64::from(row[x]) > level)
            .expect("a panel");
        (cross(left - 1, left), cross(right + 1, right))
    };
    let bar = |row: &[u8]| {
        let dark: Vec<usize> = (700..1200).filter(|&x| row[x] < 90).collect();
        dark.iter().sum::<usize>() as f64 / dark.len() as f64
    };
    let (mut bent, mut moved): (f64, f64) = (0.0, 0.0);
    for i in (0..60).step_by(3) {
        living.draw(i, &mut a);
        flat.draw(i, &mut b);
        for y in (4..1076).step_by(8) {
            let row = |frame: &[u8]| frame[y * width..(y + 1) * width].to_vec();
            let (ra, rb) = (row(&a), row(&b));
            let ((l, r), (fl, fr)) = (edges(&ra), edges(&rb));
            bent = bent.max((l - fl).abs()).max((r - fr).abs());
            moved = moved.max((bar(&ra) - bar(&rb)).abs());
        }
    }
    assert!(bent <= 0.5, "an edge moved {bent:.2} px");
    assert!(moved >= 5.0, "the depth moved only {moved:.2} px");
    eprintln!("edges held to {bent:.2} px while the depth moved {moved:.2}");
}

/// Both canvases in one graph, on both render paths, end to end: the segment
/// passes its own profile check, opens on the outgoing panel and ends on the
/// incoming one.
#[test]
fn a_panel_dissolves_into_a_panel() {
    let dir = common::out_dir("panel-dissolve");
    let output = OutputSpec::new(Aspect::Landscape16x9, 360, 30).expect("360p");
    let depth = split_depth(&dir);
    let dark = common::boxed_still(600, 1200, 20, 20);
    let bright = common::boxed_still(600, 1200, 600, 1200);
    let mut motion =
        MotionSpec::new(MotionKind::ZoomIn, 0.1, Anchor::Center).with_camera(Camera::Recap);
    motion.shot = Some(slide());
    for living in [
        None,
        Some(LivingShot {
            depth,
            living: Living {
                amp: PANEL_AMPLITUDE,
                dx: 1.0,
                dy: 0.0,
                focus: 0.5,
                phase: 0.0,
                breath: 0.0,
                rot: 0.0,
            },
        }),
    ] {
        let mut request = SceneRequest::new(
            dark.clone(),
            common::narration(1.0),
            dir.join("segment.mp4"),
            output,
        );
        request.encode.preset = "veryfast".to_string();
        request.motion = Some(motion);
        request.living = living.clone();
        request.transition = Some(TransitionIn {
            kind: Transition::Dissolve,
            frames: Transition::Dissolve.frames(30, 30),
            previous: Some(PreviousShot {
                image: bright.clone(),
                geometry: panel(),
                motion,
                living,
            }),
        });
        let rendered = render_scene(
            &common::tools(),
            &request,
            &Cancel::new(),
            &spoonstill_core::diagnostics::Noop,
            &mut |_| {},
        )
        .unwrap_or_else(|e| panic!("{e}"));
        let rows = common::row_luma(&rendered.path, 640, 60);
        assert_eq!(rows.len(), 30);
        // The bright panel ended slid to the left, 180 wide at zoom 1.1.
        let bright = |row: &[u8]| row.iter().filter(|&&v| v > 200).count();
        assert!(
            (180..=210).contains(&bright(&rows[0])),
            "{}",
            bright(&rows[0])
        );
        assert!(rows[0][10] > 110 && rows[0][10] < 160, "on its grey blur");
        assert_eq!(bright(&rows[29]), 0);
        assert!(rows[29].iter().all(|&v| v < 30));
    }
}

/// D-249. The camera read a third of all tall pictures down, so one that was a
/// single drawing ended on the hem of a coat, its face gone half way through the
/// line about it. And any other move took its room from the top as gladly as
/// from the bottom, which is through the eyes of whoever stands there. The head
/// is on screen now, all of it, from the first frame to the last, whatever the
/// move and however low the thing it goes to. A strip of panels is still read
/// down.
#[test]
fn a_drawing_keeps_its_head_and_a_tall_strip_is_read_down() {
    let dir = common::out_dir("panel-tall");
    let output = OutputSpec::new(Aspect::Landscape16x9, 360, 30).expect("360p");
    let tall = SourceGeometry::new(540, 960, 1, 1).expect("a real size");
    // A red head at the top of a wall of every shade, and the same with a
    // gutter lower down.
    let picture = |name: &str, gutter: &str| {
        let path = dir.join(name);
        let mut c = FfmpegCommand::new(common::tools().ffmpeg());
        c.args(["-hide_banner", "-loglevel", "error", "-y", "-f", "lavfi"])
            .arg("-i")
            .arg(format!(
                "nullsrc=s=540x960,format=yuv444p,\
                 geq=lum='40+mod(X*3+Y*5,150)':cb=128:cr=128,\
                 drawbox=200:36:140:120:red:fill{gutter}"
            ))
            .args(["-frames:v", "1"])
            .arg(&path);
        common::run(c);
        path
    };
    let drawing = picture("drawing.png", "");
    let strip = picture("strip.png", ",drawbox=0:500:540:14:white:fill");
    let look = |picture: &Path| {
        let seen = lettering::read(&common::tools(), picture, tall, &Cancel::new());
        seen.expect("a look at it").stacked
    };
    let (one, several) = (look(&drawing), look(&strip));
    assert!(!one && several);
    let scene = |stacked, seed| ShotInput {
        seconds: 6.0,
        points: [(0.5, 0.95), (0.5, 0.8)],
        bubble: None,
        energy: SceneEnergy::Normal,
        panel: tall.panel(&output, Fit::Blur),
        to_read: false,
        stacked,
        turn: None,
        settles: false,
        seed,
    };
    // How much of the head is on screen in the first frame, the middle one and
    // the last: 1 is all of it, at whatever size the camera shows it.
    let head = |name: &str, picture: &Path, shot: Shot| {
        let out = dir.join(format!("{name}.mp4"));
        let narration = common::narration(1.0);
        let mut request = SceneRequest::new(picture.to_path_buf(), narration, out.clone(), output);
        request.motion = Some(MotionSpec {
            shot: Some(shot),
            ..MotionSpec::new(MotionKind::ZoomIn, 0.1, Anchor::Center).with_camera(Camera::Recap)
        });
        request.fit = Fit::Blur;
        render_scene(
            &common::tools(),
            &request,
            &Cancel::new(),
            &spoonstill_core::diagnostics::Noop,
            &mut |_| {},
        )
        .unwrap_or_else(|e| panic!("{name}: {e}"));
        let pixels = (output.width() * output.height()) as usize;
        let all = frames(&dir, "frames.yuv", &out, "null");
        let count = all.len() / (3 * pixels);
        [0, count / 2, count - 1].map(|n| {
            let red = &all[3 * pixels * n + 2 * pixels..3 * pixels * (n + 1)];
            let red = red.iter().filter(|v| **v > 200).count();
            let (z, _, _) = camera(&shot, n as f64 / (count - 1) as f64);
            let whole = 140.0 * 120.0 * (360.0 / 960.0 * z).powi(2);
            red as f64 / whole
        })
    };

    let scroll = (0..100)
        .map(|seed| shot::plan(&[scene(several, seed)])[0])
        .find(|shot| shot.kind == ShotKind::Scroll)
        .expect("a strip is read down");
    let [first, _, last] = head("strip", &strip, scroll);
    assert!(
        first > 0.9 && last == 0.0,
        "read down: {first}, then {last}"
    );

    for kind in [
        ShotKind::Push,
        ShotKind::Pull,
        ShotKind::Drift,
        ShotKind::Reveal,
        ShotKind::Context,
        ShotKind::Settle,
    ] {
        let shot = (0..400)
            .map(|seed| {
                let this = ShotInput {
                    turn: (kind == ShotKind::Reveal).then_some(0.3),
                    settles: kind == ShotKind::Settle,
                    ..scene(one, seed)
                };
                // Only after a blow does the camera come back out.
                let blow = ShotInput {
                    energy: SceneEnergy::Impact,
                    ..this
                };
                if kind == ShotKind::Context {
                    shot::plan(&[blow, this])[1]
                } else {
                    shot::plan(&[this])[0]
                }
            })
            .find(|shot| shot.kind == kind)
            .unwrap_or_else(|| panic!("no {kind:?}"));
        let seen = head(kind.as_str(), &drawing, shot);
        assert!(seen.iter().all(|share| *share > 0.93), "{seen:?}: {shot:?}");
    }
}
