//! The Story camera, on rendered segments (D-259).
//!
//! `spoonstill-core` decides what it does as numbers; these tests check what is
//! on the screen: a picture that comes closer by 1.5% in a second over a
//! background that does not move at all, colours that are the picture's own, and
//! the few things that happen on a cut.

mod common;

use std::path::{Path, PathBuf};

use spoonstill_core::shock::Jolt;
use spoonstill_core::shot::{Key, Shot, ShotKind};
use spoonstill_core::story::Beat;
use spoonstill_core::transition::Transition;
use spoonstill_core::window::Window;
use spoonstill_core::{Anchor, Aspect, Camera, MotionKind, MotionSpec, OutputSpec};
use spoonstill_media::command::FfmpegCommand;
use spoonstill_media::scene::{Cancel, SceneRequest, TransitionIn, render_scene};

const SECONDS: f64 = 2.0;

/// Closer by 1.5% in a second, as the camera has every picture.
fn creep() -> Shot {
    let near = Window {
        w: (-0.015 * SECONDS).exp(),
        ..Window::WHOLE
    };
    let keys = [
        Key {
            t: 0.0,
            at: Window::WHOLE,
        },
        Key {
            t: SECONDS,
            at: near,
        },
    ];
    Shot::new(ShotKind::Creep, &keys, 0.0)
}

/// A flat picture of one grey, `size` pixels.
fn grey(dir: &Path, (w, h): (u32, u32), level: &str) -> PathBuf {
    let path = dir.join(format!("grey-{w}x{h}-{level}.png"));
    let mut command = FfmpegCommand::new(common::tools().ffmpeg());
    command
        .args(["-v", "error", "-y", "-f", "lavfi", "-i"])
        .arg(format!("color=c={level}:s={w}x{h}"))
        .args(["-frames:v", "1"])
        .arg(&path);
    common::run(command);
    path
}

/// One scene at 720p, told as `change` says.
fn render(
    dir: &Path,
    name: &str,
    image: PathBuf,
    aspect: Aspect,
    camera: Camera,
    change: impl FnOnce(&mut SceneRequest),
) -> (PathBuf, OutputSpec) {
    let output = OutputSpec::new(aspect, 720, 30).expect("720p");
    let out = dir.join(format!("{name}.mp4"));
    let narration = common::narration(SECONDS);
    let mut request = SceneRequest::new(image, narration, out.clone(), output);
    request.motion = Some(MotionSpec {
        shot: Some(creep()),
        ..MotionSpec::new(MotionKind::ZoomIn, 0.1, Anchor::Center).with_camera(camera)
    });
    // Near enough to what was drawn for the pixels to be counted.
    request.encode.preset = "veryfast".to_string();
    request.encode.crf = 4;
    change(&mut request);
    render_scene(
        &common::tools(),
        &request,
        &Cancel::new(),
        &spoonstill_core::diagnostics::Noop,
        &mut |_| {},
    )
    .unwrap_or_else(|e| panic!("{name}: {e}"));
    (out, output)
}

/// The luma of every frame, whole, from 0 to 255.
fn frames(video: &Path, output: OutputSpec) -> Vec<Vec<u8>> {
    let all = common::luma(video, output.width(), output.height());
    assert_eq!(all.len(), 60);
    all
}

fn mean(luma: &[u8]) -> f64 {
    luma.iter().map(|px| f64::from(*px)).sum::<f64>() / luma.len() as f64
}

/// An upright picture in a wide film: it grows by 1.5% in a second from its
/// first frame to its last, evenly, and what is on both sides of it is the same
/// in every frame.
#[test]
fn a_picture_grows_evenly_over_a_background_that_does_not_move() {
    let dir = common::out_dir("story-creep");
    // A white box of 300 on a black picture of 600 by 900: 240 on a screen of 720.
    let still = common::boxed_still(600, 900, 300, 500);
    let landscape = Aspect::Landscape16x9;
    let (video, output) = render(&dir, "creep", still, landscape, Camera::Story, |_| {});
    let film = frames(&video, output);
    let w = output.width() as usize;
    let row = |frame: &[u8]| frame[360 * w..][..w].to_vec();
    let width = |frame: &[u8]| -> f64 {
        let row = row(frame);
        let white = |px: &u8| f64::from(*px) / 255.0;
        row[430..850].iter().map(white).sum()
    };
    let widths: Vec<f64> = film.iter().map(|frame| width(frame)).collect();
    let (first, last) = (widths[0], widths[59]);
    assert!((first - 240.0).abs() < 1.5, "{first}");
    let grew = (last / first).ln() / (59.0 / 30.0);
    assert!((grew - 0.015).abs() < 0.0015, "{grew} a second");
    let steps: Vec<f64> = widths.windows(2).map(|two| two[1] - two[0]).collect();
    assert!(
        steps.iter().all(|step| (-0.12..0.4).contains(step)),
        "{steps:.2?}"
    );
    // The picture covers 480 of 1280 pixels at first: 400 to 880.
    for (at, frame) in film.iter().enumerate() {
        let (row, first) = (row(frame), row(&film[0]));
        let most = (0..380).chain(900..w).map(|x| row[x].abs_diff(first[x]));
        assert!(most.max() <= Some(2), "the background moves in frame {at}");
    }
}

/// The Recap camera grades a picture and darkens its corners; this one shows it
/// as it was drawn, from corner to corner.
#[test]
fn a_story_picture_is_not_graded() {
    let dir = common::out_dir("story-grade");
    let still = grey(&dir, (1280, 720), "0x808080");
    let wide = Aspect::Landscape16x9;
    let (video, output) = render(&dir, "story", still, wide, Camera::Story, |_| {});
    let film = frames(&video, output);
    for frame in [&film[0], &film[59]] {
        let (least, most) = (frame.iter().min(), frame.iter().max());
        assert!(
            least >= Some(&127) && most <= Some(&129),
            "{least:?} {most:?}"
        );
    }
}

/// White at once and gone in five frames; black at the end; out of black in the
/// next one; each only where it was asked for.
#[test]
fn what_happens_on_a_cut_is_on_the_screen() {
    let dir = common::out_dir("story-beats");
    let still = grey(&dir, (1280, 720), "0x606060");
    let light = |name: &str, change: &dyn Fn(&mut SceneRequest)| -> Vec<f64> {
        let still = still.clone();
        let wide = Aspect::Landscape16x9;
        let (video, output) = render(&dir, name, still, wide, Camera::Story, |r| change(r));
        frames(&video, output).iter().map(|f| mean(f)).collect()
    };
    let plain = light("plain", &|_| {});
    let level = plain[0];
    assert!(plain.iter().all(|now| (now - level).abs() < 1.0));

    let beat = |jolt, at| Beat {
        jolt,
        at,
        because: "a test",
    };
    let flash = light("flash", &|r| r.beat = Some(beat(Jolt::Flash, 0.0)));
    assert!(flash[0] > 210.0, "{}", flash[0]);
    assert!(flash[..6].windows(2).all(|two| two[1] < two[0]));
    assert!(flash[6..].iter().all(|now| (now - level).abs() < 1.0));
    let later = light("later", &|r| r.beat = Some(beat(Jolt::Flash, 1.0)));
    assert!((later[29] - level).abs() < 1.0 && later[30] > 210.0);
    assert!((later[38] - level).abs() < 1.0);

    let closes = light("closes", &|r| r.closes = true);
    assert!((closes[46] - level).abs() < 1.0, "{}", closes[46]);
    assert!(closes[48..].windows(2).all(|two| two[1] < two[0]));
    assert!(closes[59] < 0.6, "{}", closes[59]);

    let dawn = light("dawn", &|r| {
        r.transition = Some(TransitionIn {
            kind: Transition::Dawn,
            frames: 19,
            previous: None,
        });
    });
    assert!(dawn[..4].iter().all(|now| *now < 0.6));
    assert!(dawn[4..19].windows(2).all(|two| two[1] > two[0]));
    assert!((dawn[20] - level).abs() < 1.0);
}

/// Every shape of film and of picture is drawn, and none of them has a frame
/// with a black bar or an empty corner in it.
#[test]
fn every_shape_of_picture_fills_every_shape_of_film() {
    let dir = common::out_dir("story-shapes");
    for aspect in [
        Aspect::Landscape16x9,
        Aspect::Portrait9x16,
        Aspect::Square1x1,
    ] {
        for size in [(1280, 720), (720, 1280), (900, 900), (400, 1600)] {
            let still = grey(&dir, size, "0x909090");
            let name = format!("{aspect:?}-{}x{}", size.0, size.1);
            let (video, output) = render(&dir, &name, still, aspect, Camera::Story, |r| {
                // Smaller than it is: what it shows then is the background.
                r.beat = Some(Beat {
                    jolt: Jolt::Land,
                    at: 0.0,
                    because: "a test",
                });
            });
            for (at, frame) in frames(&video, output).iter().enumerate() {
                let least = frame.iter().min().copied().expect("a frame");
                assert!(least > 130, "{name}: {least} in frame {at}");
            }
        }
    }
}
