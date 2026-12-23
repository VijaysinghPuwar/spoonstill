//! The cut into a scene, read back off the rendered segment (D-221).
//!
//! The outgoing still is white from edge to edge and the incoming one black
//! with a small white box in the middle, so one row near the top of the frame
//! says which shot is where: white is the old one, black the new.

mod common;

use spoonstill_core::transition::{Side, Transition};
use spoonstill_core::{Anchor, Aspect, Camera, MotionKind, MotionSpec, OutputSpec, SourceGeometry};
use spoonstill_media::command::FfmpegCommand;
use spoonstill_media::scene::{Cancel, PreviousShot, SceneRequest, TransitionIn, render_scene};

const WIDTH: u32 = 640;
const ROW: u32 = 20;

fn request(kind: Transition, seconds: f64, name: &str) -> (SceneRequest, u32) {
    let output = OutputSpec::new(Aspect::Landscape16x9, 360, 30).expect("360p");
    let dir = common::out_dir(name);
    let mut request = SceneRequest::new(
        common::boxed_still(1600, 900, 400, 300),
        common::narration(seconds),
        dir.join("segment.mp4"),
        output,
    );
    request.encode.preset = "veryfast".to_string();
    request.motion = Some(MotionSpec {
        camera: Camera::Recap,
        punch_in: kind.punches(),
        ..MotionSpec::new(MotionKind::ZoomIn, 0.1, Anchor::Center)
    });
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let scene_frames = (seconds * 30.0).ceil() as u32;
    let frames = kind.frames(30, scene_frames);
    request.transition = Some(TransitionIn {
        kind,
        frames,
        previous: Some(PreviousShot {
            image: common::boxed_still(1600, 900, 1600, 900),
            geometry: SourceGeometry::new(1600, 900, 1, 1).expect("geometry"),
            motion: MotionSpec::new(MotionKind::ZoomOut, 0.1, Anchor::Center),
            living: None,
        }),
    });
    (request, frames)
}

#[test]
fn a_whip_carries_the_old_shot_out_to_the_left_and_is_gone_when_it_ends() {
    let tools = common::tools();
    let kind = Transition::Whip(Side::Left);
    let (request, frames) = request(kind, 1.5, "transition-whip");
    assert_eq!(frames, 8, "0.28 s at 30 fps");
    let rendered = render_scene(
        &tools,
        &request,
        &Cancel::new(),
        &spoonstill_core::diagnostics::Noop,
        &mut |_| {},
    )
    .unwrap_or_else(|e| panic!("{e}"));

    let rows = common::row_luma(&rendered.path, WIDTH, ROW);
    assert_eq!(rows.len(), rendered.frames as usize);
    let white = |frame: usize| rows[frame].iter().filter(|&&l| l > 128).count();
    let white_x = |frame: usize| {
        let (sum, n) = rows[frame]
            .iter()
            .enumerate()
            .filter(|(_, l)| **l > 128)
            .fold((0usize, 0usize), |(s, n), (x, _)| (s + x, n + 1));
        sum as f64 / n.max(1) as f64
    };

    // The cut opens on the old shot, whole.
    assert!(
        white(0) > (WIDTH as usize) * 9 / 10,
        "frame 0: {} white",
        white(0)
    );
    // It only ever leaves: the white never grows back.
    for frame in 1..frames as usize {
        assert!(
            white(frame) <= white(frame - 1) + 8,
            "frame {frame}: {} white after {}",
            white(frame),
            white(frame - 1)
        );
    }
    // Half-way it is half gone, and what is left of it is on the left.
    let middle = frames as usize / 2;
    assert!(
        (WIDTH as usize / 5..WIDTH as usize * 4 / 5).contains(&white(middle)),
        "frame {middle}: {} white",
        white(middle)
    );
    assert!(
        white_x(middle) < f64::from(WIDTH) / 2.0,
        "frame {middle}: centred at {}",
        white_x(middle)
    );
    // And once the transition is over, this row is the new shot's black.
    for frame in frames as usize..rows.len() {
        assert_eq!(white(frame), 0, "frame {frame} still shows the old shot");
    }
}

/// D-239: the whip's blur is switched off once the shot has landed, and no
/// frame of the scene is different for it — at every frame rate, since what
/// switches it off is a time and what it must match is a frame.
#[test]
fn a_whip_whose_blur_stops_when_it_lands_draws_the_same_frames() {
    let dir = common::out_dir("whip-blur-stops");
    let frames_of = |graph: &str, fps: u32, name: &str| {
        let sums = dir.join(name);
        let mut c = FfmpegCommand::new(common::tools().ffmpeg());
        c.args(["-hide_banner", "-loglevel", "error", "-y"])
            .arg("-filter_complex")
            .arg(format!(
                "testsrc2=s={WIDTH}x360:r={fps}:d=1.2,format=yuv420p[cam];\
                 smptebars=s={WIDTH}x360:r={fps},format=yuv420p,trim=end_frame={0}[old];{graph}",
                Transition::Whip(Side::Left).frames(fps, fps)
            ))
            .args(["-map", "[v]", "-f", "framemd5"])
            .arg(&sums);
        common::run(c);
        std::fs::read_to_string(&sums).expect("the frame sums")
    };
    for fps in [24, 25, 30, 50, 60] {
        let kind = Transition::Whip(Side::Left);
        let graph = kind
            .graph(kind.frames(fps, fps), fps, 360, "cam", Some("old"), "v")
            .expect("a whip draws");
        let (before, after) = graph.split_once(":enable='").expect("the blur is timed");
        let always = format!("{before}{}", after.split_once('\'').expect("quoted").1);
        assert!(!always.contains("enable"), "{always}");

        let (timed, whole) = (
            frames_of(&graph, fps, "timed.md5"),
            frames_of(&always, fps, "always.md5"),
        );
        assert!(timed.lines().count() > fps as usize, "{timed}");
        assert_eq!(timed, whole, "{fps} frames a second");
    }
}

/// Every effect the chooser can pick renders a segment the renderer's own
/// profile check accepts — the pixel format, the colour tags and the frame
/// count of a scene with no transition at all — and leaves nothing behind.
#[test]
fn every_transition_renders_a_segment_of_the_scenes_own_length() {
    let tools = common::tools();
    let kinds = [
        Transition::FadeIn,
        Transition::Punch,
        Transition::Whip(Side::Right),
        Transition::Dissolve,
        Transition::DipBlack,
    ];
    for kind in kinds {
        let name = format!("transition-{}", kind.as_str());
        let (request, _) = request(kind, 1.2, &name);
        let rendered = render_scene(
            &tools,
            &request,
            &Cancel::new(),
            &spoonstill_core::diagnostics::Noop,
            &mut |_| {},
        )
        .unwrap_or_else(|e| panic!("{}: {e}", kind.as_str()));
        assert_eq!(rendered.frames, 36, "{}", kind.as_str());
        let rows = common::row_luma(&rendered.path, WIDTH, ROW);
        assert_eq!(rows.len(), 36, "{}: frames decoded", kind.as_str());
        // Whatever it did, it ended on the new shot.
        assert!(
            rows[35].iter().all(|&l| l < 60),
            "{}: the last frame still shows the old shot",
            kind.as_str()
        );
        let dir = request.out.parent().expect("a folder");
        let left: Vec<String> = std::fs::read_dir(dir)
            .expect("the output folder")
            .filter_map(|e| e.ok().map(|e| e.file_name().to_string_lossy().into_owned()))
            .filter(|n| n.contains(".partial") || n.ends_with(".rgba"))
            .collect();
        assert!(left.is_empty(), "{}: left behind {left:?}", kind.as_str());
    }
}
