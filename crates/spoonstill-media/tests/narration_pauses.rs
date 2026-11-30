//! D-214, against the artifact FFmpeg really writes.
//!
//! `levels` reads a normalized narration without a decoder, on the strength of
//! one claim about somebody else's program: that what `normalize` leaves in
//! the cache is 16-bit PCM whose `data` chunk can be walked to. The unit tests
//! beside it state that over bytes they built themselves. Here a narration
//! with a pause in a known place goes through the real normalization — the
//! loudness measurement, the gain, the resample to 48 kHz stereo — and the
//! pause has to come out where it went in.
//!
//! It is also the only test that would notice the profile changing under it:
//! a normalization that started writing 24-bit, or float, is refused by
//! `levels` in a sentence, and this is where that sentence would be read.

mod common;

use std::path::{Path, PathBuf};

use spoonstill_core::diagnostics::Noop;
use spoonstill_core::speech::Speech;
use spoonstill_media::audio::{Shape, Trim, levels};
use spoonstill_media::{FfmpegCommand, normalize};

/// A stand-in narration: a tone for each spoken stretch and digital silence
/// for each pause, as an MP3 at the rate and width a voice service sends —
/// so the resample and the decoder's own padding are both in the path.
fn spoken(dir: &Path, parts: &[(f64, bool)]) -> PathBuf {
    let path = dir.join("spoken.mp3");
    let mut command = FfmpegCommand::new(common::tools().ffmpeg());
    command.args(["-hide_banner", "-loglevel", "error", "-y"]);
    for (seconds, speaking) in parts {
        let source = if *speaking {
            format!("sine=frequency=220:sample_rate=24000:duration={seconds}")
        } else {
            format!("anullsrc=r=24000:cl=mono:d={seconds}")
        };
        command.args(["-f", "lavfi", "-i"]).arg(source);
    }
    let inputs: String = (0..parts.len()).map(|i| format!("[{i}:a]")).collect();
    command
        .arg("-filter_complex")
        .arg(format!("{inputs}concat=n={}:v=0:a=1[a]", parts.len()))
        .args(["-map", "[a]", "-ac", "1", "-ar", "24000", "-b:a", "48k"])
        .arg(&path);
    command
        .spawn()
        .and_then(|child| child.wait_until(std::time::Duration::from_secs(60)))
        .and_then(spoonstill_media::Finished::ok)
        .expect("ffmpeg made the stand-in narration");
    path
}

/// The pause a narration was made with is the pause read out of what
/// normalization wrote — as supplied, and trimmed the way a spoken line is.
#[test]
fn a_pause_survives_normalization_and_is_found_where_it_was() {
    let dir = common::out_dir("narration-pauses");
    let tools = common::tools();
    // 0.3 s of lead-in, a second of "speech", half a second of nothing, a
    // second and a half of "speech", and 0.4 s of tail.
    let source = spoken(
        &dir,
        &[
            (0.3, false),
            (1.0, true),
            (0.5, false),
            (1.5, true),
            (0.4, false),
        ],
    );

    let supplied = normalize(
        &tools,
        &source,
        &dir.join("supplied.wav"),
        &Shape::as_supplied(),
        &Noop,
    )
    .expect("normalize a supplied recording");
    let speech = Speech::find(&levels(&supplied.path).expect("levels")).expect("speech");
    assert_eq!(speech.pauses.len(), 1, "{speech:?}");
    // An MP3 round trip moves an edge by its encoder's priming and its
    // frame size — a few hundredths of a second, and never the half second a
    // pause is long.
    let pause = speech.pauses[0];
    assert!((pause.start - 1.3).abs() < 0.06, "{speech:?}");
    assert!((pause.end - 1.8).abs() < 0.06, "{speech:?}");
    assert!((speech.onset - 0.3).abs() < 0.06, "{speech:?}");
    assert!((speech.offset - 3.3).abs() < 0.06, "{speech:?}");

    // A spoken line loses its provider's padding, and its pause moves with
    // it: the same half second, a fifth of a second sooner.
    let trimmed = normalize(
        &tools,
        &source,
        &dir.join("spoken.wav"),
        &Shape::spoken(Trim {
            head_seconds: 0.10,
            tail_seconds: 0.25,
        }),
        &Noop,
    )
    .expect("normalize a spoken line");
    let speech = Speech::find(&levels(&trimmed.path).expect("levels")).expect("speech");
    assert_eq!(speech.pauses.len(), 1, "{speech:?}");
    assert!((speech.onset - 0.10).abs() < 0.06, "{speech:?}");
    assert!(
        (speech.pauses[0].seconds() - 0.5).abs() < 0.06,
        "{speech:?}"
    );
    assert!((speech.pauses[0].start - 1.10).abs() < 0.08, "{speech:?}");
}

/// A narration that is silence throughout has no speech in it to find, and
/// that is an answer rather than an error.
#[test]
fn a_silent_narration_has_no_speech_in_it() {
    let dir = common::out_dir("narration-silent");
    let made = spoonstill_media::silence(&common::tools(), 96_000, &dir.join("silent.wav"), &Noop)
        .expect("silence");
    let levels = levels(&made.path).expect("levels");
    assert_eq!(levels.len(), 200);
    assert_eq!(Speech::find(&levels), None);
}
