//! A page of a comic, from the picture to the frames of the segment (D-255):
//! its panels are found, gone to in the order it is read in, and the one that is
//! being told is the only one with its light on. In both directions.

mod common;

use std::path::{Path, PathBuf};

use spoonstill_core::direct::{Scene, direct};
use spoonstill_core::look::SceneEnergy;
use spoonstill_core::shot::{Shot, ShotKind};
use spoonstill_core::{
    Anchor, Artwork, Aspect, Camera, Fit, MotionKind, MotionSpec, OutputSpec, SourceGeometry,
};
use spoonstill_media::command::FfmpegCommand;
use spoonstill_media::lettering;
use spoonstill_media::scene::{Cancel, SceneRequest, render_scene};

const SIDE: u32 = 900;
/// The panels of the page: a tall one, and two over one another beside it, each
/// a colour of its own. `x`, `y`, how wide and how high in pixels.
const PANELS: [(&str, [u32; 4]); 3] = [
    ("0xA05050", [0, 0, 446, 900]),
    ("0x3C8C3C", [454, 0, 446, 446]),
    ("0x5064B4", [454, 454, 446, 446]),
];

/// The page, or the page as it is in a mirror.
fn page(dir: &Path, mirrored: bool) -> PathBuf {
    let path = dir.join(if mirrored { "manga.png" } else { "manhwa.png" });
    let mut c = FfmpegCommand::new(common::tools().ffmpeg());
    let boxes: Vec<String> = PANELS
        .iter()
        .map(|(colour, [x, y, w, h])| format!("drawbox={x}:{y}:{w}:{h}:{colour}:fill"))
        .collect();
    let mirror = if mirrored { ",hflip" } else { "" };
    c.args(["-hide_banner", "-loglevel", "error", "-y", "-f", "lavfi"])
        .arg("-i")
        .arg(format!(
            "color=white:s={SIDE}x{SIDE},format=rgb24,{}{mirror}",
            boxes.join(",")
        ))
        .args(["-frames:v", "1"])
        .arg(&path);
    common::run(c);
    path
}

/// The frames of a film, as planes of `yuv444p`.
fn frames(film: &Path, output: OutputSpec) -> Vec<Vec<u8>> {
    let raw = film.with_extension("yuv");
    let mut c = FfmpegCommand::new(common::tools().ffmpeg());
    c.args(["-hide_banner", "-loglevel", "error", "-y"])
        .input(film)
        .args(["-vf", "format=yuv444p", "-f", "rawvideo"])
        .arg(&raw);
    common::run(c);
    let all = std::fs::read(&raw).expect("the decoded frames");
    let _ = std::fs::remove_file(&raw);
    let size = (output.width() * output.height() * 3) as usize;
    all.chunks_exact(size).map(<[u8]>::to_vec).collect()
}

/// What a colour's two chroma planes are off grey, in BT.709.
fn tint(colour: &str) -> (f64, f64) {
    let level = |at: usize| {
        f64::from(u8::from_str_radix(&colour[at..at + 2], 16).expect("a colour")) / 255.0
    };
    let (r, g, b) = (level(2), level(4), level(6));
    let y = 0.2126 * r + 0.7152 * g + 0.0722 * b;
    (224.0 * (b - y) / 1.8556, 224.0 * (r - y) / 1.5748)
}

/// How many of a frame's pixels are `colour` with its light on. By its tint: a
/// panel's light and the vignette take from that as they do from its brightness,
/// a fifth in the corners and more than half of a panel that is not lit.
fn many(frame: &[u8], colour: &str) -> usize {
    let (u, v) = tint(colour);
    let long = u.hypot(v);
    let pixels = frame.len() / 3;
    (0..pixels)
        .filter(|at| {
            let of = |plane: usize| f64::from(frame[plane * pixels + at]) - 128.0;
            let (a, b) = (of(1), of(2));
            (a * u + b * v) / (long * long) > 0.65 && (a * v - b * u).abs() / long < 10.0
        })
        .count()
}

const SECONDS: f64 = 9.0;
/// Three sentences, one for each panel.
const TOLD: &str = "She put the lamp down and shut the door behind her. The rain went on for the \
                    whole of the night. Below, the boats knocked against each other.";

/// The page as the director has it in a film of `output`, with its panels.
fn planned(picture: &Path, artwork: Artwork, output: OutputSpec) -> (Shot, Vec<Vec<(f64, f64)>>) {
    let square = SourceGeometry::new(SIDE, SIDE, 1, 1).expect("a real size");
    let seen = lettering::read(&common::tools(), picture, square, &Cancel::new());
    let seen = seen.expect("a look at it");
    let reading = (artwork.reads(&seen.page, seen.sure)).expect("a page, and a certain one");
    let parts: Vec<Vec<_>> = (seen.page.parts(reading).iter())
        .map(|panels| {
            let place = |at| square.on_frame(&output, Fit::Blur, at);
            panels.iter().map(|panel| panel.moved(place)).collect()
        })
        .collect();
    let areas = |panels: &Vec<spoonstill_core::panels::Panel>| {
        panels
            .iter()
            .map(|panel| panel.on_the_canvas().expect("on it"))
            .collect()
    };
    let shot = direct(&[Scene {
        text: TOLD,
        seconds: SECONDS,
        energy: SceneEnergy::Normal,
        heads: vec![],
        bubble: None,
        words: vec![],
        points: [(0.5, 0.5), (0.5, 0.5)],
        panel: square.panel(&output, Fit::Blur),
        to_read: false,
        stacked: false,
        page: parts.iter().map(areas).collect(),
        insets: vec![],
        aside: None,
        blow: false,
        most: 2.0,
        lives: false,
        seed: 4,
    }])[0];
    let panels = (parts.iter())
        .find(|panels| panels.len() == shot.parts())
        .expect("the panels it goes to");
    (
        shot,
        panels.iter().map(|panel| panel.corners.clone()).collect(),
    )
}

#[test]
fn the_panel_that_is_told_is_the_one_that_is_lit() {
    let dir = common::out_dir("page-lit");
    let wide = OutputSpec::new(Aspect::Landscape16x9, 360, 30).expect("360p");
    let tall = OutputSpec::new(Aspect::Portrait9x16, 360, 30).expect("360p");
    // Mirrored and read the other way, it is the same page: its tall panel
    // comes first. Read the wrong way it comes last.
    for (name, mirrored, artwork, output, order) in [
        ("auto", false, Artwork::Auto, wide, [0, 1, 2]),
        ("manhwa", false, Artwork::Manhwa, tall, [0, 1, 2]),
        ("manga", true, Artwork::Manga, wide, [0, 1, 2]),
        ("mirrored", true, Artwork::Auto, wide, [1, 2, 0]),
    ] {
        let picture = page(&dir, mirrored);
        let (shot, panels) = planned(&picture, artwork, output);
        assert_eq!((shot.kind, shot.parts()), (ShotKind::Page, 3), "{name}");
        let out = dir.join(format!("{name}.mp4"));
        let narration = common::narration(SECONDS);
        let mut request = SceneRequest::new(picture, narration, out.clone(), output);
        request.encode.preset = "veryfast".to_string();
        request.fit = Fit::Blur;
        request.panels = panels;
        request.motion = Some(MotionSpec {
            shot: Some(shot),
            ..MotionSpec::new(MotionKind::ZoomIn, 0.1, Anchor::Center).with_camera(Camera::Recap)
        });
        render_scene(
            &common::tools(),
            &request,
            &Cancel::new(),
            &spoonstill_core::diagnostics::Noop,
            &mut |_| {},
        )
        .unwrap_or_else(|e| panic!("{name}: {e}"));

        let shot = shot.lasting(SECONDS);
        let mut told = Vec::new();
        for (at, frame) in frames(&out, output).iter().enumerate().step_by(6) {
            #[allow(clippy::cast_precision_loss)]
            let t = at as f64 / 30.0;
            let light = shot.light(t);
            if light.share < 1.0 {
                continue;
            }
            let lit = PANELS.map(|(colour, _)| many(frame, colour));
            let Some(look) = light.to.checked_sub(1) else {
                assert!(
                    lit.iter().all(|pixels| *pixels > 3000),
                    "{name} {t}: all of it"
                );
                continue;
            };
            let now = order[look];
            if told.last() != Some(&now) {
                told.push(now);
            }
            // All of the one that is told is on the screen, at whatever size
            // it is shown, and no other has its light.
            let [_, _, w, h] = PANELS[now].1;
            let short = f64::from(output.width().min(output.height()));
            let size = short / f64::from(SIDE) * shot.at(t).zoom();
            let whole = f64::from(w * h) * size * size;
            #[allow(clippy::cast_precision_loss)]
            let shown = lit[now] as f64 / whole;
            // The light is on it before the camera has come all the way.
            let (here, soon) = (shot.at(t), shot.at(t + 0.2));
            let coming = (here.x - soon.x).hypot(here.y - soon.y) > 0.01;
            let least = if coming { 0.4 } else { 0.9 };
            assert!(
                (least..1.03).contains(&shown),
                "{name} {t}: {shown} of {now}"
            );
            for other in (0..3).filter(|other| *other != now) {
                assert_eq!(lit[other], 0, "{name} {t}: {other} while {now} is told");
            }
        }
        assert_eq!(told, order, "{name}");
    }
}
