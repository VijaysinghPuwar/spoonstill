//! A picture that is not the frame's shape, read back off rendered frames
//! (D-240): all of it there, on a darkened blur of itself, with edges that
//! stay straight while its depth moves, and its head still on screen when the
//! camera has been over it (D-249).

mod common;

use std::path::{Path, PathBuf};

use spoonstill_core::direct::{Scene, direct};
use spoonstill_core::lettering::Area;
use spoonstill_core::living::{Living, PANEL_AMPLITUDE};
use spoonstill_core::look::SceneEnergy;
use spoonstill_core::motion::build_filter;
use spoonstill_core::shot::{Key, Shot, ShotKind};
use spoonstill_core::transition::{Drawn, Transition};
use spoonstill_core::window::Window;
use spoonstill_core::{
    Anchor, Aspect, Camera, Fit, MotionKind, MotionSpec, OutputSpec, SourceGeometry,
};
use spoonstill_media::command::FfmpegCommand;
use spoonstill_media::lettering;
use spoonstill_media::living::LivingShot;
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

/// A little way in, from left of the middle to right of it.
fn slide() -> Shot {
    let at = |x| Window::close(1.1, (x, 0.5));
    let keys = [
        Key {
            t: 0.0,
            at: at(0.46),
        },
        Key {
            t: 1.0,
            at: at(0.54),
        },
    ];
    Shot::new(ShotKind::Slide, &keys, 0.0)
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

/// A panel into a panel, end to end, with depth and without: the segment passes
/// its own profile check, opens on the outgoing one and ends on the incoming.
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
                focus: 0.5,
                ..Living::FLAT
            },
            still: Vec::new(),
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
            frames: Drawn {
                kind: Transition::Dissolve,
                seconds: 0.4,
                because: "a test",
            }
            .frames(30, 30),
            previous: Some(PreviousShot {
                image: bright.clone(),
                geometry: panel(),
                shot: slide(),
                living,
                panels: Vec::new(),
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
    let panel = tall.panel(&output, Fit::Blur).expect("a tall one");
    // The head, on the canvas.
    let place = |x: f64, y: f64| tall.on_frame(&output, Fit::Blur, (x / 540.0, y / 960.0));
    let ((left, top), (right, bottom)) = (place(200.0, 36.0), place(340.0, 156.0));
    let head_area = Area {
        left,
        top,
        right,
        bottom,
    };
    // Whether or not anybody saw the head, for a kit that is not there; the
    // place to look at is as low as one can be.
    let scene = |stacked, seen: bool, seed| Scene {
        text: "He stood where he had always stood, and he waited. Nobody came.",
        seconds: 6.0,
        energy: SceneEnergy::Normal,
        heads: if seen { vec![head_area] } else { vec![] },
        bubble: None,
        words: vec![],
        points: [place(270.0, 912.0), place(270.0, 768.0)],
        panel: Some(panel),
        to_read: false,
        stacked,
        page: vec![],
        insets: vec![],
        aside: None,
        blow: false,
        most: 2.0,
        lives: true,
        seed,
    };
    // How much of the head is on screen in the first frame, the middle one and
    // the last: 1 is all of it, at whatever size the camera shows it.
    let head = |name: &str, picture: &Path, shot: Shot| {
        let out = dir.join(format!("{name}.mp4"));
        let narration = common::narration(6.0);
        let mut request = SceneRequest::new(picture.to_path_buf(), narration, out.clone(), output);
        request.encode.preset = "veryfast".to_string();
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
            let z = shot.lasting(6.0).at(n as f64 / 30.0).zoom();
            let whole = 140.0 * 120.0 * (360.0 / 960.0 * z).powi(2);
            red as f64 / whole
        })
    };

    let scroll = (0..100)
        .map(|seed| direct(&[scene(several, false, seed)])[0])
        .find(|shot| shot.kind == ShotKind::Scroll)
        .expect("a strip is read down");
    let [first, _, last] = head("strip", &strip, scroll);
    assert!(
        first > 0.9 && last == 0.0,
        "read down: {first}, then {last}"
    );

    // Six of the kinds that drawings get when a film is all of them;
    // `direct.rs` has every kind.
    let film = |known: bool| {
        (0..60)
            .map(|seed| scene(one, known, seed))
            .collect::<Vec<_>>()
    };
    let mut seen: Vec<ShotKind> = Vec::new();
    let shots = [true, false].map(|known| (known, direct(&film(known))));
    for (known, shot) in
        (shots.iter()).flat_map(|(known, all)| all.iter().map(move |s| (*known, *s)))
    {
        assert_ne!(shot.kind, ShotKind::Scroll, "a drawing is not read down");
        if seen.len() == 6 || seen.contains(&shot.kind) {
            continue;
        }
        seen.push(shot.kind);
        let shares = head(shot.kind.as_str(), &drawing, shot);
        // A tilt comes up to it and stays; any other has it all the time.
        let from = if shot.kind == ShotKind::Tilt { 2 } else { 0 };
        assert!(
            shares[from..].iter().all(|share| *share > 0.93),
            "{known} {shares:?}: {shot:?}"
        );
    }
    assert!(seen.len() >= 4, "only {seen:?}");
}
