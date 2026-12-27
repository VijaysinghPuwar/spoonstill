//! The recap camera, on rendered segments (D-220, D-249, D-254).
//!
//! `spoonstill-core` decides the shots as numbers; these tests check what is
//! on the screen: that a scene opens at its own size and never jumps, that a
//! shot is where it says it is in every frame, that it cuts between two frames
//! and not over them, and that none ever shows anything outside the picture
//! (D-034).

mod common;

use std::path::{Path, PathBuf};

use spoonstill_core::direct::{Scene, direct};
use spoonstill_core::keep::keeping;
use spoonstill_core::lettering::{Area, Words};
use spoonstill_core::living::Living;
use spoonstill_core::look::SceneEnergy;
use spoonstill_core::motion::{Anchor, Camera, MotionKind, MotionSpec};
use spoonstill_core::shot::{Key, Shot, ShotKind};
use spoonstill_core::window::Window;
use spoonstill_core::{Aspect, Fit, OutputSpec, SourceGeometry};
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
        living: motion
            .shot
            .map_or(Living::FLAT, |shot| Living::plan(5, &shot, 0.5, seconds)),
        still: Vec::new(),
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

/// A depth map as uneven as one can be, so that everything travels as far as
/// it ever does.
fn uneven_depth(dir: &Path) -> PathBuf {
    let mut bytes = b"SSDEPTH1".to_vec();
    for size in [64_u32, 64] {
        bytes.extend(size.to_le_bytes());
    }
    for _ in 0..2 {
        for k in 0..64 * 64_u32 {
            let near = if (k / 8 + k / 64 / 8) % 2 == 0 {
                65_535_u16
            } else {
                600
            };
            bytes.extend(near.to_le_bytes());
        }
    }
    let path = dir.join("uneven.depth");
    std::fs::write(&path, bytes).expect("map written");
    path
}

fn recap(shot: Shot) -> MotionSpec {
    MotionSpec {
        shot: Some(shot),
        ..MotionSpec::new(MotionKind::ZoomIn, 0.1, Anchor::Center).with_camera(Camera::Recap)
    }
}

fn key(t: f64, zoom: f64, x: f64, y: f64) -> Key {
    Key {
        t,
        at: Window::close(zoom, (x, y)),
    }
}

/// The width of the white run in the middle row — the rectangle, on screen.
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
/// Both ways a frame is made are measured: by `zoompan`, which a scene with no
/// plan gets, and by the drawer.
#[test]
fn a_scene_opens_at_its_own_size_and_never_jumps() {
    let output = OutputSpec::new(Aspect::Landscape16x9, 1080, 30).unwrap();
    let dir = common::out_dir("recap-camera-opens");
    let unplanned =
        MotionSpec::new(MotionKind::ZoomIn, 0.10, Anchor::Center).with_camera(Camera::Recap);
    let push = Shot::new(
        ShotKind::Push,
        &[key(0.0, 1.0, 0.5, 0.5), key(3.0, 1.12, 0.5, 0.5)],
        0.5,
    );
    for (name, motion, ends) in [
        ("unplanned", unplanned, 1.10),
        ("push", recap(push), push.at(89.0 / 30.0).zoom()),
    ] {
        // 1600x900 into 1920x1080 is a cover scale of 1.2, so a box 400 wide
        // is 480 on screen when the whole picture is.
        let still = common::boxed_still(1600, 900, 400, 700);
        let (video, frames) = render(&dir, motion, None, still, output, name, 3.0);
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

/// A black still with a white box up and to the right in it.
fn cornered_still() -> PathBuf {
    let still = common::media_dir().join("bubble-corner-1600x900.png");
    if !still.exists() {
        let mut c = spoonstill_media::command::FfmpegCommand::new(common::tools().ffmpeg());
        c.args(["-hide_banner", "-loglevel", "error", "-y", "-f", "lavfi"])
            .arg("-i")
            .arg("color=black:s=1600x900,drawbox=x=1150:y=110:w=300:h=200:color=white:t=fill")
            .args(["-frames:v", "1"])
            .arg(&still);
        common::run(c);
    }
    still
}

/// Where the white box is in a 640 by 360 frame, as shares of it, and how
/// large.
fn box_in(frame: &[u8]) -> (f64, f64, f64) {
    let (mut n, mut sx, mut sy) = (0.0, 0.0, 0.0);
    for (k, l) in frame.iter().enumerate() {
        let light = f64::from(*l) / 255.0;
        if light > 0.1 {
            n += light;
            sx += light * ((k % 640) as f64 + 0.5);
            sy += light * ((k / 640) as f64 + 0.5);
        }
    }
    (sx / n / 640.0, sy / n / 360.0, n)
}

/// D-223, D-254. A shot goes where it says, in every frame of it and whatever
/// the way: in on somebody, across to what they think, held there, and by a
/// cut inside the picture. Its narration came out a second shorter than was
/// planned.
#[test]
fn a_shot_is_where_it_says_in_every_frame() {
    let output = OutputSpec::new(Aspect::Landscape16x9, 360, 30).expect("360p");
    let dir = common::out_dir("recap-camera-path");
    let thought = Shot::new(
        ShotKind::Bubble,
        &[
            key(0.0, 1.0, 0.5, 0.5),
            key(1.4, 1.5, 0.60, 0.42),
            key(2.0, 1.5, 0.60, 0.42),
            key(3.1, 1.6, 0.68, 0.32),
            key(5.0, 1.62, 0.68, 0.32),
        ],
        0.5,
    );
    let cut = Shot::new(
        ShotKind::CutIn,
        &[
            key(0.0, 1.0, 0.5, 0.5),
            key(2.0, 1.03, 0.5, 0.5),
            key(2.0, 1.7, 0.68, 0.32),
            key(4.0, 1.75, 0.68, 0.32),
        ],
        0.4,
    );
    for (shot, planned) in [(thought, 5.0), (cut, 4.0)] {
        let name = shot.kind.as_str();
        let seconds = planned - 1.0;
        let (video, frames) = render(
            &dir,
            recap(shot),
            None,
            cornered_still(),
            output,
            name,
            seconds,
        );
        let film = common::luma(&video, 640, 360);
        assert_eq!(film.len(), frames as usize, "{name}");
        let shot = shot.lasting(seconds);
        let (_, _, first) = box_in(&film[0]);
        for (i, luma) in film.iter().enumerate() {
            let at = shot.at(i as f64 / 30.0);
            let (x, y, size) = box_in(luma);
            let wanted = (
                0.5 + (1300.0 / 1600.0 - at.x) / at.w,
                0.5 + (210.0 / 900.0 - at.y) / at.w,
            );
            // A box partly off the screen has its middle somewhere else.
            let half = (150.0 / 1600.0 / at.w, 100.0 / 900.0 / at.w);
            let all = wanted.0 + half.0 < 0.99 && wanted.1 - half.1 > 0.01;
            if !all {
                continue;
            }
            assert!(
                (x - wanted.0).abs() < 0.005 && (y - wanted.1).abs() < 0.007,
                "{name} frame {i}: at {x:.3},{y:.3}, not {:.3},{:.3}",
                wanted.0,
                wanted.1
            );
            let grown = (size / first).sqrt() / shot.at(0.0).w;
            assert!(
                (grown * at.w - 1.0).abs() < 0.03,
                "{name} frame {i}: {:.3} times as large, not {:.3}",
                grown,
                1.0 / at.w
            );
        }
        if let Some(at) = shot.cuts_at() {
            // One frame it is out, the next it is in: nothing between.
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            let cut = (at * 30.0).ceil() as usize;
            let (_, _, before) = box_in(&film[cut - 1]);
            let (_, _, after) = box_in(&film[cut]);
            assert!(after / before > 2.4, "{:.2} at frame {cut}", after / before);
        }
    }
}

/// D-255. A picture as wide as an old television, with somebody's head at the
/// top of it, in a film that crops: what is on the screen is the part that was
/// kept, and the head is where everything else is told that it is.
#[test]
fn a_film_that_crops_shows_the_part_that_was_kept() {
    let output = OutputSpec::new(Aspect::Landscape16x9, 360, 30).expect("360p");
    let dir = common::out_dir("recap-camera-kept");
    let still = dir.join("tall.png");
    let mut c = spoonstill_media::command::FfmpegCommand::new(common::tools().ffmpeg());
    c.args(["-hide_banner", "-loglevel", "error", "-y", "-f", "lavfi"])
        .arg("-i")
        .arg("color=black:s=1200x900,drawbox=x=450:y=45:w=300:h=150:color=white:t=fill")
        .args(["-frames:v", "1"])
        .arg(&still);
    common::run(c);
    let head = Area {
        left: 450.0 / 1200.0,
        top: 45.0 / 900.0,
        right: 750.0 / 1200.0,
        bottom: 195.0 / 900.0,
    };
    let picture = SourceGeometry::new(1200, 900, 1, 1).expect("a size");
    let kept = keeping(picture, &output, &[head], &[]);
    let hold = Shot::new(
        ShotKind::Slide,
        &[key(0.0, 1.0, 0.5, 0.5), key(1.0, 1.0, 0.5, 0.5)],
        0.5,
    );
    let shown = |name: &str, geometry: SourceGeometry| {
        let out = dir.join(format!("{name}.mp4"));
        let narration = common::narration(1.0);
        let mut request = SceneRequest::new(still.clone(), narration, out.clone(), output);
        request.motion = Some(recap(hold));
        request.fit = Fit::Crop;
        request.source_geometry = Some(geometry);
        request.encode.preset = "veryfast".to_string();
        let log = spoonstill_core::diagnostics::Noop;
        render_scene(
            &common::tools(),
            &request,
            &Cancel::new(),
            &log,
            &mut |_| {},
        )
        .unwrap_or_else(|e| panic!("{name}: {e}"));
        let film = common::luma(&out, 640, 360);
        // Its first row and its last, down the middle of the frame.
        let white: Vec<usize> = (0..360).filter(|y| film[10][y * 640 + 320] > 128).collect();
        let (first, last) = (white[0], white[white.len() - 1]);
        (
            (first + last + 1) as f64 / 720.0,
            (last + 1 - first) as f64 / 360.0,
        )
    };
    let whole = (head.bottom - head.top) * 4.0 / 3.0;
    let (at, high) = shown("kept", kept);
    let wanted = kept.on_frame(&output, Fit::Crop, head.middle()).1;
    assert!(
        (high - whole).abs() < 0.01,
        "{high:.3} of it, not {whole:.3}"
    );
    assert!((at - wanted).abs() < 0.01, "at {at:.3}, not {wanted:.3}");
    // The middle of the picture, an eighth of it further down, cuts it off.
    let (_, middle) = shown("middle", picture);
    let left = (head.bottom - 0.125) * 4.0 / 3.0;
    assert!((middle - left).abs() < 0.01, "{middle:.3}, not {left:.3}");
}

/// The director's own shots of every kind, for two people, a bubble, and what
/// is said of them.
fn planned() -> Vec<Shot> {
    let head = |x: f64, y: f64| Area {
        left: x - 0.06,
        top: y - 0.11,
        right: x + 0.06,
        bottom: y + 0.11,
    };
    let bubble = Area {
        left: 0.62,
        top: 0.06,
        right: 0.92,
        bottom: 0.42,
    };
    let said = |x: f64, y: f64| Words {
        area: Area {
            left: x - 0.1,
            top: y - 0.08,
            right: x + 0.1,
            bottom: y + 0.08,
        },
        letters: 30,
    };
    let lines = [
        "He looked at her, and she looked at the door. Nobody moved.",
        "Then it hit him all at once. He had been here before, long ago, with somebody else.",
        "The strike landed!",
        "She said nothing.",
    ];
    let mut film = Vec::new();
    for k in 0..240_u64 {
        let of = |every: u64| k.is_multiple_of(every);
        let text = lines[(k % 4) as usize];
        film.push(Scene {
            text,
            seconds: [6.0, 7.5, 3.0, 2.2][(k % 4) as usize],
            energy: if of(9) {
                SceneEnergy::Impact
            } else {
                SceneEnergy::Normal
            },
            heads: match k % 5 {
                0 => vec![],
                1 | 2 => vec![head(0.3, 0.45)],
                _ => vec![head(0.25, 0.4), head(0.75, 0.5)],
            },
            bubble: of(7).then_some(bubble),
            words: match k % 6 {
                0 => vec![said(0.2, 0.1), said(0.8, 0.88)],
                3 => vec![said(0.85, 0.15)],
                _ => vec![],
            },
            points: [(0.7, 0.35), (0.25, 0.6)],
            panel: None,
            to_read: of(17),
            stacked: false,
            page: vec![],
            insets: vec![],
            aside: None,
            blow: of(9),
            most: 1.9,
            lives: !of(3),
            seed: k * 7919,
        });
    }
    direct(&film)
}

/// Every move the director makes, and every one a scene without a plan gets,
/// never shows anything outside the picture (D-034): not where the camera goes
/// and not where what is near in the picture travels past its edge. The
/// picture is white to its edges, so the darkest an edge may be is what the
/// vignette leaves in a corner.
#[test]
fn no_move_ever_leaves_the_picture() {
    let output = OutputSpec::new(Aspect::Landscape16x9, 360, 30).unwrap();
    let image = common::boxed_still(1600, 1200, 1600, 1200);
    let dir = common::out_dir("recap-camera-edges");
    let depth = uneven_depth(&dir);
    let mut moves: Vec<(String, MotionSpec, Option<&Path>)> = Vec::new();
    for kind in MotionKind::ALL {
        for anchor in [Anchor::Center, Anchor::NorthEast, Anchor::SouthWest] {
            let motion = MotionSpec::new(kind, 0.12, anchor).with_camera(Camera::Recap);
            moves.push((format!("{kind}-{anchor}"), motion, None));
        }
    }
    // Two of every kind there is, the one that goes the closest among them.
    let shots = planned();
    let mut kinds: Vec<ShotKind> = Vec::new();
    for shot in &shots {
        if !kinds.contains(&shot.kind) {
            kinds.push(shot.kind);
        }
    }
    assert!(kinds.len() >= 12, "only {kinds:?} were planned");
    for kind in kinds {
        let own = || shots.iter().filter(|shot| shot.kind == kind);
        let closest = own().max_by(|a, b| a.closest().total_cmp(&b.closest()));
        for (n, shot) in own().take(1).chain(closest).enumerate() {
            let name = format!("{}-{n}", kind.as_str());
            moves.push((name, recap(*shot), Some(&depth)));
        }
    }
    for (name, motion, depth) in moves {
        let (video, frames) = render(&dir, motion, depth, image.clone(), output, &name, 1.6);
        let last = frames - 1;
        let probe = [0, 1, 3, 6, last / 2, last];
        let minima = common::border_luma_minima(&video, output.width(), output.height(), &probe);
        for (frame, minimum) in probe.iter().zip(&minima) {
            assert!(*minimum > 180, "{name}: frame {frame} reads {minimum}");
        }
    }
}

/// D-224. The reference's vignette, measured: on a flat grey picture the
/// corners come out a fifth darker than the middle and the middle of each
/// side about 6% — Recap Forge's `make_vignette` at 0.2 gives 0.80 and 0.94.
#[test]
fn the_vignette_is_the_references() {
    let still = common::media_dir().join("flat-grey-1600x900.png");
    if !still.exists() {
        let mut c = spoonstill_media::command::FfmpegCommand::new(common::tools().ffmpeg());
        c.args(["-hide_banner", "-loglevel", "error", "-y", "-f", "lavfi"])
            .arg("-i")
            .arg("color=0x909090:s=1600x900")
            .args(["-frames:v", "1"])
            .arg(&still);
        common::run(c);
    }
    let dir = common::out_dir("vignette");
    let output = OutputSpec::new(Aspect::Landscape16x9, 360, 30).expect("360p");
    let hold = Shot::new(
        ShotKind::Hold,
        &[key(0.0, 1.0, 0.5, 0.5), key(1.0, 1.0, 0.5, 0.5)],
        0.0,
    );
    let (video, _) = render(&dir, recap(hold), None, still, output, "segment", 0.5);
    let middle_row = common::row_luma(&video, 640, 180)[0].clone();
    let top_row = common::row_luma(&video, 640, 2)[0].clone();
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
