//! Ingest normalization and generated silence (D-020, D-021).
//!
//! Every audio source — a file the operator supplied, a line spoken by TTS, a
//! declared silent hold — becomes the *same kind of artifact* before the
//! renderer sees it: 48 kHz stereo 16-bit PCM in a WAV container, written into
//! the cache, and then probed. That pair, `(path, measured duration)`, is all
//! the renderer consumes, and it is why nothing downstream branches on which
//! source a scene had (D-020).
//!
//! ## Two rules that this module exists to enforce
//!
//! - **The operator's file is never touched** (D-021). Normalization reads it
//!   and writes somewhere else. There is no in-place path here, and no code
//!   path that opens a source for writing.
//! - **Duration is measured on the normalized artifact, never on the
//!   original** (D-021). A VBR MP3 header can be wrong by seconds, and a
//!   scene's frame count is derived from this number — so it is read back from
//!   the file we just wrote, with `ffprobe`, after the write.
//!
//! ## Why PCM rather than AAC
//!
//! The segment encodes AAC anyway, so a compressed intermediate would put two
//! lossy generations between the operator's recording and the film. PCM costs
//! disk instead: 48 kHz stereo 16-bit is 192 KB/s, so a 500-scene project
//! averaging 30 s a scene holds about 2.9 GB of normalized audio. The cache is
//! disposable and rebuildable; a generation of AAC loss is not.
//!
//! ## Silence is a real track
//!
//! [`silence`] writes an actual PCM file of an exact sample count. It is not a
//! flag threaded through the renderer, which is what D-020 refuses: a silent
//! title card takes exactly the same path through this crate as a narrated
//! scene, and it is probed exactly as sceptically.

use std::path::{Path, PathBuf};
use std::time::Duration;

use spoonstill_core::SAMPLE_RATE;
use spoonstill_core::diagnostics::{Diagnostics, Event};

use crate::atomic::{ensure_parent, move_into_place, partial_path};
use crate::command::FfmpegCommand;
use crate::error::MediaError;
use crate::probe::{self, DEFAULT_PROBE_TIMEOUT};
use crate::profile::CHANNELS;
use crate::tools::Tools;

/// Codec of a normalized artifact, as ffprobe names it.
pub const NORMALIZED_CODEC: &str = "pcm_s16le";
/// Sample format of a normalized artifact, as ffprobe names it.
pub const NORMALIZED_SAMPLE_FMT: &str = "s16";
/// File extension of a normalized artifact.
pub const NORMALIZED_EXT: &str = "wav";

/// Short, stable name of the normalization profile.
///
/// Part of every audio cache key (D-043): changing the profile must miss the
/// cache rather than silently reuse artifacts made under the old one. Bump the
/// version suffix whenever anything above changes.
pub const NORMALIZED_PROFILE: &str = "pcm_s16le/48000/2/-16lufs/v2";

/// Programme loudness every scene is brought to, in LUFS (EBU R128).
///
/// **Why this exists at all.** Without it a film's loudness is whatever each
/// source happened to be: Edge TTS lands around -24 LUFS, a phone recording
/// around -12, and a project that mixes them makes the operator ride the volume
/// knob scene by scene. At n=500 that is not a polish issue, it is the
/// difference between a deliverable and a re-do.
///
/// -16 is the streaming convention for stereo speech — quiet enough to leave
/// headroom, loud enough to sit beside anything else on a phone.
pub const LOUDNESS_TARGET_LUFS: f64 = -16.0;

/// True-peak ceiling in dBTP. The gain is reduced if reaching the loudness
/// target would push the peak past this.
pub const TRUE_PEAK_CEILING_DBTP: f64 = -1.5;

/// Most gain we will apply, in dB.
///
/// A cap rather than a preference: without it, a track that is *almost* silent
/// — a recording made with the microphone muted, the classic operator mistake —
/// gets 40 dB of gain and arrives as a wall of hiss at full volume. Clamped, it
/// arrives quiet, which is what it is.
pub const MAX_GAIN_DB: f64 = 24.0;

/// Level below which audio counts as silence when trimming, in dB.
const SILENCE_FLOOR_DB: f64 = -45.0;

/// Shortest run that counts as silence when trimming, in seconds.
const SILENCE_MIN_SECONDS: f64 = 0.05;

/// How much of a provider's leading and trailing silence to keep.
///
/// Applied **only** to synthesized speech, never to a recording the operator
/// supplied — trimming someone's own file is the "we fixed this for you"
/// behaviour that plan.md §M2 rules out. A provider's padding is not content;
/// the operator did not choose it and usually cannot turn it off.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Trim {
    /// Seconds of silence to keep before the first word.
    pub head_seconds: f64,
    /// Seconds to keep after the last — a beat, so the cut does not clip the
    /// final consonant.
    pub tail_seconds: f64,
}

impl Trim {
    /// Whether these values would change anything.
    #[must_use]
    pub fn is_noop(&self) -> bool {
        !self.head_seconds.is_finite()
            || !self.tail_seconds.is_finite()
            || (self.head_seconds < 0.0 && self.tail_seconds < 0.0)
    }
}

/// What to do to a source on the way to a normalized artifact.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Shape {
    /// Trim provider padding. `None` for anything the operator supplied.
    pub trim: Option<Trim>,
}

impl Shape {
    /// Leave the ends exactly as they are — a supplied recording.
    #[must_use]
    pub fn as_supplied() -> Self {
        Shape { trim: None }
    }

    /// Trim a provider's padding down to `trim`.
    #[must_use]
    pub fn spoken(trim: Trim) -> Self {
        Shape { trim: Some(trim) }
    }
}

/// What the analysis pass found out about a source.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Analysis {
    /// Integrated loudness in LUFS, or `None` when the file is silent enough
    /// that the measurement is meaningless.
    loudness: Option<f64>,
    /// True peak in dBTP.
    peak: Option<f64>,
    /// Where the first sound starts, in seconds.
    speech_starts: f64,
    /// Where the last sound ends, in seconds. `None` means "at the end".
    speech_ends: Option<f64>,
    /// The source's own length, when it was measured.
    duration: Option<f64>,
}

/// Ceiling for one normalization or silence generation.
///
/// Generous for a long narration on a slow volume, short against a hang. There
/// is no interactive cancellation here because these are sub-second operations
/// on realistic input — the deadline is the safety net, not the UI.
pub const NORMALIZE_TIMEOUT: Duration = Duration::from_secs(300);

/// Longest silent track we will generate, as a sample count.
///
/// Mirrors [`spoonstill_core::project::MAX_SCENE_SECONDS`] — a domain rule the
/// process boundary re-checks, because this is the layer that would otherwise
/// hand FFmpeg an hours-long `atrim` derived from a typo.
pub const MAX_SILENCE_SAMPLES: u64 =
    (spoonstill_core::project::MAX_SCENE_SECONDS as u64) * SAMPLE_RATE as u64;

/// A normalized audio artifact and what it actually turned out to be.
#[derive(Debug, Clone, PartialEq)]
pub struct Normalized {
    /// Where the artifact is.
    pub path: PathBuf,
    /// Its duration in seconds, measured on this file (D-021).
    pub duration: f64,
}

/// Normalize a supplied recording into `dest`.
///
/// `source` is opened read-only and is not modified, moved, or renamed.
///
/// # Errors
///
/// [`MediaError`] from the process boundary, or [`MediaError::UnusableInput`]
/// when the artifact we just wrote does not measure as usable audio.
pub fn normalize(
    tools: &Tools,
    source: &Path,
    dest: &Path,
    shape: &Shape,
    log: &dyn Diagnostics,
) -> Result<Normalized, MediaError> {
    ensure_parent(dest)?;
    let temporary = partial_path(dest);

    // One pass to find out what this file is, one to write what it should be.
    // Both are sub-second on realistic input and the result is cached forever
    // under a content key (D-043), so the second pass is paid once per source
    // and the first is what makes the third — the operator's ears — unnecessary.
    let analysis = analyse(tools, source, shape, log)?;
    let filters = filter_chain(&analysis, shape);

    let mut command = FfmpegCommand::new(tools.ffmpeg());
    command
        .args(["-hide_banner", "-nostats", "-loglevel", "warning", "-y"])
        .input(source)
        // Only the first audio stream, and no video: an MP3 with cover art has
        // a video stream, and copying it into the normalized artifact would
        // make every later probe of this file ambiguous about what it is.
        .args(["-map", "0:a:0", "-vn"]);
    if !filters.is_empty() {
        command.arg("-af").arg(&filters);
    }
    command
        .arg("-ar")
        .arg(SAMPLE_RATE.to_string())
        .arg("-ac")
        .arg(CHANNELS.to_string())
        .args(["-c:a", NORMALIZED_CODEC])
        // The muxer named explicitly rather than inferred from the temporary
        // file's extension, so a rename of the partial-file convention can
        // never quietly change the container.
        .args(["-f", NORMALIZED_EXT])
        .arg(&temporary);

    run(&command, log, &temporary)?;
    finish(tools, &temporary, dest, log, "normalize")
}

/// The filter chain that turns `source` into the artifact, given what it is.
///
/// Built as a pure function of the analysis so that it can be tested without a
/// process, and pinned by a test — the same discipline D-030's filter string
/// gets, for the same reason.
///
/// **Gain is linear.** `loudnorm`'s single-pass mode would also hit the target,
/// by compressing, which changes how the speech sounds and makes the result
/// depend on FFmpeg's version. A measured constant through `volume` moves every
/// sample by the same amount, sounds like the original, and is byte-identical
/// run to run — which D-077 requires.
fn filter_chain(analysis: &Analysis, shape: &Shape) -> String {
    let mut parts: Vec<String> = Vec::new();

    if let Some(trim) = shape.trim.filter(|trim| !trim.is_noop()) {
        // The settings say how much padding to *keep*, not where to cut, so
        // each edge moves toward the speech by whatever it has to spare. A
        // provider that already pads by less than we would keep is left alone
        // on that edge rather than having silence invented for it.
        let start = (analysis.speech_starts - trim.head_seconds.max(0.0)).max(0.0);
        let end = analysis.speech_ends.map(|end| {
            let padded = end + trim.tail_seconds.max(0.0);
            analysis.duration.map_or(padded, |whole| padded.min(whole))
        });

        let cuts_head = start > 0.0005;
        let cuts_tail = end
            .zip(analysis.duration)
            .is_some_and(|(end, whole)| end < whole - 0.0005);
        match (cuts_head, cuts_tail, end) {
            (_, true, Some(end)) => parts.push(format!("atrim=start={start:.3}:end={end:.3}")),
            (true, _, _) => parts.push(format!("atrim=start={start:.3}")),
            _ => {}
        }
        if !parts.is_empty() {
            // Without this the trimmed stream keeps the timestamps it had
            // inside the original, and the artifact starts at 0.14 rather than
            // at 0 — which every later measurement would then inherit.
            parts.push("asetpts=N/SR/TB".to_owned());
        }
    }

    if let Some(gain) = gain_db(analysis) {
        parts.push(format!("volume={gain:.2}dB"));
    }

    parts.join(",")
}

/// How much to move this file, in dB, or `None` when it is already right.
///
/// The smaller of "what the loudness target asks for" and "what the peak
/// ceiling allows", so a track that is quiet *and* already peaking is brought
/// up only as far as it can go without clipping.
fn gain_db(analysis: &Analysis) -> Option<f64> {
    let loudness = analysis.loudness?;
    let wanted = LOUDNESS_TARGET_LUFS - loudness;
    let allowed = analysis
        .peak
        .map_or(f64::INFINITY, |peak| TRUE_PEAK_CEILING_DBTP - peak);
    let gain = wanted.min(allowed).clamp(-MAX_GAIN_DB, MAX_GAIN_DB);

    // A twentieth of a decibel is inaudible, and skipping it keeps the filter
    // chain — and therefore the command line in the log — empty for a file that
    // is already where it should be.
    (gain.abs() >= 0.05).then_some(gain)
}

/// Measure a source: how loud it is, and where its sound actually starts and
/// stops.
///
/// One process, decoding to nowhere. `silencedetect` passes audio through
/// unchanged, so `loudnorm`'s analysis sees exactly the same samples it would
/// have seen alone — and R128 gating already ignores the silence, so measuring
/// before the trim gives the same answer as measuring after it.
fn analyse(
    tools: &Tools,
    source: &Path,
    shape: &Shape,
    log: &dyn Diagnostics,
) -> Result<Analysis, MediaError> {
    let mut chain = format!(
        "loudnorm=I={LOUDNESS_TARGET_LUFS}:TP={TRUE_PEAK_CEILING_DBTP}:LRA=11:print_format=json"
    );
    if shape.trim.is_some() {
        chain.push_str(&format!(
            ",silencedetect=n={SILENCE_FLOOR_DB}dB:d={SILENCE_MIN_SECONDS}"
        ));
    }

    let mut command = FfmpegCommand::new(tools.ffmpeg());
    command
        // `info` rather than `warning`: both measurements are printed at info
        // level, so quietening this would silently remove the whole point.
        .args(["-hide_banner", "-nostats", "-loglevel", "info"])
        .input(source)
        .args(["-map", "0:a:0", "-vn"])
        .arg("-af")
        .arg(&chain)
        .args(["-f", "null", "-"]);

    let display = command.display();
    log.record(&Event::info("ffmpeg", "measuring audio").with("command", display.clone()));
    let finished = command
        .spawn()?
        .wait_until(NORMALIZE_TIMEOUT)?
        .ok()
        .inspect_err(|_| {
            // A source FFmpeg cannot decode fails here rather than producing a
            // silent artifact two steps later.
            log.record(&Event::error("ffmpeg", "could not measure audio").with("command", display));
        })?;

    let duration = if shape.trim.is_some() {
        probe::probe(tools, source, DEFAULT_PROBE_TIMEOUT)?
            .audio()
            .and_then(|a| a.duration)
    } else {
        None
    };

    Ok(read_analysis(&finished.stderr, duration))
}

/// Pull the four numbers out of FFmpeg's stderr.
///
/// A hand-written reader rather than a JSON dependency: `spoonstill-media` has
/// none, `loudnorm`'s report is five flat string fields, and the alternative is
/// a crate in the dependency tree of a renderer for the sake of one object.
/// Anything unreadable comes back as `None` and the file is left alone, which
/// is the safe direction — an unmeasured file is quiet, not clipped.
fn read_analysis(stderr: &str, duration: Option<f64>) -> Analysis {
    let mut silences: Vec<(f64, Option<f64>)> = Vec::new();
    for line in stderr.lines() {
        if let Some(value) = after(line, "silence_start:") {
            silences.push((value, None));
        } else if let Some(value) = after(line, "silence_end:")
            && let Some(last) = silences.last_mut()
            && last.1.is_none()
        {
            last.1 = Some(value);
        }
    }

    // A leading silence is one that starts at the very beginning.
    let speech_starts = silences
        .first()
        .filter(|(start, _)| *start <= SILENCE_MIN_SECONDS)
        .and_then(|(_, end)| *end)
        .unwrap_or(0.0);

    // A trailing one is the last silence that runs to the end of the file.
    let speech_ends = duration.and_then(|duration| {
        silences
            .last()
            .filter(|(start, _)| *start > speech_starts)
            .filter(|(_, end)| end.is_none_or(|end| end >= duration - SILENCE_MIN_SECONDS))
            .map(|(start, _)| *start)
    });

    Analysis {
        loudness: json_number(stderr, "input_i"),
        peak: json_number(stderr, "input_tp"),
        speech_starts,
        speech_ends,
        duration,
    }
}

/// `key: 1.234` at the end of a line.
fn after(line: &str, key: &str) -> Option<f64> {
    let rest = line.split(key).nth(1)?;
    rest.split_whitespace().next()?.parse().ok()
}

/// `"key" : "-23.4"` from loudnorm's report. `-inf` and `nan` read as absent,
/// which is what they mean: there was nothing here to measure.
fn json_number(stderr: &str, key: &str) -> Option<f64> {
    let rest = stderr.split(&format!("\"{key}\"")).nth(1)?;
    let value = rest.split('"').nth(1)?;
    value.parse::<f64>().ok().filter(|n| n.is_finite())
}

/// Write a silent track of exactly `samples` samples into `dest`.
///
/// Exact rather than `-t seconds`: `-t` rounds, and a scene whose declared
/// three seconds becomes 2.999979 s has moved the frame boundary for no reason
/// anyone can see.
///
/// # Errors
///
/// [`MediaError::UnusableInput`] when `samples` is zero or beyond
/// [`MAX_SILENCE_SAMPLES`], and anything the process boundary reports.
pub fn silence(
    tools: &Tools,
    samples: u64,
    dest: &Path,
    log: &dyn Diagnostics,
) -> Result<Normalized, MediaError> {
    if samples == 0 || samples > MAX_SILENCE_SAMPLES {
        return Err(MediaError::UnusableInput {
            path: dest.to_path_buf(),
            detail: format!(
                "a silent scene of {samples} samples is not renderable — it must be \
                 between 1 and {MAX_SILENCE_SAMPLES} (D-021)"
            ),
        });
    }

    ensure_parent(dest)?;
    let temporary = partial_path(dest);

    let mut command = FfmpegCommand::new(tools.ffmpeg());
    command
        .args(["-hide_banner", "-nostats", "-loglevel", "warning", "-y"])
        // `anullsrc` is infinite; `atrim` is what ends it, and it ends it on a
        // sample rather than on a rounded decimal.
        .args([
            "-f",
            "lavfi",
            "-i",
            &format!("anullsrc=r={SAMPLE_RATE}:cl=stereo"),
        ])
        .arg("-af")
        .arg(format!("atrim=end_sample={samples}"))
        .args(["-c:a", NORMALIZED_CODEC])
        .args(["-f", NORMALIZED_EXT])
        .arg(&temporary);

    run(&command, log, &temporary)?;
    finish(tools, &temporary, dest, log, "silence")
}

/// Measure an already-normalized artifact, refusing one that is not.
///
/// Used on a cache hit: the artifact is trusted only as far as this function
/// can confirm it, so a truncated or half-written cache entry is caught here
/// rather than becoming a scene of the wrong length.
///
/// # Errors
///
/// [`MediaError::UnusableInput`] when the file is not 48 kHz stereo PCM, when
/// it is shorter than its own header says (D-190), or when its duration is
/// zero, negative, or not a number (D-021).
pub fn measure(tools: &Tools, path: &Path) -> Result<Normalized, MediaError> {
    // Before the probe, because `ffprobe` does not ask this: a WAV cut to 200
    // bytes still probes as 48 kHz stereo s16 of 0.0006 s, and that scene
    // then renders as one frame in a film reported as a success (D-190).
    if let Err(detail) = whole_wav(path) {
        return Err(MediaError::UnusableInput {
            path: path.to_path_buf(),
            detail,
        });
    }
    let probed = probe::probe(tools, path, DEFAULT_PROBE_TIMEOUT)?;

    let audio = probed.audio().ok_or_else(|| MediaError::UnusableInput {
        path: path.to_path_buf(),
        detail: "carries no audio stream".into(),
    })?;

    // The normalized profile, asserted. Channel *layout* is deliberately not
    // among these: WAV does not store one, so ffprobe reports `unknown` for a
    // perfectly good stereo file.
    let mut wrong: Vec<String> = Vec::new();
    if audio.codec_name != NORMALIZED_CODEC {
        wrong.push(format!(
            "codec is {} rather than {NORMALIZED_CODEC}",
            audio.codec_name
        ));
    }
    if audio.sample_rate != Some(SAMPLE_RATE) {
        wrong.push(format!(
            "sample rate is {:?} rather than {SAMPLE_RATE}",
            audio.sample_rate
        ));
    }
    if audio.channels != Some(CHANNELS) {
        wrong.push(format!(
            "channel count is {:?} rather than {CHANNELS}",
            audio.channels
        ));
    }
    if audio.sample_fmt.as_deref() != Some(NORMALIZED_SAMPLE_FMT) {
        wrong.push(format!(
            "sample format is {:?} rather than {NORMALIZED_SAMPLE_FMT}",
            audio.sample_fmt
        ));
    }
    if !wrong.is_empty() {
        return Err(MediaError::UnusableInput {
            path: path.to_path_buf(),
            detail: format!("is not a normalized artifact: {}", wrong.join("; ")),
        });
    }

    let duration = probed
        .audio_duration()
        .filter(|d| d.is_finite() && *d > 0.0)
        .ok_or_else(|| MediaError::UnusableInput {
            path: path.to_path_buf(),
            detail: "carries no usable audio duration — an empty, truncated, or \
                     half-written artifact cannot drive a scene (D-021)"
                .into(),
        })?;

    Ok(Normalized {
        path: path.to_path_buf(),
        duration,
    })
}

/// Whether a WAV holds every byte its own header declares (D-190).
///
/// Every artifact this module keeps is written by FFmpeg to a seekable file,
/// which rewrites the RIFF and `data` sizes once the last sample is out — so
/// in a whole file the RIFF size is the file's length less eight, and the
/// `data` chunk ends inside it. A file cut short anywhere, by a crash, a full
/// disk or a network volume (D-178), keeps the header and loses the tail, and
/// fails the first comparison. Reads a few dozen bytes, not the samples.
///
/// A scene is at most [`spoonstill_core::project::MAX_SCENE_SECONDS`], about
/// 691 MB of normalized PCM, so a 32-bit size never overflows here.
fn whole_wav(path: &Path) -> Result<(), String> {
    use std::io::{Read, Seek, SeekFrom};

    let unreadable = |e: std::io::Error| format!("cannot be read: {e}");
    let mut file = std::fs::File::open(path).map_err(unreadable)?;
    let length = file.metadata().map_err(unreadable)?.len();

    let mut head = [0u8; 12];
    if file.read_exact(&mut head).is_err() || &head[0..4] != b"RIFF" || &head[8..12] != b"WAVE" {
        return Err("is not a WAV file".into());
    }
    let declared = u64::from(u32::from_le_bytes([head[4], head[5], head[6], head[7]])) + 8;
    if declared != length {
        return Err(format!(
            "is {length} bytes where its header declares {declared} — a cut-short \
             artifact would drive a scene of the wrong length"
        ));
    }

    // Walk the chunks to `data`: FFmpeg writes `LIST` before it, and nothing
    // promises which chunks another build writes.
    let mut at = 12u64;
    let mut chunk = [0u8; 8];
    while at + 8 <= length {
        file.seek(SeekFrom::Start(at)).map_err(unreadable)?;
        file.read_exact(&mut chunk).map_err(unreadable)?;
        let size = u64::from(u32::from_le_bytes([chunk[4], chunk[5], chunk[6], chunk[7]]));
        let end = at + 8 + size;
        if &chunk[0..4] == b"data" {
            return if end <= length {
                Ok(())
            } else {
                Err(format!(
                    "holds {} bytes of samples where its header declares {size}",
                    length - (at + 8)
                ))
            };
        }
        // Chunks are padded to an even length.
        at = end + (size & 1);
    }
    Err("has no sample data".into())
}

/// One loudness figure per [`spoonstill_core::speech::WINDOW_SECONDS`] of a
/// normalized artifact, in dBFS — what `spoonstill_core::speech` reads the
/// pauses out of (D-214).
///
/// Read straight out of the WAV rather than through an FFmpeg filter. The
/// artifact is ours: [`normalize`] and [`silence`] wrote it, in one format,
/// and a process per scene to learn what forty lines can read would put a
/// spawn back on every scene of a warm re-render — the cost D-149 and D-184
/// were about. Measured on the author's 280 narrations, 22.8 minutes of
/// audio: 0.28 s to read all of them, one after another.
///
/// The channels are averaged before the level is taken. A narration is
/// levelled as it was supplied, so a recording made on one channel of a
/// stereo track reads 6 dB low here in every window alike — and the pauses
/// are found *relative to the speech*, so nothing moves.
///
/// # Errors
///
/// [`MediaError::UnusableInput`] when the file is not the 16-bit PCM this
/// module writes, and [`MediaError::Io`] when it cannot be read. Neither is
/// tolerated into a silent answer: an artifact that cannot be read here is one
/// FFmpeg is about to be handed.
pub fn levels(path: &Path) -> Result<Vec<f32>, MediaError> {
    use std::io::Read;

    let unusable = |detail: String| MediaError::UnusableInput {
        path: path.to_path_buf(),
        detail,
    };
    let io = |source: std::io::Error| MediaError::Io {
        doing: "reading a narration to find its pauses",
        path: path.to_path_buf(),
        source,
    };

    let (mut file, samples) = open_samples(path).map_err(unusable)?;
    if samples.bits != 16 || samples.channels == 0 || samples.rate == 0 {
        return Err(unusable(format!(
            "is {}-bit audio on {} channels at {} Hz, and a normalized narration \
             is 16-bit PCM",
            samples.bits, samples.channels, samples.rate
        )));
    }

    let channels = usize::from(samples.channels);
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let window = ((f64::from(samples.rate) * spoonstill_core::speech::WINDOW_SECONDS).round()
        as usize)
        .max(1);
    let frame = channels * 2;
    #[allow(clippy::cast_possible_truncation)]
    let frames = (samples.bytes / frame as u64) as usize;

    let mut levels = Vec::with_capacity(frames / window + 1);
    // A whole number of frames per read, so a frame never straddles two.
    let mut buffer = vec![0u8; frame * 8192];
    let mut left = frames;
    let (mut energy, mut held) = (0.0f64, 0usize);
    while left > 0 {
        let want = left.min(8192) * frame;
        file.read_exact(&mut buffer[..want]).map_err(io)?;
        for one in buffer[..want].chunks_exact(frame) {
            let mut sum = 0.0f64;
            for sample in one.chunks_exact(2) {
                sum += f64::from(i16::from_le_bytes([sample[0], sample[1]]));
            }
            #[allow(clippy::cast_precision_loss)]
            let mono = sum / channels as f64;
            energy += mono * mono;
            held += 1;
            if held == window {
                levels.push(decibels(energy, held));
                energy = 0.0;
                held = 0;
            }
        }
        left -= want / frame;
    }
    // The last window is rarely a whole one, and it is still part of the tail.
    if held > 0 {
        levels.push(decibels(energy, held));
    }
    Ok(levels)
}

/// The level of `count` samples whose squares sum to `energy`, in dBFS.
///
/// Floored far below anything audible rather than at negative infinity, so
/// digital silence is a number that sorts and compares like any other.
fn decibels(energy: f64, count: usize) -> f32 {
    #[allow(clippy::cast_precision_loss)]
    let rms = (energy / count as f64).sqrt();
    #[allow(clippy::cast_possible_truncation)]
    let level = (20.0 * (rms.max(1e-3) / 32768.0).log10()) as f32;
    level
}

/// What a WAV's own header says about the samples it holds.
pub(crate) struct Samples {
    pub(crate) channels: u16,
    pub(crate) rate: u32,
    pub(crate) bits: u16,
    /// Bytes of sample data, already bounded by the file's real length.
    pub(crate) bytes: u64,
}

/// Open a WAV and leave the reader at its first sample.
///
/// The same walk [`whole_wav`] makes, for the same reason: FFmpeg writes a
/// `LIST` chunk between `fmt ` and `data`, and nothing promises which chunks
/// another build writes.
pub(crate) fn open_samples(path: &Path) -> Result<(std::fs::File, Samples), String> {
    use std::io::{Read, Seek, SeekFrom};

    let unreadable = |e: std::io::Error| format!("cannot be read: {e}");
    let mut file = std::fs::File::open(path).map_err(unreadable)?;
    let length = file.metadata().map_err(unreadable)?.len();

    let mut head = [0u8; 12];
    if file.read_exact(&mut head).is_err() || &head[0..4] != b"RIFF" || &head[8..12] != b"WAVE" {
        return Err("is not a WAV file".into());
    }

    let mut format: Option<(u16, u16, u32, u16)> = None;
    let mut at = 12u64;
    let mut chunk = [0u8; 8];
    while at + 8 <= length {
        file.seek(SeekFrom::Start(at)).map_err(unreadable)?;
        file.read_exact(&mut chunk).map_err(unreadable)?;
        let size = u64::from(u32::from_le_bytes([chunk[4], chunk[5], chunk[6], chunk[7]]));
        match &chunk[0..4] {
            b"fmt " if size >= 16 => {
                let mut body = [0u8; 16];
                file.read_exact(&mut body).map_err(unreadable)?;
                format = Some((
                    u16::from_le_bytes([body[0], body[1]]),
                    u16::from_le_bytes([body[2], body[3]]),
                    u32::from_le_bytes([body[4], body[5], body[6], body[7]]),
                    u16::from_le_bytes([body[14], body[15]]),
                ));
            }
            b"data" => {
                let Some((tag, channels, rate, bits)) = format else {
                    return Err("has sample data before any format".into());
                };
                // 1 is integer PCM; 0xFFFE is the extensible form of the same.
                if tag != 1 && tag != 0xFFFE {
                    return Err(format!("holds audio in format {tag}, not PCM"));
                }
                return Ok((
                    file,
                    Samples {
                        channels,
                        rate,
                        bits,
                        // A file cut short keeps its header and loses its
                        // tail (D-190): read what is there, not what it says.
                        bytes: size.min(length - (at + 8)),
                    },
                ));
            }
            _ => {}
        }
        // Chunks are padded to an even length.
        at += 8 + size + (size & 1);
    }
    Err("has no sample data".into())
}

/// Run one short FFmpeg invocation, cleaning up its temporary on failure.
fn run(command: &FfmpegCommand, log: &dyn Diagnostics, temporary: &Path) -> Result<(), MediaError> {
    let child = command.spawn()?;
    let display = child.display().to_string();
    log.record(&Event::info("ffmpeg", "running").with("command", display.clone()));

    let finished = match child.wait_until(NORMALIZE_TIMEOUT) {
        Ok(finished) => finished,
        Err(error) => {
            let _ = std::fs::remove_file(temporary);
            return Err(error);
        }
    };

    if !finished.status.success() {
        log.record(
            &Event::error("ffmpeg", "exited non-zero")
                .with("command", display)
                .with(
                    "code",
                    finished
                        .status
                        .code()
                        .map_or_else(|| "signal".to_string(), |c| c.to_string()),
                )
                .with("stderr", finished.stderr.clone()),
        );
        let _ = std::fs::remove_file(temporary);
        finished.ok()?;
    }
    Ok(())
}

/// Measure the temporary, and only then let it become the artifact.
///
/// The same order as a segment (D-042): a file that fails its measurement is
/// deleted rather than left where a later run would find it and believe it.
fn finish(
    tools: &Tools,
    temporary: &Path,
    dest: &Path,
    log: &dyn Diagnostics,
    what: &'static str,
) -> Result<Normalized, MediaError> {
    let measured = match measure(tools, temporary) {
        Ok(measured) => measured,
        Err(error) => {
            let _ = std::fs::remove_file(temporary);
            return Err(error);
        }
    };

    move_into_place(temporary, dest)?;

    log.record(
        &Event::info("audio", what)
            .with("path", dest.display().to_string())
            .with("duration_s", format!("{:.6}", measured.duration)),
    );

    Ok(Normalized {
        path: dest.to_path_buf(),
        duration: measured.duration,
    })
}

#[cfg(test)]
mod tests {
    /// A real `loudnorm` report and a real `silencedetect` run, recorded from
    /// this machine on 2026-08-26 against an Edge TTS line. Recorded rather
    /// than described: FFmpeg's report format is not ours to assume, and a
    /// change to it must fail here rather than become a film with no gain
    /// applied and nobody the wiser.
    const RECORDED_STDERR: &str = r#"
[Parsed_silencedetect_1 @ 0x600002] silence_start: 0
[Parsed_silencedetect_1 @ 0x600002] silence_end: 0.235187 | silence_duration: 0.235187
[Parsed_silencedetect_1 @ 0x600002] silence_start: 8.944187
[Parsed_silencedetect_1 @ 0x600002] silence_end: 9.288 | silence_duration: 0.343812
[Parsed_loudnorm_0 @ 0x600003]
{
	"input_i" : "-23.22",
	"input_tp" : "-6.38",
	"input_lra" : "5.30",
	"input_thresh" : "-33.94",
	"output_i" : "-16.00",
	"normalization_type" : "dynamic",
	"target_offset" : "0.00"
}
"#;

    fn spoken_trim() -> Shape {
        Shape::spoken(Trim {
            head_seconds: 0.10,
            tail_seconds: 0.25,
        })
    }

    #[test]
    fn the_recorded_report_yields_the_measurements_it_contains() {
        let analysis = read_analysis(RECORDED_STDERR, Some(9.288));

        assert_eq!(analysis.loudness, Some(-23.22));
        assert_eq!(analysis.peak, Some(-6.38));
        assert!((analysis.speech_starts - 0.235187).abs() < 1e-6);
        assert_eq!(analysis.speech_ends, Some(8.944187));
    }

    /// The bug this whole path exists to fix: Edge TTS pads every line, so
    /// every cut landed about six tenths of a second after the speech stopped.
    #[test]
    fn a_provider_padded_line_is_trimmed_to_the_padding_we_asked_for() {
        let analysis = read_analysis(RECORDED_STDERR, Some(9.288));
        let chain = filter_chain(&analysis, &spoken_trim());

        // 0.235 of lead, of which we keep 0.100 -> cut at 0.135; the tail
        // ends at 8.944 and keeps 0.250 -> 9.194, inside the 9.288 file.
        assert!(chain.starts_with("atrim=start=0.135:end=9.194"), "{chain}");
        assert!(chain.contains("asetpts=N/SR/TB"), "{chain}");
    }

    /// D-084: a recording the operator made is theirs, ends included.
    #[test]
    fn a_supplied_recording_is_never_trimmed() {
        let analysis = read_analysis(RECORDED_STDERR, Some(9.288));
        let chain = filter_chain(&analysis, &Shape::as_supplied());

        assert!(!chain.contains("atrim"), "{chain}");
        assert!(chain.contains("volume="), "it is still levelled: {chain}");
    }

    #[test]
    fn the_gain_brings_the_recorded_line_to_the_target() {
        let analysis = read_analysis(RECORDED_STDERR, Some(9.288));

        // -23.22 LUFS wants +7.22 dB; the peak at -6.38 dBTP allows +4.88
        // before -1.5 dBTP. The peak wins.
        let gain = gain_db(&analysis).expect("a gain");
        assert!((gain - 4.88).abs() < 0.01, "{gain}");
    }

    #[test]
    fn a_file_already_at_the_target_is_left_alone() {
        let analysis = Analysis {
            loudness: Some(LOUDNESS_TARGET_LUFS),
            peak: Some(-6.0),
            speech_starts: 0.0,
            speech_ends: None,
            duration: None,
        };
        assert_eq!(gain_db(&analysis), None);
        assert!(filter_chain(&analysis, &Shape::as_supplied()).is_empty());
    }

    /// The muted-microphone case. Without the clamp this becomes 40 dB of
    /// amplified hiss at full volume, in a film someone is about to deliver.
    #[test]
    fn a_nearly_silent_file_is_not_amplified_without_limit() {
        let analysis = Analysis {
            loudness: Some(-70.0),
            peak: Some(-60.0),
            speech_starts: 0.0,
            speech_ends: None,
            duration: None,
        };
        assert_eq!(gain_db(&analysis), Some(MAX_GAIN_DB));
    }

    /// Digital silence measures as `-inf`, which is not a number and not a
    /// reason to do anything.
    #[test]
    fn an_unmeasurable_file_is_passed_through_untouched() {
        let analysis = read_analysis(
            "{ \"input_i\" : \"-inf\", \"input_tp\" : \"-inf\" }",
            Some(3.0),
        );
        assert_eq!(analysis.loudness, None);
        assert_eq!(gain_db(&analysis), None);
        assert!(filter_chain(&analysis, &spoken_trim()).is_empty());
    }

    /// A silence in the middle of a line is a pause between sentences. Trimming
    /// it would rewrite the delivery.
    #[test]
    fn an_internal_pause_is_not_a_trailing_silence() {
        let stderr = "silence_start: 0\nsilence_end: 0.20\n\
                      silence_start: 4.00\nsilence_end: 4.30\n";
        let analysis = read_analysis(stderr, Some(9.0));

        assert!((analysis.speech_starts - 0.20).abs() < 1e-9);
        assert_eq!(
            analysis.speech_ends, None,
            "the last silence ends well before the file does"
        );
    }

    /// A line that starts talking immediately has no leading silence to remove,
    /// and must not have its first syllable removed instead.
    #[test]
    fn a_line_with_no_leading_silence_keeps_its_first_syllable() {
        let stderr = "silence_start: 7.50\nsilence_end: 8.00\n";
        let analysis = read_analysis(stderr, Some(8.0));

        assert_eq!(analysis.speech_starts, 0.0);
        assert_eq!(analysis.speech_ends, Some(7.50));
        assert!(filter_chain(&analysis, &spoken_trim()).starts_with("atrim=start=0.000:end=7.750"),);
    }

    use super::*;

    /// D-043: the profile string reaches the cache key, so it has to change
    /// whenever the profile does. Pinned here so that editing one without the
    /// other fails a test rather than silently reusing stale artifacts.
    #[test]
    fn the_profile_string_names_the_actual_profile() {
        assert!(NORMALIZED_PROFILE.contains(NORMALIZED_CODEC));
        assert!(NORMALIZED_PROFILE.contains(&SAMPLE_RATE.to_string()));
        assert!(NORMALIZED_PROFILE.contains(&CHANNELS.to_string()));
    }

    /// An absurd duration is refused before FFmpeg is asked to allocate it.
    #[test]
    fn a_silent_scene_of_impossible_length_is_refused_without_spawning() {
        let tools = Tools::at("/nonexistent/ffmpeg", "/nonexistent/ffprobe");
        let log = spoonstill_core::diagnostics::Noop;
        let dest = std::env::temp_dir().join("spoonstill-never-written.wav");

        for samples in [0, MAX_SILENCE_SAMPLES + 1] {
            let error = silence(&tools, samples, &dest, &log).expect_err("refused");
            // Not BinaryMissing: the refusal happened before the spawn.
            assert!(
                matches!(error, MediaError::UnusableInput { .. }),
                "{samples} samples gave {error}"
            );
        }
        assert!(!dest.exists());
    }

    /// A WAV built by hand: `RIFF`, `WAVE`, the given chunks, and a RIFF size
    /// that matches unless the test says otherwise.
    fn wav(chunks: &[(&[u8; 4], Vec<u8>, u32)]) -> Vec<u8> {
        let mut body = b"WAVE".to_vec();
        for (id, bytes, declared) in chunks {
            body.extend_from_slice(*id);
            body.extend_from_slice(&declared.to_le_bytes());
            body.extend_from_slice(bytes);
            if bytes.len() % 2 == 1 {
                body.push(0);
            }
        }
        let mut out = b"RIFF".to_vec();
        out.extend_from_slice(&(body.len() as u32).to_le_bytes());
        out.extend(body);
        out
    }

    fn check(bytes: &[u8]) -> Result<(), String> {
        let dir = std::env::temp_dir().join(format!(
            "spoonstill-whole-wav-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        std::fs::create_dir_all(&dir).expect("temp dir");
        let path = dir.join("a.wav");
        std::fs::write(&path, bytes).expect("write");
        let answer = whole_wav(&path);
        let _ = std::fs::remove_dir_all(&dir);
        answer
    }

    // ------------------------------------------------------------- D-214

    /// A `fmt ` chunk body for integer PCM.
    fn format(tag: u16, channels: u16, rate: u32, bits: u16) -> Vec<u8> {
        let block = channels * (bits / 8);
        let mut body = Vec::with_capacity(16);
        body.extend_from_slice(&tag.to_le_bytes());
        body.extend_from_slice(&channels.to_le_bytes());
        body.extend_from_slice(&rate.to_le_bytes());
        body.extend_from_slice(&(rate * u32::from(block)).to_le_bytes());
        body.extend_from_slice(&block.to_le_bytes());
        body.extend_from_slice(&bits.to_le_bytes());
        body
    }

    /// 16-bit stereo at 48 kHz: a 220 Hz tone of each `(seconds, left, right)`
    /// amplitude in turn. Zero is silence.
    fn voice(parts: &[(f64, f64, f64)]) -> Vec<u8> {
        let mut bytes = Vec::new();
        let mut n = 0u64;
        for (seconds, left, right) in parts {
            let frames = (seconds * 48_000.0).round() as u64;
            for _ in 0..frames {
                let wave = (n as f64 * 220.0 * std::f64::consts::TAU / 48_000.0).sin();
                for amplitude in [left, right] {
                    bytes.extend_from_slice(&((wave * amplitude) as i16).to_le_bytes());
                }
                n += 1;
            }
        }
        bytes
    }

    /// The shape FFmpeg writes: `fmt `, an odd-length `LIST`, then `data`.
    fn narration(samples: Vec<u8>) -> Vec<u8> {
        let size = samples.len() as u32;
        wav(&[
            (b"fmt ", format(1, 2, 48_000, 16), 16),
            (b"LIST", vec![0; 27], 27),
            (b"data", samples, size),
        ])
    }

    fn levels_of(bytes: &[u8]) -> Result<Vec<f32>, MediaError> {
        let dir = std::env::temp_dir().join(format!(
            "spoonstill-levels-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        std::fs::create_dir_all(&dir).expect("temp dir");
        let path = dir.join("a.wav");
        std::fs::write(&path, bytes).expect("write");
        let answer = levels(&path);
        let _ = std::fs::remove_dir_all(&dir);
        answer
    }

    /// One figure per hundredth of a second, loud where the voice is and at
    /// the floor where it is not — and the pause is where it was put.
    #[test]
    fn a_narration_is_read_as_one_level_per_window() {
        let levels = levels_of(&narration(voice(&[
            (0.24, 0.0, 0.0),
            (1.00, 8_000.0, 8_000.0),
            (0.50, 0.0, 0.0),
            (1.00, 8_000.0, 8_000.0),
        ])))
        .expect("a readable narration");
        assert_eq!(levels.len(), 274);

        // A sine of amplitude 8 000 is 8 000 / √2 RMS: −15.26 dBFS.
        for window in [30usize, 100, 180, 250] {
            assert!(
                (levels[window] + 15.26).abs() < 0.3,
                "window {window}: {} dBFS",
                levels[window]
            );
        }
        for window in [0usize, 23, 124, 173] {
            assert!(
                levels[window] < -140.0,
                "window {window}: {}",
                levels[window]
            );
        }

        let speech = spoonstill_core::speech::Speech::find(&levels).expect("speech");
        assert!((speech.onset - 0.24).abs() < 1e-9, "{speech:?}");
        assert_eq!(speech.pauses.len(), 1, "{speech:?}");
        assert!((speech.pauses[0].start - 1.24).abs() < 1e-9, "{speech:?}");
        assert!((speech.pauses[0].end - 1.74).abs() < 1e-9, "{speech:?}");
    }

    /// The tail of a narration is rarely a whole window, and it is still tail.
    #[test]
    fn the_last_window_is_counted_even_when_it_is_not_a_whole_one() {
        let levels = levels_of(&narration(voice(&[(0.105, 8_000.0, 8_000.0)]))).expect("levels");
        assert_eq!(levels.len(), 11);
        assert!((levels[10] + 15.26).abs() < 1.0, "{}", levels[10]);
    }

    /// A recording made on one channel of a stereo track reads half as loud in
    /// every window alike — 6 dB — and since quiet is judged against the
    /// speech, its pauses are exactly where the two-channel one's are.
    #[test]
    fn a_recording_on_one_channel_reads_quieter_and_pauses_in_the_same_places() {
        let parts = |right: f64| {
            [
                (0.5, 8_000.0, right),
                (0.3, 0.0, 0.0),
                (0.5, 8_000.0, right),
            ]
        };
        let both = levels_of(&narration(voice(&parts(8_000.0)))).expect("levels");
        let one = levels_of(&narration(voice(&parts(0.0)))).expect("levels");
        assert!(
            (both[20] - one[20] - 6.02).abs() < 0.05,
            "{} / {}",
            both[20],
            one[20]
        );

        let find = |levels: &[f32]| spoonstill_core::speech::Speech::find(levels).expect("speech");
        assert_eq!(find(&both).pauses, find(&one).pauses);
    }

    /// What this module did not write is refused in a sentence, not misread:
    /// 24-bit samples taken two bytes at a time would be noise with pauses in
    /// it, and a film would be captioned on them.
    #[test]
    fn audio_that_is_not_sixteen_bit_pcm_is_refused_not_misread() {
        let samples = || voice(&[(0.1, 8_000.0, 8_000.0)]);
        let with_format = |body: Vec<u8>| {
            let data = samples();
            let size = data.len() as u32;
            wav(&[(b"fmt ", body, 16), (b"data", data, size)])
        };
        for (what, bytes) in [
            ("24-bit", with_format(format(1, 2, 48_000, 24))),
            ("float", with_format(format(3, 2, 48_000, 32))),
            ("no channels", with_format(format(1, 0, 48_000, 16))),
            (
                "not a wav",
                b"ID3\x04 not a wav at all, however long it is".to_vec(),
            ),
            (
                "no samples",
                wav(&[(b"fmt ", format(1, 2, 48_000, 16), 16)]),
            ),
            ("samples before a format", {
                let data = samples();
                let size = data.len() as u32;
                wav(&[(b"data", data, size)])
            }),
        ] {
            let error = levels_of(&bytes).expect_err(what);
            assert!(
                matches!(error, MediaError::UnusableInput { .. }),
                "{what}: {error}"
            );
        }
    }

    /// A file cut short keeps its header and loses its tail (D-190). What is
    /// there is read; nothing past the end of the file is asked for.
    #[test]
    fn a_narration_cut_short_is_read_as_far_as_it_goes() {
        let mut bytes = narration(voice(&[(1.0, 8_000.0, 8_000.0)]));
        // Half a second of 16-bit stereo at 48 kHz.
        bytes.truncate(bytes.len() - 96_000);
        let levels = levels_of(&bytes).expect("what is there");
        assert_eq!(levels.len(), 50);
    }

    /// FFmpeg's own shape — `fmt `, an odd-length `LIST`, then `data` — is
    /// whole, which proves the walk honours the pad byte.
    #[test]
    fn a_whole_wav_with_an_odd_chunk_before_its_samples_passes() {
        let bytes = wav(&[
            (b"fmt ", vec![0; 16], 16),
            (b"LIST", vec![1; 25], 25),
            (b"data", vec![0; 400], 400),
        ]);
        assert_eq!(check(&bytes), Ok(()));
    }

    /// Cut anywhere, the RIFF size no longer matches the length (D-190).
    #[test]
    fn a_wav_cut_short_anywhere_is_refused() {
        let bytes = wav(&[(b"fmt ", vec![0; 16], 16), (b"data", vec![0; 400], 400)]);
        for keep in [12, 40, 200, bytes.len() - 1] {
            let answer = check(&bytes[..keep]);
            assert!(
                answer
                    .as_ref()
                    .is_err_and(|e| e.contains("header declares")),
                "cut to {keep} bytes answered {answer:?}"
            );
        }
    }

    /// A RIFF size rewritten to match a cut file still leaves `data` claiming
    /// samples that are not there.
    #[test]
    fn a_data_chunk_longer_than_the_file_is_refused() {
        let bytes = wav(&[(b"fmt ", vec![0; 16], 16), (b"data", vec![0; 100], 400)]);
        let answer = check(&bytes);
        assert!(
            answer
                .as_ref()
                .is_err_and(|e| e.contains("100 bytes of samples")),
            "{answer:?}"
        );
    }

    #[test]
    fn a_file_that_is_not_a_wav_or_has_no_samples_is_refused() {
        assert_eq!(check(b"ID3\x04 an mp3"), Err("is not a WAV file".into()));
        assert_eq!(check(b""), Err("is not a WAV file".into()));
        let no_data = wav(&[(b"fmt ", vec![0; 16], 16)]);
        assert_eq!(check(&no_data), Err("has no sample data".into()));
    }

    /// One hour, the domain's own ceiling, expressed in samples.
    #[test]
    fn the_silence_ceiling_is_the_domain_ceiling() {
        assert_eq!(
            MAX_SILENCE_SAMPLES,
            3_600 * u64::from(SAMPLE_RATE),
            "MAX_SILENCE_SAMPLES must track MAX_SCENE_SECONDS"
        );
    }
}
