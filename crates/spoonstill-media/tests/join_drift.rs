//! D-206, against the files FFmpeg really writes.
//!
//! An MP4 states a track's length in its edit list, in the *movie* timescale,
//! and FFmpeg's default for that is 1000. A 119-frame segment at 30 fps is
//! 3.966667 s and was declared 3.966 s. The concat demuxer starts each file at
//! the previous one's declared end, so every such join lost 0.67 ms: an
//! 800-scene film came out 38 ms short — every frame present, `nb_frames`
//! exact — and the film's own assertion refused it, four renders running.
//!
//! Two halves, because the defect has two: segments rendered now must declare
//! their real length, and segments cached *before* the fix — which keep their
//! cache key, so that 800 4K scenes are not re-encoded — must still join to a
//! film of exactly the right length.
//!
//! And the sound (D-251), which drifted for another reason: whole packets of
//! it that are not in the film, at every join.

mod common;

use std::path::{Path, PathBuf};
use std::time::Duration;

use spoonstill_core::diagnostics::Noop;
use spoonstill_core::{Aspect, OutputSpec};
use spoonstill_media::concat::{Expectation, concat, reads_through};
use spoonstill_media::scene::{Cancel, SceneRequest, render_scene};
use spoonstill_media::sound::{Part, Sound, track};
use spoonstill_media::{FfmpegCommand, SegmentProfile, probe};

/// 119 frames: the length the author's own film had 52 of.
const FRAMES: u32 = 119;
const FPS: u32 = 30;

fn output() -> OutputSpec {
    OutputSpec::new(Aspect::Landscape16x9, 360, FPS).unwrap()
}

fn render(dir: &Path) -> PathBuf {
    let (out, frames) = segment(dir, &common::narration(3.966));
    assert_eq!(frames, FRAMES, "the fixture must be the 119-frame case");
    out
}

/// One scene of `narration`, and how many frames it came to.
fn segment(dir: &Path, narration: &Path) -> (PathBuf, u32) {
    let out = dir.join("seg-0001-aaaaaaaaaaaaaaaa.mp4");
    let mut request = SceneRequest::new(
        common::still(1376, 768),
        narration.to_path_buf(),
        out.clone(),
        output(),
    );
    request.encode.preset = "veryfast".to_string();
    let rendered = render_scene(
        &common::tools(),
        &request,
        &Cancel::new(),
        &Noop,
        &mut |_| {},
    )
    .expect("render the segment");
    (out, rendered.frames)
}

/// `count` copies of a scene, as a film's folder holds them.
fn copies(dir: &Path, segment: &Path, count: usize) -> Vec<PathBuf> {
    let joined = dir.join("segments");
    std::fs::create_dir_all(&joined).unwrap();
    (0..count)
        .map(|i| {
            let path = joined.join(format!("seg-{i:04}-aaaaaaaaaaaaaaaa.mp4"));
            std::fs::copy(segment, &path).unwrap();
            path
        })
        .collect()
}

/// The sound of a film that says one narration `count` times.
fn sound(dir: &Path, narration: &Path, frames: u32, count: usize) -> Sound {
    let part = Part {
        narration: narration.to_path_buf(),
        frames,
    };
    track(
        &common::tools(),
        &vec![part; count],
        FPS,
        &dir.join("track.aac"),
        &Cancel::new(),
        &Noop,
    )
    .expect("the film's sound")
}

/// The video track's declared length, in its own 1/90000 ticks.
fn declared_ticks(path: &Path) -> u64 {
    let probed = probe(&common::tools(), path, Duration::from_secs(60)).unwrap();
    let video = probed.video().expect("a video stream");
    (video.duration.expect("a declared duration") * 90_000.0).round() as u64
}

#[test]
fn a_rendered_segment_declares_its_real_length() {
    let dir = common::out_dir("join_drift_declared");
    let segment = render(&dir);
    assert_eq!(
        declared_ticks(&segment),
        u64::from(FRAMES) * 3_000,
        "a {FRAMES}-frame segment must declare {FRAMES} frames, not a millisecond-rounded length"
    );
}

/// D-252. A segment with a hole in its picture and a whole header is what the
/// reuse check cannot see and a join stops at. Asked of the segment itself, it
/// is told from a good one, and a run that was stopped is told from both.
#[test]
fn a_segment_with_a_hole_in_it_is_told_from_a_good_one() {
    let dir = common::out_dir("reads_through");
    let good = render(&dir);
    let holed = dir.join("seg-0002-aaaaaaaaaaaaaaaa.mp4");
    let mut bytes = std::fs::read(&good).unwrap();
    let third = bytes.len() / 3;
    bytes[third..2 * third].fill(0);
    std::fs::write(&holed, &bytes).unwrap();

    let declared = |path: &Path| {
        let probed = probe(&common::tools(), path, Duration::from_secs(60)).unwrap();
        let frames = probed.video().and_then(|video| video.nb_frames);
        let matches = spoonstill_media::assert_matches_profile(
            &SegmentProfile::for_output(output()),
            &probed,
        );
        (frames, matches.is_ok())
    };
    assert_eq!(declared(&good), (Some(u64::from(FRAMES)), true));
    assert_eq!(declared(&holed), declared(&good), "the header says nothing");

    let (tools, cancel) = (common::tools(), Cancel::new());
    assert!(reads_through(&tools, &good, &cancel).unwrap());
    assert!(!reads_through(&tools, &holed, &cancel).unwrap());
    cancel.request();
    assert!(reads_through(&tools, &holed, &cancel).is_err());
}

#[test]
fn segments_cached_before_the_fix_join_to_the_exact_length() {
    let dir = common::out_dir("join_drift_legacy");
    let fresh = render(&dir);

    // A segment as builds before D-206 wrote 52 of the author's 800: the same
    // packets, with both edit lists 60 ticks (0.67 ms) short of them. Both,
    // because the demuxer advances by the *longer* track — rounding only the
    // video left the audio's real end in charge, and the join did not drift. Written
    // by patching the edit list rather than by re-encoding, because whether
    // FFmpeg rounds a given segment down depends on the whole filter chain —
    // a plain encode of this length rounds up, and a fixture that only
    // sometimes holds the hazard is the trap ffmpeg-findings §8b records.
    let legacy = dir.join("legacy.mp4");
    let mut bytes = std::fs::read(&fresh).unwrap();
    shorten_edit_lists(&mut bytes, 60);
    std::fs::write(&legacy, &bytes).unwrap();
    assert_eq!(
        declared_ticks(&legacy),
        u64::from(FRAMES) * 3_000 - 60,
        "the fixture must declare the defect's own length"
    );
    let file = probe(&common::tools(), &legacy, Duration::from_secs(60))
        .unwrap()
        .format_duration
        .unwrap();
    assert!(
        (file - 3.966).abs() < 1e-6,
        "the file as a whole must declare 3.966 s, which is what the demuxer reads; it declares {file}"
    );

    // Sixty joins lose 40 ms without the fix — more than the one frame the
    // film is allowed — so this fails against the old list.
    const COUNT: usize = 60;
    let segments = copies(&dir, &legacy, COUNT);
    let segment_frames = vec![u64::from(FRAMES); COUNT];
    let frames: u64 = segment_frames.iter().sum();
    let expected = frames as f64 / f64::from(FPS);

    let film = concat(
        &common::tools(),
        &segments,
        &sound(&dir, &common::narration(3.966), FRAMES, COUNT),
        &dir.join("film.mp4"),
        &Expectation {
            profile: &SegmentProfile::for_output(output()),
            frames,
            segment_frames: &segment_frames,
            duration: expected,
            fps: FPS,
        },
        &Cancel::new(),
        &Noop,
    )
    .expect("sixty legacy segments join into a film of the right length");

    let video = film.probe.video().unwrap();
    let actual = video.duration.unwrap();
    assert!(
        (actual - expected).abs() < 0.001,
        "the film is {actual} s against {expected} s: the joins drifted"
    );
}

/// Sixty scenes of 2.02 s, each with a beep a quarter of a second in, and the
/// beeps found by counting samples: what Chrome hears, and any program that
/// takes the sound out of the film.
///
/// The scenes' own sound, joined packet by packet, had the last beep 2.1 s
/// late (D-251).
#[test]
fn sixty_beeps_are_heard_on_their_own_scenes() {
    const COUNT: usize = 60;
    const BEEP: usize = 12_000;
    let dir = common::out_dir("join_drift_sound");
    let narration = dir.join("beep.wav");
    std::fs::write(&narration, beep(96_960, BEEP)).unwrap();
    let (scene, frames) = segment(&dir, &narration);
    assert_eq!(frames, 61, "2.02 s is sixty frames and part of another");

    // The hazard itself: as packets, a scene's own sound is longer than the
    // scene.
    let own = probe(&common::tools(), &scene, Duration::from_secs(60)).unwrap();
    let packets = own.audio().and_then(|audio| audio.nb_frames).unwrap();
    assert!(packets * 1024 > u64::from(frames) * 1_600 + 1024);

    let segments = copies(&dir, &scene, COUNT);
    let segment_frames = vec![u64::from(frames); COUNT];
    let total = u64::from(frames) * COUNT as u64;
    let film = concat(
        &common::tools(),
        &segments,
        &sound(&dir, &narration, frames, COUNT),
        &dir.join("film.mp4"),
        &Expectation {
            profile: &SegmentProfile::for_output(output()),
            frames: total,
            segment_frames: &segment_frames,
            duration: total as f64 / f64::from(FPS),
            fps: FPS,
        },
        &Cancel::new(),
        &Noop,
    )
    .expect("sixty scenes join");

    let mut decode = FfmpegCommand::new(common::tools().ffmpeg());
    decode
        .args(["-v", "error"])
        .input(&film.path)
        .args(["-map", "0:a", "-ac", "1", "-f", "s16le", "pipe:1"]);
    let heard: Vec<i16> = answer(&decode)
        .chunks_exact(2)
        .map(|sample| i16::from_le_bytes([sample[0], sample[1]]))
        .collect();
    let mut beeps: Vec<usize> = Vec::new();
    for (at, sample) in heard.iter().enumerate() {
        if sample.unsigned_abs() > 6_000 && beeps.last().is_none_or(|last| at > last + 24_000) {
            beeps.push(at);
        }
    }
    assert_eq!(beeps.len(), COUNT);
    // The sound begins with one packet of silence, and the picture 1024
    // samples in, so that the two are together.
    let mut ask = FfmpegCommand::new(common::tools().ffprobe());
    ask.args(["-v", "error", "-select_streams", "v:0"])
        .args(["-show_entries", "stream=start_time", "-of", "csv=p=0"])
        .input(&film.path);
    // Its line ends as the system's lines do.
    assert_eq!(answer(&ask).trim_ascii_end(), b"0.021333");
    for (scene, at) in beeps.iter().enumerate() {
        let due = 1024 + scene * frames as usize * 1_600 + BEEP;
        assert!(
            at.abs_diff(due) < 48,
            "scene {}: its beep is {} ms from where its picture has it",
            scene + 1,
            (*at as f64 - due as f64) / 48.0
        );
    }
}

/// D-251. An encoder that has stopped reading is stopped all the same.
///
/// The bound is what it takes to look at the flag, many times over; while the
/// sound was written to it first, Stop waited for as long as it liked. Unix,
/// because the stand-in is a script: Windows goes the same way through
/// `wait_until_cancellable_with`, whose own tests run there.
#[cfg(unix)]
#[test]
fn stop_does_not_wait_for_an_encoder_that_reads_nothing() {
    use std::os::unix::fs::PermissionsExt;

    let dir = common::out_dir("join_drift_deaf");
    let (deaf, started) = (dir.join("ffmpeg"), dir.join("started"));
    let script = format!("#!/bin/sh\n: >'{}'\nexec sleep 30\n", started.display());
    std::fs::write(&deaf, script).unwrap();
    std::fs::set_permissions(&deaf, std::fs::Permissions::from_mode(0o755)).unwrap();
    // Four seconds: more than a pipe holds, so writing it all has to wait.
    let narration = dir.join("beep.wav");
    std::fs::write(&narration, beep(192_000, 0)).unwrap();
    let parts = [Part {
        narration,
        frames: 120,
    }];

    let tools = spoonstill_media::Tools::at(&deaf, &deaf);
    let (cancel, dest) = (Cancel::new(), dir.join("film.aac"));
    let (waited, outcome) = std::thread::scope(|scope| {
        let run = scope.spawn(|| track(&tools, &parts, FPS, &dest, &cancel, &Noop));
        while !started.exists() && !run.is_finished() {
            std::thread::sleep(Duration::from_millis(5));
        }
        std::thread::sleep(Duration::from_millis(200));
        let asked = std::time::Instant::now();
        cancel.request();
        let outcome = run.join().expect("it came back");
        (asked.elapsed(), outcome)
    });
    assert!(outcome.is_err_and(|error| error.was_stopped()));
    assert!(waited < Duration::from_secs(10), "Stop took {waited:?}");
    assert!(!dest.exists());
}

/// What a command writes to its stdout.
fn answer(command: &FfmpegCommand) -> Vec<u8> {
    let finished = command.spawn().unwrap().wait().unwrap();
    finished.ok().unwrap().stdout
}

/// A recording of `samples` samples, silent but for 40 ms of tone at `from`.
fn beep(samples: usize, from: usize) -> Vec<u8> {
    let size = u32::try_from(samples * 4).unwrap();
    let mut file = Vec::from(*b"RIFF");
    file.extend((size + 36).to_le_bytes());
    file.extend(b"WAVEfmt \x10\0\0\0\x01\0\x02\0");
    file.extend(48_000u32.to_le_bytes());
    file.extend(192_000u32.to_le_bytes());
    file.extend(b"\x04\0\x10\0data");
    file.extend(size.to_le_bytes());
    for at in 0..samples {
        let turn = at.saturating_sub(from) as f64 / 48.0 * std::f64::consts::TAU;
        let level = if (from..from + 1_920).contains(&at) {
            (turn.cos() * 20_000.0) as i16
        } else {
            0
        };
        file.extend([level.to_le_bytes(), level.to_le_bytes()].concat());
    }
    file
}

/// Take `ticks` off every track's edit list. The fix writes the movie
/// timescale as 90 000, so a tick here is the video's own tick. Only the
/// version-0 single-entry form FFmpeg emits is understood; anything else fails
/// the test rather than patching blind.
fn shorten_edit_lists(bytes: &mut [u8], ticks: u32) {
    let mut found = 0;
    let mut from = 0;
    while let Some(offset) = bytes[from..].windows(4).position(|w| w == b"elst") {
        let at = from + offset;
        assert_eq!(bytes[at + 4], 0, "a version-0 edit list");
        let entries = u32::from_be_bytes(bytes[at + 8..at + 12].try_into().unwrap());
        assert_eq!(entries, 1, "a single edit");
        let field = at + 12..at + 16;
        let duration = u32::from_be_bytes(bytes[field.clone()].try_into().unwrap());
        bytes[field].copy_from_slice(&(duration - ticks).to_be_bytes());
        found += 1;
        from = at + 16;
    }
    assert_eq!(
        found, 2,
        "one edit list for the video and one for the audio"
    );
}
