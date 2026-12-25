//! What a scene opens with, read back off the rendered segment (D-221, D-249).
//!
//! The outgoing still is white from edge to edge and the incoming one black
//! with a small white box in the middle, so one row near the top of the frame
//! says which shot is where: white is the old one, black the new.

mod common;

use std::sync::Mutex;

use spoonstill_core::diagnostics::{Diagnostics, Event};
use spoonstill_core::transition::Transition;
use spoonstill_core::{Anchor, Aspect, Camera, MotionKind, MotionSpec, OutputSpec, SourceGeometry};
use spoonstill_media::scene::{Cancel, PreviousShot, SceneRequest, TransitionIn, render_scene};

const WIDTH: u32 = 640;
const ROW: u32 = 20;

/// Every FFmpeg command a render ran.
#[derive(Default)]
struct Commands(Mutex<Vec<String>>);

impl Diagnostics for Commands {
    fn record(&self, event: &Event) {
        let command = event.fields.iter().find(|(key, _)| key == "command");
        if let Some((_, command)) = command {
            self.0.lock().expect("a list").push(command.clone());
        }
    }
}

fn request(kind: Option<Transition>, seconds: f64, name: &str) -> (SceneRequest, u32) {
    let output = OutputSpec::new(Aspect::Landscape16x9, 360, 30).expect("360p");
    let dir = common::out_dir(name);
    let mut request = SceneRequest::new(
        common::boxed_still(1600, 900, 400, 300),
        common::narration(seconds),
        dir.join("segment.mp4"),
        output,
    );
    request.encode.preset = "veryfast".to_string();
    request.motion =
        Some(MotionSpec::new(MotionKind::ZoomIn, 0.1, Anchor::Center).with_camera(Camera::Recap));
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let scene_frames = (seconds * 30.0).ceil() as u32;
    let frames = kind.map_or(0, |kind| kind.frames(30, scene_frames));
    request.transition = kind.map(|kind| TransitionIn {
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

/// The row's own light on every frame of the segment, from 0 to 1, and the
/// commands that drew it. (`row_luma` answers in full range: black is 0.)
fn render(request: &SceneRequest, name: &str) -> (Vec<f64>, Vec<String>) {
    let commands = Commands::default();
    let rendered = render_scene(
        &common::tools(),
        request,
        &Cancel::new(),
        &commands,
        &mut |_| {},
    )
    .unwrap_or_else(|e| panic!("{name}: {e}"));
    let rows = common::row_luma(&rendered.path, WIDTH, ROW);
    assert_eq!(rows.len(), rendered.frames as usize, "{name}");
    let light = rows
        .iter()
        .map(|row| {
            let sum: f64 = row.iter().map(|&l| f64::from(l)).sum();
            sum / f64::from(WIDTH) / 255.0
        })
        .collect();
    (light, commands.0.into_inner().expect("a list"))
}

/// D-249. A cut is a cut: the first frame is the new shot's own, and nothing
/// of the scene before — not a frame of it, not a filter — is asked for.
#[test]
fn a_plain_cut_asks_for_nothing_of_the_scene_before() {
    let (request, _) = request(None, 1.2, "transition-none");
    let (light, commands) = render(&request, "a plain cut");
    assert!(light.iter().all(|&l| l < 0.02), "{light:?}");
    let encode = commands
        .iter()
        .find(|c| c.contains("-filter_complex"))
        .expect("the encode");
    for effect in ["fade", "blend", "blur", "[2:v]", "loop=", "geq=lum"] {
        assert!(!encode.contains(effect), "{effect} in {encode}");
    }
    assert_eq!(encode.matches(" -i ").count(), 2, "the still and its voice");
}

/// A dissolve opens on the old shot whole, only ever leaves it, and is over
/// when it says: four tenths of a second.
#[test]
fn a_dissolve_leaves_the_old_shot_once_and_is_gone_when_it_ends() {
    let (request, frames) = request(Some(Transition::Dissolve), 1.5, "transition-dissolve");
    assert_eq!(frames, 12, "0.40 s at 30 fps");
    let (light, _) = render(&request, "a dissolve");
    assert!(light[0] > 0.75, "frame 0 is the old shot: {:.2}", light[0]);
    for (i, pair) in light.windows(2).enumerate() {
        assert!(pair[1] <= pair[0] + 0.01, "it came back at frame {i}");
    }
    let half = light[frames as usize / 2] / light[0];
    assert!((0.4..=0.6).contains(&half), "half-way: {half:.2}");
    for (i, l) in light.iter().enumerate().skip(frames as usize) {
        assert!(*l < 0.02, "frame {i} still shows the old shot");
    }
}

/// Each renders a segment the renderer's own profile check accepts — the pixel
/// format, the colour tags and the frame count of a scene with no transition
/// at all — and leaves nothing behind.
#[test]
fn every_transition_renders_a_segment_of_the_scenes_own_length() {
    for kind in [Transition::FadeIn, Transition::Dissolve] {
        let name = format!("transition-length-{}", kind.as_str());
        let (request, _) = request(Some(kind), 1.2, &name);
        let (light, _) = render(&request, &name);
        assert_eq!(light.len(), 36, "{name}: frames decoded");
        // Whatever it did, it ended on the new shot.
        assert!(light[35] < 0.02, "{name}: {:.2}", light[35]);
        let dir = request.out.parent().expect("a folder");
        let left: Vec<String> = std::fs::read_dir(dir)
            .expect("the output folder")
            .filter_map(|e| e.ok().map(|e| e.file_name().to_string_lossy().into_owned()))
            .filter(|n| n.contains(".partial") || n.ends_with(".rgba"))
            .collect();
        assert!(left.is_empty(), "{name}: left behind {left:?}");
    }
}
