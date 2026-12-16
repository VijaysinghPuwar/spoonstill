//! Word-timed subtitles, read back off the rendered segment (D-220).
//!
//! The scene renderer stacks every moment of a scene's karaoke captions into
//! one stream and moves each picture onto its frame with `setpts`. These tests
//! read the finished segment frame by frame and check what a viewer would:
//! nothing before the first word, the lit word moving left to right on the
//! exact frame each word starts, a cue popping in smaller, and nothing after
//! the last cue.

mod common;

use std::path::Path;

use spoonstill_core::captions::{Placement, SpokenWord, SubtitleSpec, SubtitleTheme, word_timed};
use spoonstill_core::motion::{Anchor, MotionKind, MotionSpec};
use spoonstill_core::{Aspect, OutputSpec};
use spoonstill_media::command::FfmpegCommand;
use spoonstill_media::scene::{Cancel, SceneRequest, render_scene};

const NARRATION: f64 = 3.0;

/// The band the caption sits in at 360p, below the still's white box.
const TOP: u32 = 262;
const ROWS: u32 = 98;
const WIDTH: u32 = 640;

/// "one two three | four five six." with each word's start, as a recognizer
/// would report them; the frame each lights on at 30 fps is in the comment.
const WORDS: [(&str, f64); 6] = [
    ("one", 0.50),   // frame 15
    ("two", 0.90),   // frame 27
    ("three", 1.30), // frame 39
    ("four", 1.70),  // frame 51, the second cue
    ("five", 2.10),  // frame 63
    ("six.", 2.40),  // frame 72; the cue ends at 2.40 + 0.30 + 0.15 = 2.85, frame 86
];

fn spec() -> SubtitleSpec {
    let heard: Vec<SpokenWord> = WORDS
        .iter()
        .enumerate()
        .map(|(index, (text, start))| SpokenWord {
            text: (*text).to_owned(),
            start: *start,
            end: WORDS.get(index + 1).map_or(start + 0.30, |next| next.1),
        })
        .collect();
    let text: Vec<&str> = WORDS.iter().map(|w| w.0).collect();
    let theme = SubtitleTheme::Karaoke;
    let timed = word_timed(
        &text.join(" "),
        NARRATION,
        &theme.highlight().expect("karaoke is word-timed"),
        Some(&heard),
        None,
    );
    assert_eq!(timed.cues.len(), 2, "{:?}", timed.cues);
    SubtitleSpec {
        theme,
        placement: Placement::Bottom,
        cues: timed.cues,
    }
}

/// What one frame of the caption band holds: how many pixels are the lit
/// yellow and how many the plain white, where each sits across the frame, and
/// how tall the drawn text is.
#[derive(Debug, Clone, Copy)]
struct Seen {
    yellow: u32,
    white: u32,
    yellow_x: f64,
    white_x: f64,
    rows: u32,
}

fn frames(segment: &Path) -> Vec<Seen> {
    let raw = segment.with_extension("band.rgb");
    let mut command = FfmpegCommand::new(common::tools().ffmpeg());
    command
        .args(["-hide_banner", "-v", "error", "-y"])
        .input(segment)
        .arg("-vf")
        .arg(format!("crop={WIDTH}:{ROWS}:0:{TOP}"))
        .args(["-f", "rawvideo", "-pix_fmt", "rgb24"])
        .arg(&raw);
    let finished = command
        .spawn()
        .expect("ffmpeg starts")
        .wait()
        .expect("ffmpeg runs");
    assert!(finished.status.success(), "{}", finished.stderr);
    let bytes = std::fs::read(&raw).expect("the frames");
    let size = (WIDTH * ROWS * 3) as usize;
    assert_eq!(bytes.len() % size, 0);
    bytes
        .chunks(size)
        .map(|frame| {
            let (mut yellow, mut white, mut yx, mut wx) = (0u32, 0u32, 0f64, 0f64);
            let (mut top, mut bottom) = (u32::MAX, 0u32);
            for (at, pixel) in frame.chunks(3).enumerate() {
                let (r, g, b) = (pixel[0], pixel[1], pixel[2]);
                let x = (at as u32 % WIDTH) as f64;
                let y = at as u32 / WIDTH;
                let is_yellow = r > 190 && g > 150 && b < 90;
                let is_white = r > 215 && g > 215 && b > 215;
                if is_yellow {
                    yellow += 1;
                    yx += x;
                }
                if is_white {
                    white += 1;
                    wx += x;
                }
                if is_yellow || is_white {
                    top = top.min(y);
                    bottom = bottom.max(y);
                }
            }
            Seen {
                yellow,
                white,
                yellow_x: if yellow > 0 {
                    yx / f64::from(yellow)
                } else {
                    f64::NAN
                },
                white_x: if white > 0 {
                    wx / f64::from(white)
                } else {
                    f64::NAN
                },
                rows: if bottom >= top && top != u32::MAX {
                    bottom - top + 1
                } else {
                    0
                },
            }
        })
        .collect()
}

#[test]
fn the_lit_word_moves_on_the_frame_each_word_starts() {
    let tools = common::tools();
    let dir = common::out_dir("karaoke-frames");
    let out = dir.join("segment.mp4");
    let mut request = SceneRequest::new(
        common::boxed_still(1600, 900, 400, 300),
        common::narration(NARRATION),
        out.clone(),
        OutputSpec::new(Aspect::Landscape16x9, 360, 30).expect("360p"),
    );
    request.encode.preset = "veryfast".to_string();
    request.subtitles = Some(spec());
    // The move is named, not left to the seed (D-229). The seed is made from
    // the still's bytes, and the still is a PNG the installed FFmpeg writes,
    // so each platform rolled its own move. Windows rolled one that by frame
    // 86 had carried the white box's lower edge into the band below it: three
    // rows at 1.1 times its width, counted as 528 white pixels of caption, on
    // every run since this test was written. A push of 0.1 anchored at the
    // top edge fails the same frame the same way here; one at the centre
    // leaves the box's edge at row 246, sixteen above the band.
    request.motion = Some(MotionSpec::new(MotionKind::ZoomIn, 0.1, Anchor::Center));
    render_scene(
        &tools,
        &request,
        &Cancel::new(),
        &spoonstill_core::diagnostics::Noop,
        &mut |_| {},
    )
    .unwrap_or_else(|e| panic!("{e}"));

    // The stream of pictures is the run's own and goes with it.
    let left: Vec<String> = std::fs::read_dir(&dir)
        .expect("the output folder")
        .filter_map(|entry| {
            entry
                .ok()
                .map(|e| e.file_name().to_string_lossy().into_owned())
        })
        .filter(|name| name.ends_with(".rgba"))
        .collect();
    assert!(left.is_empty(), "left behind: {left:?}");

    let seen = frames(&out);
    assert_eq!(seen.len(), 90);
    let lit = |frame: usize| {
        let s = seen[frame];
        assert!(s.yellow > 20, "frame {frame}: no lit word: {s:?}");
        s.yellow_x - s.white_x
    };

    // Nothing until the first word, and nothing after the last cue.
    for frame in (0..15).chain(86..90) {
        assert_eq!(
            seen[frame].yellow + seen[frame].white,
            0,
            "frame {frame}: {:?}",
            seen[frame]
        );
    }
    assert!(
        seen[85].white > 0,
        "frame 85 is still inside the second cue"
    );

    // "ONE" lit: left of the rest. On frame 27 exactly, "TWO": the middle,
    // so the lit word's centre is within a few pixels of the others'. On 39,
    // "THREE": right. The frame before each change still shows the last.
    for frame in [20, 26] {
        assert!(
            lit(frame) < -40.0,
            "frame {frame}: ONE should be lit, {:?}",
            seen[frame]
        );
    }
    for frame in [27, 38] {
        assert!(
            lit(frame).abs() < 40.0,
            "frame {frame}: TWO should be lit, {:?}",
            seen[frame]
        );
    }
    for frame in [39, 50] {
        assert!(
            lit(frame) > 40.0,
            "frame {frame}: THREE should be lit, {:?}",
            seen[frame]
        );
    }
    // The second cue: "FOUR" on 51, "FIVE" on 63, "SIX" on 72.
    assert!(lit(51) < -40.0, "{:?}", seen[51]);
    assert!(lit(62) < -40.0, "{:?}", seen[62]);
    assert!(lit(63).abs() < 40.0, "{:?}", seen[63]);
    assert!(lit(72) > 40.0, "{:?}", seen[72]);

    // Each cue pops in: its first frame is drawn smaller than it settles.
    for first in [15, 51] {
        let (opening, settled) = (seen[first].rows, seen[first + 6].rows);
        assert!(
            f64::from(opening) < 0.9 * f64::from(settled),
            "frame {first} is {opening} rows tall and frame {} {settled}",
            first + 6
        );
    }
}
