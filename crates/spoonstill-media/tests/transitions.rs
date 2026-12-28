//! What a scene opens with, read back off rendered segments (D-221, D-254).
//!
//! In most of these the outgoing still is white from edge to edge and the
//! incoming one black with a small white box in the middle, so one row near the
//! top of the frame says which shot is where: white is the old one, black the
//! new.

mod common;

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use spoonstill_core::diagnostics::{Diagnostics, Event};
use spoonstill_core::living::Living;
use spoonstill_core::shot::{Key, Shot, ShotKind};
use spoonstill_core::transition::{Drawn, Transition, Way};
use spoonstill_core::window::Window;
use spoonstill_core::{Anchor, Aspect, Camera, MotionKind, MotionSpec, OutputSpec, SourceGeometry};
use spoonstill_media::command::FfmpegCommand;
use spoonstill_media::living::LivingShot;
use spoonstill_media::scene::{Cancel, PreviousShot, SceneRequest, TransitionIn, render_scene};

const WIDTH: u32 = 640;
const ROW: u32 = 20;

/// Every transition there is, each that goes somewhere going one way.
const ALL: [Transition; 15] = [
    Transition::FadeIn,
    Transition::Dissolve,
    Transition::Linger,
    Transition::Focus,
    Transition::Dip,
    Transition::Glow,
    Transition::Flash,
    Transition::Slide(Way::Left),
    Transition::Whip(Way::Right),
    Transition::Cover(Way::Up),
    Transition::Ink(Way::Down),
    Transition::Through,
    Transition::Iris,
    Transition::Glide,
    Transition::Dawn,
];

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

fn recap(shot: Shot) -> MotionSpec {
    MotionSpec {
        shot: Some(shot),
        ..MotionSpec::new(MotionKind::ZoomIn, 0.1, Anchor::Center).with_camera(Camera::Recap)
    }
}

/// A shot from one window to another, planned to take `seconds`.
fn shot(from: Window, to: Window, seconds: f64) -> Shot {
    let keys = [Key { t: 0.0, at: from }, Key { t: seconds, at: to }];
    Shot::new(ShotKind::Push, &keys, 0.6)
}

fn held() -> Shot {
    shot(Window::WHOLE, Window::WHOLE, 2.0)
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
    request.motion = Some(recap(held()));
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let scene_frames = (seconds * 30.0).ceil() as u32;
    let drawn = kind.map(|kind| Drawn {
        kind,
        seconds: kind.seconds(),
        because: "a test",
    });
    let frames = drawn.map_or(0, |drawn| drawn.frames(30, scene_frames));
    request.transition = kind.map(|kind| TransitionIn {
        kind,
        frames,
        previous: Some(PreviousShot {
            image: common::boxed_still(1600, 900, 1600, 900),
            geometry: SourceGeometry::new(1600, 900, 1, 1).expect("geometry"),
            shot: held(),
            living: None,
            panels: Vec::new(),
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

/// D-249. A cut is a cut: the first frame is the new shot's own, and the
/// encoder is asked for nothing but the frames and the voice.
#[test]
fn a_plain_cut_asks_for_nothing_of_the_scene_before() {
    let (request, _) = request(None, 1.2, "transition-none");
    let (light, commands) = render(&request, "a plain cut");
    assert!(light.iter().all(|&l| l < 0.02), "{light:?}");
    let encode = commands
        .iter()
        .find(|c| c.contains("-filter_complex"))
        .expect("the encode");
    for effect in ["fade", "blend", "blur", "[2:v]", "loop=", "geq", "zoompan"] {
        assert!(!encode.contains(effect), "{effect} in {encode}");
    }
    assert_eq!(
        encode.matches(" -i ").count(),
        2,
        "the frames and the voice"
    );
}

/// A dissolve opens on the old shot whole, only ever leaves it, and is over
/// when it says: six tenths of a second.
#[test]
fn a_dissolve_leaves_the_old_shot_once_and_is_gone_when_it_ends() {
    let (request, frames) = request(Some(Transition::Dissolve), 2.5, "transition-dissolve");
    assert_eq!(frames, 18, "0.60 s at 30 fps");
    let (light, _) = render(&request, "a dissolve");
    assert!(light[0] > 0.75, "frame 0 is the old shot: {:.2}", light[0]);
    for (i, pair) in light.windows(2).enumerate() {
        assert!(pair[1] <= pair[0] + 0.01, "it came back at frame {i}");
    }
    // Half of the light is seven tenths of what a file holds for it.
    let half = light[frames as usize / 2] / light[0];
    assert!((0.62..=0.78).contains(&half), "half-way: {half:.2}");
    for (i, l) in light.iter().enumerate().skip(frames as usize) {
        assert!(*l < 0.02, "frame {i} still shows the old shot");
    }
}

/// Each renders a segment the renderer's own profile check accepts — the pixel
/// format, the colour tags and the frame count of a scene with no transition
/// at all — and leaves nothing behind.
#[test]
fn every_transition_renders_a_segment_of_the_scenes_own_length() {
    for kind in ALL {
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

/// A picture with something everywhere in it, and what is near in it.
fn picture(dir: &Path, name: &str, colours: &str) -> (PathBuf, PathBuf) {
    let still = dir.join(format!("{name}.png"));
    let mut c = FfmpegCommand::new(common::tools().ffmpeg());
    c.args(["-hide_banner", "-loglevel", "error", "-y", "-f", "lavfi"])
        .arg("-i")
        .arg(format!(
            "gradients=s=1600x900:{colours}:seed=7:speed=0.00001"
        ))
        .args(["-vf", "drawgrid=w=100:h=100:t=6:c=white@0.6"])
        .args(["-frames:v", "1"])
        .arg(&still);
    common::run(c);
    let mut map = b"SSDEPTH1".to_vec();
    for size in [320_u32, 180] {
        map.extend(size.to_le_bytes());
    }
    for (w, h) in [(320_u32, 180_u32), (64, 64)] {
        for k in 0..w * h {
            // Nearer toward the bottom left, as a floor is.
            let share = |v: u32, of: u32| f64::from(v) / f64::from(of);
            let near = 0.1 + 0.8 * share(k / w, h) * (1.0 - 0.5 * share(k % w, w));
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            map.extend(((near * 65535.0) as u16).to_le_bytes());
        }
    }
    let depth = dir.join(format!("{name}.depth"));
    std::fs::write(&depth, map).expect("map written");
    (still, depth)
}

/// Every frame of a segment, `yuv420p`.
fn frames(segment: &Path) -> Vec<Vec<u8>> {
    let raw = segment.with_extension("yuv");
    let mut c = FfmpegCommand::new(common::tools().ffmpeg());
    c.args(["-hide_banner", "-loglevel", "error", "-y"])
        .input(segment)
        .args(["-map", "0:v", "-f", "rawvideo"])
        .arg(&raw);
    common::run(c);
    let all = std::fs::read(&raw).expect("the frames");
    let _ = std::fs::remove_file(&raw);
    all.chunks_exact(640 * 360 * 3 / 2)
        .map(<[u8]>::to_vec)
        .collect()
}

fn apart(a: &[u8], b: &[u8]) -> f64 {
    let sum: u64 = a
        .iter()
        .zip(b)
        .map(|(a, b)| u64::from(a.abs_diff(*b)))
        .sum();
    sum as f64 / a.len() as f64
}

/// D-254. The scene before goes on in the next one's first frames from where
/// its own segment stopped, still moving and at the pace it had: two segments
/// rendered apart, in any order, are one film where they meet. Its narration
/// came out shorter than was planned, which must not show.
///
/// How much changes from the last frame of one to the first of the other is
/// what changes between any two frames of a camera that moves, and no more.
#[test]
fn a_transition_begins_where_the_scene_before_stopped() {
    let dir = common::out_dir("transition-joins");
    let output = OutputSpec::new(Aspect::Landscape16x9, 360, 30).expect("360p");
    let (one, one_depth) = picture(&dir, "one", "c0=0x203060:c1=0xC08040:nb_colors=2");
    let (two, two_depth) = picture(&dir, "two", "c0=0x90B050:c1=0x402030:nb_colors=2");
    let push = shot(Window::WHOLE, Window::close(1.35, (0.62, 0.40)), 4.0).of((0.62, 0.40));
    let pull = shot(Window::close(1.4, (0.4, 0.45)), Window::WHOLE, 4.0);
    let living = |depth: &Path, shot: &Shot| LivingShot {
        depth: depth.to_path_buf(),
        living: Living::plan(11, shot, 0.5, 4.0),
        still: Vec::new(),
    };
    let scene = |image: &Path, shot: Shot, living: LivingShot, name: &str| {
        let out = dir.join(format!("{name}.mp4"));
        let mut request =
            SceneRequest::new(image.to_path_buf(), common::narration(2.4), out, output);
        request.encode.preset = "veryfast".to_string();
        request.encode.crf = 12;
        request.motion = Some(recap(shot));
        request.living = Some(living);
        request
    };
    let make = |request: &SceneRequest| {
        let made = render_scene(
            &common::tools(),
            request,
            &Cancel::new(),
            &spoonstill_core::diagnostics::Noop,
            &mut |_| {},
        );
        frames(
            &made
                .unwrap_or_else(|e| panic!("{}: {e}", request.out.display()))
                .path,
        )
    };
    let before = make(&scene(&one, push, living(&one_depth, &push), "before"));
    let last = &before[before.len() - 1];
    let usual = apart(&before[before.len() - 2], last);
    let plain = make(&scene(&two, pull, living(&two_depth, &pull), "plain"));
    // A glide sets off at its fastest, so its first frame is a step (D-259).
    let soft = |kind: &Transition| kind.needs_previous() && *kind != Transition::Glide;
    for kind in ALL.into_iter().filter(soft) {
        let mut next = scene(&two, pull, living(&two_depth, &pull), kind.as_str());
        next.transition = Some(TransitionIn {
            kind,
            frames: 20,
            previous: Some(PreviousShot {
                image: one.clone(),
                geometry: SourceGeometry::new(1600, 900, 1, 1).expect("geometry"),
                shot: push,
                living: Some(living(&one_depth, &push)),
                panels: Vec::new(),
            }),
        });
        let after = make(&next);
        assert_eq!(after.len(), 72, "{kind:?}");
        let join = apart(last, &after[0]);
        assert!(
            join < usual + 2.5,
            "{kind:?}: the join changes {join:.2} levels, any two frames {usual:.2}"
        );
        // And when it is over the scene is the one it would have been without.
        let (own, same) = (apart(&after[20], &after[21]), apart(&after[20], &plain[20]));
        assert!(
            same < 1.2,
            "{kind:?}: {same:.2} levels from the plain scene, {own:.2} a frame"
        );
        let leaves = apart(&after[19], &after[20]);
        assert!(
            leaves < own + 3.0,
            "{kind:?}: it ends with a jump of {leaves:.2} levels"
        );
    }
}
