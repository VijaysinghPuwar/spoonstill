//! Word-timed subtitles, read back off the rendered segment (D-220).
//!
//! The scene renderer writes every moment of a scene's captions into one small
//! video that says which frame each is up from (D-250). These tests read the
//! finished segment frame by frame and check what a viewer would: nothing
//! before the first word, the lit word moving left to right on the exact frame
//! each word starts, a cue popping in smaller, and nothing after the last cue.

mod common;

use std::path::Path;

use spoonstill_core::captions::{Placement, SpokenWord, SubtitleSpec, SubtitleTheme};
use spoonstill_core::motion::{Anchor, MotionKind, MotionSpec};
use spoonstill_core::{Aspect, OutputSpec};
use spoonstill_media::caption;
use spoonstill_media::command::FfmpegCommand;
use spoonstill_media::scene::{Cancel, SceneRequest, render_scene};

const NARRATION: f64 = 3.0;

fn output() -> OutputSpec {
    OutputSpec::new(Aspect::Landscape16x9, 360, 30).expect("360p")
}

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
    let spec = spoken(&WORDS, NARRATION, SubtitleTheme::Karaoke);
    assert_eq!(spec.cues.len(), 2, "{:?}", spec.cues);
    spec
}

/// `words` in `theme`, each heard from its own start until the next one's.
fn spoken(words: &[(&str, f64)], narration: f64, theme: SubtitleTheme) -> SubtitleSpec {
    let heard: Vec<SpokenWord> = words
        .iter()
        .enumerate()
        .map(|(index, (text, start))| SpokenWord {
            text: (*text).to_owned(),
            start: *start,
            end: words.get(index + 1).map_or(start + 0.30, |next| next.1),
        })
        .collect();
    let text: Vec<&str> = words.iter().map(|w| w.0).collect();
    let timed = caption::cut(
        &text.join(" "),
        narration,
        theme,
        output(),
        Some(&heard),
        None,
    );
    SubtitleSpec {
        theme,
        placement: Placement::Bottom,
        lift: 0.0,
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
        output(),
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

    // The captions' own file is the run's, and goes with it.
    let left: Vec<String> = std::fs::read_dir(&dir)
        .expect("the output folder")
        .filter_map(|entry| {
            entry
                .ok()
                .map(|e| e.file_name().to_string_lossy().into_owned())
        })
        .collect();
    assert_eq!(left, ["segment.mp4"], "left behind");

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

/// Where the lit word of a drawn caption is: the middle of its yellow, across
/// the frame.
fn lit_in(image: &caption::WordsImage) -> f64 {
    let (mut sum, mut count) = (0.0, 0.0);
    let wide = image.canvas.width() as usize;
    for (at, pixel) in image.canvas.bytes().chunks(4).enumerate() {
        if pixel[3] > 250 && pixel[0] > 190 && pixel[1] > 150 && pixel[2] < 90 {
            sum += (at % wide) as f64 + image.x as f64;
            count += 1.0;
        }
    }
    sum / count
}

/// D-250. **However many times its captions change, a scene renders, and its
/// last word lights on its own frame.**
///
/// Each change was a term of one FFmpeg expression, and FFmpeg refuses a sum
/// of a hundred: a scene of nine seconds in a look that brings its words in one
/// by one was *"Cannot allocate memory"*, on every computer, and a scene of
/// thirty in any look that lights them.
#[test]
fn a_scene_of_many_words_lights_the_last_of_them_on_its_frame() {
    const COUNT: usize = 46;
    let words: Vec<(&str, f64)> = ["one", "two", "three", "four", "five", "six", "seven."]
        .into_iter()
        .cycle()
        .take(COUNT)
        .enumerate()
        .map(|(index, word)| (word, 0.5 + 0.3 * index as f64))
        .collect();
    let narration = 0.5 + 0.3 * COUNT as f64 + 0.5;
    let dir = common::out_dir("karaoke-many");
    for theme in [SubtitleTheme::Karaoke, SubtitleTheme::Reveal] {
        let spec = spoken(&words, narration, theme);
        let out = dir.join(format!("{}.mp4", theme.as_str()));
        let mut request = SceneRequest::new(
            common::boxed_still(1600, 900, 400, 300),
            common::narration(narration),
            out.clone(),
            output(),
        );
        request.encode.preset = "veryfast".to_string();
        request.subtitles = Some(spec.clone());
        request.motion = Some(MotionSpec::new(MotionKind::ZoomIn, 0.1, Anchor::Center));
        render_scene(
            &common::tools(),
            &request,
            &Cancel::new(),
            &spoonstill_core::diagnostics::Noop,
            &mut |_| {},
        )
        .unwrap_or_else(|e| panic!("{theme:?}: {e}"));

        let seen = frames(&out);
        // Where its word is drawn at a frame: asked at the middle of it, clear
        // of what rounds to either side.
        let drawn_at = |frame: usize| {
            let drawn = caption::shown_at(&spec, (frame as f64 + 0.5) / 30.0, output());
            lit_in(&drawn.expect("a word is being said"))
        };
        for (index, (word, start)) in words.iter().enumerate() {
            // Its own frame, and the last one before the next word's.
            let first = (start * 30.0).round() as usize;
            for frame in [first, first + 8] {
                let (own, wanted) = (seen[frame], drawn_at(frame));
                assert!(own.yellow > 20, "{theme:?}, frame {frame}: {own:?}");
                assert!(
                    (own.yellow_x - wanted).abs() < 6.0,
                    "{theme:?}, word {index} ({word}), frame {frame}: lit at {:.1}, not {wanted:.1}",
                    own.yellow_x
                );
            }
            // Which is telling, because the word before it is further off.
            let moved = (drawn_at(first) - drawn_at(first - usize::from(index > 0))).abs();
            assert!(
                index == 0 || moved > 12.0,
                "{theme:?}, word {index}: {moved:.1}"
            );
        }
    }
}

/// The caption as one frame of a segment holds it: the columns and rows its
/// letters reach, and the middle of the ones that are lit.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Phrase {
    across: (usize, usize),
    down: (usize, usize),
    lit: Option<f64>,
}

/// The phrase on every frame of a 720p segment's lower part, which is black
/// where there is no caption. A letter is anything bright, and a lit one is
/// warm with it.
fn phrases(segment: &Path) -> Vec<Option<Phrase>> {
    const ACROSS: usize = 1280;
    const ROWS: usize = 196;
    let raw = segment.with_extension("phrase.rgb");
    let mut command = FfmpegCommand::new(common::tools().ffmpeg());
    command
        .args(["-hide_banner", "-v", "error", "-y"])
        .input(segment)
        .arg("-vf")
        .arg(format!("crop={ACROSS}:{ROWS}:0:524"))
        .args(["-f", "rawvideo", "-pix_fmt", "rgb24"])
        .arg(&raw);
    common::run(command);
    let bytes = std::fs::read(&raw).expect("the frames");
    let one = |frame: &[u8]| {
        let (mut left, mut right, mut top, mut bottom) = (usize::MAX, 0, usize::MAX, 0);
        let (mut lit, mut across) = (0_usize, 0_usize);
        for (at, pixel) in frame.chunks(3).enumerate() {
            if pixel[0] < 170 {
                continue;
            }
            let (x, y) = (at % ACROSS, at / ACROSS);
            (left, right) = (left.min(x), right.max(x));
            (top, bottom) = (top.min(y), bottom.max(y));
            if pixel[0].saturating_sub(pixel[2]) > 70 {
                lit += 1;
                across += x;
            }
        }
        (left != usize::MAX).then(|| Phrase {
            across: (left, right),
            down: (top, bottom),
            // A handful of warm pixels is what the colour of a video does at a
            // letter's edge, not a word.
            lit: (lit > 40).then(|| across as f64 / lit as f64),
        })
    };
    bytes.chunks(ACROSS * ROWS * 3).map(one).collect()
}

/// D-248. The two looks for a whole episode, off real frames: the phrase is
/// there before it is said and all of it at once, no letter of it moves while
/// it is up, and in `follow` the word being said changes colour on the frame
/// it is said — while `episode` lights nothing at all.
#[test]
fn a_phrase_is_whole_and_still_while_each_word_is_said() {
    let dir = common::out_dir("phrase-frames");
    let output = OutputSpec::new(Aspect::Landscape16x9, 720, 30).expect("720p");
    let text = WORDS.map(|(word, _)| word).join(" ");
    let heard: Vec<SpokenWord> = WORDS
        .iter()
        .enumerate()
        .map(|(index, (word, start))| SpokenWord {
            text: (*word).to_owned(),
            start: *start,
            end: WORDS.get(index + 1).map_or(start + 0.30, |next| next.1),
        })
        .collect();
    for theme in [SubtitleTheme::Follow, SubtitleTheme::Episode] {
        let timed = caption::cut(&text, NARRATION, theme, output, Some(&heard), None);
        assert_eq!(timed.cues.len(), 1, "{:?}", timed.cues);
        let first = (timed.cues[0].start * 30.0).ceil() as usize;
        assert!(first < 15, "it is up before it is said: {first}");

        let out = dir.join(format!("{}.mp4", theme.as_str()));
        let mut request = SceneRequest::new(
            common::boxed_still(1600, 900, 400, 300),
            common::narration(NARRATION),
            out.clone(),
            output,
        );
        request.encode.preset = "veryfast".to_string();
        request.motion = Some(MotionSpec::new(MotionKind::ZoomIn, 0.1, Anchor::Center));
        request.subtitles = Some(SubtitleSpec {
            theme,
            placement: Placement::Bottom,
            lift: 0.0,
            cues: timed.cues,
        });
        render_scene(
            &common::tools(),
            &request,
            &Cancel::new(),
            &spoonstill_core::diagnostics::Noop,
            &mut |_| {},
        )
        .unwrap_or_else(|e| panic!("{e}"));

        let seen = phrases(&out);
        assert_eq!(seen.len(), 90);
        assert!(seen[..first].iter().all(Option::is_none), "{theme:?}");
        let whole = seen[first].expect("the phrase");
        let last = seen.iter().rposition(Option::is_some).expect("a phrase");
        assert!(last >= 85, "{theme:?} is gone by frame {last}");
        for (frame, now) in seen.iter().enumerate().take(last + 1).skip(first) {
            let now = now.unwrap_or_else(|| panic!("{theme:?} is not up on frame {frame}"));
            for (was, is) in [
                (whole.across.0, now.across.0),
                (whole.across.1, now.across.1),
                (whole.down.0, now.down.0),
                (whole.down.1, now.down.1),
            ] {
                // One pixel is the encoder's, at the soft edge of a letter.
                assert!(
                    was.abs_diff(is) <= 1,
                    "{theme:?} frame {frame}: {now:?} was {whole:?}"
                );
            }
            // The word said on this frame, by the frame it starts on, and
            // whether that is the one that is lit.
            let starts = |(_, start): &(&str, f64)| (start * 30.0).round() as usize;
            let said = WORDS.iter().rposition(|word| starts(word) <= frame);
            match (theme, said) {
                (SubtitleTheme::Follow, Some(word)) => {
                    let at = now
                        .lit
                        .unwrap_or_else(|| panic!("no word lit on frame {frame}"));
                    let before = seen[frame - 1].and_then(|phrase| phrase.lit);
                    let began = starts(&WORDS[word]) == frame;
                    match before {
                        Some(before) if began => {
                            assert!(at > before + 15.0, "frame {frame}: {before} to {at}");
                        }
                        Some(before) => {
                            assert!((at - before).abs() < 3.0, "frame {frame}: {before} to {at}");
                        }
                        None => assert!(began, "frame {frame} is the first with a lit word"),
                    }
                }
                _ => assert_eq!(now.lit, None, "{theme:?} frame {frame}"),
            }
        }
    }
}
