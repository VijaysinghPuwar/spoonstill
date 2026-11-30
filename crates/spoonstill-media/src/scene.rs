//! Rendering one scene: still + narration -> one profile-conforming segment.
//!
//! This is M1's whole product in miniature. The ordering below is D-042 and it
//! is not negotiable:
//!
//! ```text
//! render to a temporary path
//!   -> ffprobe validate (frames, duration, dimensions, codec, SAR, colour)
//!     -> atomic move into the real segment path
//!       -> [the caller commits state]
//! ```
//!
//! A crash at any point leaves either a complete valid segment or nothing that
//! looks valid. Nothing ever writes directly to the destination, so an
//! interrupted render cannot leave a plausible-looking stub for a later run to
//! trust and skip.

use std::path::{Path, PathBuf};
use std::time::Duration;

use spoonstill_core::captions::SubtitleSpec;
use spoonstill_core::diagnostics::{Diagnostics, Event};
use spoonstill_core::{MotionSpec, OutputSpec, SAMPLE_RATE, build_filter, timing};

use crate::atomic::{ensure_parent, move_into_place, partial_path};
use crate::caption;
use crate::command::{FfmpegCommand, Progress};
use crate::error::MediaError;
use crate::hardware::VideoEncoder;
use crate::probe::{self, DEFAULT_PROBE_TIMEOUT, ProbeResult};
use crate::profile::{self, SegmentProfile};
use crate::tools::Tools;

/// Re-exported for the same reason as [`Cancel`]: it belongs with the ladder
/// it bounds, and every `scene::CANCEL_GRACE` in the tree still resolves.
pub use crate::command::CANCEL_GRACE;

/// Encoder settings that affect the output, and therefore the cache key (D-043).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EncodeSettings {
    /// x264 preset. D-036: `medium` is the default.
    ///
    /// Named for x264 because that is whose ladder it is. A hardware encoder
    /// translates it onto its own scale rather than receiving it verbatim —
    /// see [`VideoEncoder::quality_args`].
    pub preset: String,
    /// x264 CRF. D-036: 18.
    ///
    /// The quantizer, in x264's units. Every other encoder spells this
    /// differently and one of them counts the other way; the translation is in
    /// one place (D-162).
    pub crf: u32,
    /// Which encoder to use (D-162). Default [`VideoEncoder::Software`].
    ///
    /// An opt-in on both platforms. Nothing derives this from the machine — a
    /// render that picked an encoder because of what card it found would
    /// produce different pixels on two machines from one project, which is the
    /// opposite of D-077.
    pub encoder: VideoEncoder,
}

impl Default for EncodeSettings {
    fn default() -> Self {
        // D-036. Hardware encode is an opt-in draft mode, never the default:
        // VideoToolbox and NVENC band visibly on slow pans across large smooth
        // gradients, which is exactly this content.
        Self {
            preset: "medium".to_string(),
            crf: 18,
            encoder: VideoEncoder::Software,
        }
    }
}

/// Everything needed to render one scene.
#[derive(Debug, Clone)]
pub struct SceneRequest {
    /// The still.
    pub image: PathBuf,
    /// The narration, already normalized.
    pub audio: PathBuf,
    /// Where the finished segment belongs.
    pub out: PathBuf,
    /// Output geometry and frame rate.
    pub output: OutputSpec,
    /// The move. `None` means derive it deterministically (D-035).
    pub motion: Option<MotionSpec>,
    /// Stable project identity, part of the motion seed.
    pub project_id: String,
    /// Scene index within the project, part of the motion seed.
    pub scene_index: u32,
    /// Encoder settings.
    pub encode: EncodeSettings,
    /// Burned-in subtitles, or `None` for a scene with none (D-106).
    ///
    /// A spec with no cues means the same thing as `None` and costs the same:
    /// no extra input, no `overlay`, and a filter graph byte-identical to the
    /// one a project without subtitles produces. That equality is what lets an
    /// operator turn subtitles on, look, and turn them off again without
    /// re-rendering anything (D-043).
    pub subtitles: Option<SubtitleSpec>,
}

impl SceneRequest {
    /// A request with the measured defaults, for the single-scene CLI path.
    #[must_use]
    pub fn new(image: PathBuf, audio: PathBuf, out: PathBuf, output: OutputSpec) -> Self {
        Self {
            image,
            audio,
            out,
            output,
            motion: None,
            project_id: "single-scene".to_string(),
            scene_index: 0,
            encode: EncodeSettings::default(),
            subtitles: None,
        }
    }
}

/// What a finished scene turned out to be.
#[derive(Debug, Clone)]
pub struct RenderedScene {
    /// Where the segment now lives.
    pub path: PathBuf,
    /// Frame count — structural, and asserted against the file (D-030).
    pub frames: u32,
    /// The segment's exact duration in seconds.
    pub duration: f64,
    /// The narration duration as measured, before padding (D-021).
    pub narration: f64,
    /// Silence added to reach the frame grid (D-022).
    pub pad: f64,
    /// The move that was rendered.
    pub motion: MotionSpec,
    /// The validating probe, retained so a caller can checkpoint from it.
    pub probe: ProbeResult,
}

/// Re-exported so every `spoonstill_media::scene::Cancel` in the tree still
/// resolves. It lives in [`crate::command`] now, beside the waiting it
/// interrupts (D-186) — by the time speech and the join both needed it, a
/// cancellation flag defined in the scene renderer was the wrong home for a
/// type three other modules depend on.
pub use crate::command::Cancel;

/// The caption bands for one scene, written to disk for the length of the run.
///
/// FFmpeg reads each band as a one-frame `rawvideo` input and `overlay`'s
/// default `repeatlast` holds it for as long as its `enable` window says. That
/// is why a cue costs one input and one filter rather than one frame per frame.
///
/// The files are removed by [`Drop`], so a failed render, a cancelled render
/// and a panicking one all leave the same nothing behind. They live beside the
/// temporary segment rather than in the system temp directory, for the same
/// reason it does (D-042): one directory, one filesystem, one thing to clean.
struct Captions {
    bands: Vec<Band>,
}

/// One cue: where its pixels are, how big they are, and when it is on screen.
struct Band {
    path: PathBuf,
    width: u32,
    height: u32,
    y: u32,
    start: f64,
    end: f64,
}

impl Drop for Captions {
    fn drop(&mut self) {
        for band in &self.bands {
            let _ = std::fs::remove_file(&band.path);
        }
    }
}

impl Captions {
    /// Draw every cue and write it beside `temporary`.
    ///
    /// An empty spec produces an empty `Captions`, which produces no inputs and
    /// no filters — see [`SceneRequest::subtitles`].
    fn write(
        spec: Option<&SubtitleSpec>,
        output: OutputSpec,
        temporary: &Path,
    ) -> Result<Captions, MediaError> {
        let mut captions = Captions { bands: Vec::new() };
        let Some(spec) = spec else {
            return Ok(captions);
        };

        // **A file per cue, and the write is not where the time goes.** Read by
        // an outside audit as "a high volume of small file writes" wanting a
        // named pipe; it is the opposite — a low volume of large ones. D-116's
        // `MIN_CUE_SECONDS` bounds cues by duration, so an ordinary scene has
        // one to three, each a full-width band: 1.28 MB at 1080p, 5.13 MB at 4K.
        //
        // Measured here: writing a 4K-sized band takes **0.38 ms at best and
        // 1.66 ms on average**, against **58.8 ms to draw** that same band
        // (`caption_bench`, 4K punch). Under 3% of the rasterization, which is
        // itself a fraction of the encode. There is no pressure here to relieve.
        //
        // And the fix that was proposed contradicts D-106 outright: **no path
        // ever enters the filter graph**, which is the single reason this is
        // the same design on Windows and macOS. A POSIX FIFO and a Windows
        // named pipe are different APIs with different lifetimes, and FFmpeg
        // has one stdin, so several `rawvideo` inputs would need inherited
        // descriptors `std::process` does not portably pass. A real
        // cross-platform divergence, bought for under a millisecond a cue.
        for (index, cue) in spec.cues.iter().enumerate() {
            let image = caption::render_cue(&cue.text, spec.theme, spec.placement, output);
            let path = temporary.with_extension(format!("cap{index:02}.rgba"));
            // Partially written bands are already covered: this returns Err and
            // the whole struct drops, taking every file with it.
            std::fs::write(&path, image.canvas.bytes()).map_err(|source| MediaError::Io {
                doing: "writing a subtitle band",
                path: path.clone(),
                source,
            })?;
            captions.bands.push(Band {
                path,
                width: image.canvas.width(),
                height: image.canvas.height(),
                y: image.y,
                start: cue.start,
                end: cue.end,
            });
        }
        Ok(captions)
    }

    fn is_empty(&self) -> bool {
        self.bands.is_empty()
    }

    /// The overlay half of the filter graph, chained onto `input`.
    ///
    /// Every band goes on at `x=0` because every band is the full frame width,
    /// which is what keeps this a position and not a layout calculation.
    ///
    /// The window is `gte(t,start)*lt(t,end)` rather than `between(t,start,end)`
    /// because `between` is closed at both ends: two consecutive cues would
    /// both be enabled on the frame they share, and since their bands differ in
    /// height the earlier one would show under the later one for exactly one
    /// frame. Half-open windows tile.
    ///
    /// **And the window is stated in frames, half a frame early (D-214).** A
    /// cue is on from the first frame at or after its start to the last frame
    /// before its end — [`first_frame_at`], whole numbers — and each edge is
    /// written as the instant half a frame *before* the frame it means. It
    /// used to be written as the cue's own time, which asks FFmpeg whether
    /// frame 111's `111 x (1/30)` is at least `3.700`: in floating point it is
    /// `3.6999999999999997`, and it is not. So a cue starting exactly on a
    /// frame appeared on that frame or the next, by rounding — at 30 fps on
    /// the next for frames 111, 207, 222 and 237 of the first ten seconds, and
    /// on time for the rest. Measured on a 965-cue film: the one cue that
    /// started at exactly 3.700 s was a frame late. Rare while a cue's time
    /// was a share of the characters and met a frame by accident; a cue timed
    /// on a pause starts on a hundredth of a second, and at 30 fps one in ten
    /// of those is a frame's own time.
    fn graph(&self, first_input: usize, fps: u32) -> String {
        let mut graph = String::new();
        for (index, band) in self.bands.iter().enumerate() {
            let from = if index == 0 {
                "[vbase]".to_string()
            } else {
                format!("[vcap{}]", index - 1)
            };
            let to = if index == self.bands.len() - 1 {
                "[v]".to_string()
            } else {
                format!("[vcap{index}]")
            };
            // The single quotes are FFmpeg's, not a shell's — there is no shell
            // (D-011). They are what stops FFmpeg's own parser from reading the
            // commas inside `gte(t,...)` as filter separators.
            graph.push_str(&format!(
                "{from}[{input}:v]overlay=x=0:y={y}:enable='gte(t,{start:.6})*lt(t,{end:.6})'{to};",
                input = first_input + index,
                y = band.y,
                start = half_a_frame_before(first_frame_at(band.start, fps), fps),
                end = half_a_frame_before(first_frame_at(band.end, fps), fps),
            ));
        }
        graph
    }
}

/// The first frame at or after `seconds`, counted from the scene's first.
///
/// From the time **as the cache key holds it** — to the millisecond (D-043) —
/// and in whole numbers, so the frame a cue starts on is a fact about the cue
/// and not about how a binary fraction rounds.
fn first_frame_at(seconds: f64, fps: u32) -> u64 {
    if !seconds.is_finite() || seconds <= 0.0 {
        return 0;
    }
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let milliseconds = (seconds * 1000.0).round() as u64;
    (milliseconds * u64::from(fps)).div_ceil(1000)
}

/// The instant half a frame before `frame`, in seconds — which every frame
/// from `frame` on is safely after, and every earlier one safely before.
fn half_a_frame_before(frame: u64, fps: u32) -> f64 {
    #[allow(clippy::cast_precision_loss)]
    let frame = frame as f64;
    (frame - 0.5) / f64::from(fps)
}

/// Render one scene, validate it, and move it into place.
///
/// # Errors
///
/// Any [`MediaError`]. In particular [`MediaError::ProfileMismatch`] when the
/// rendered segment does not match [`SegmentProfile`] — which is the D-041
/// gate, and the reason the destination path stays empty until it passes.
pub fn render_scene(
    tools: &Tools,
    request: &SceneRequest,
    cancel: &Cancel,
    log: &dyn Diagnostics,
    on_progress: &mut dyn FnMut(Progress),
) -> Result<RenderedScene, MediaError> {
    match render_scene_inner(tools, request, cancel, log, on_progress) {
        Ok(rendered) => Ok(rendered),
        Err(error) => {
            // Recorded here, once, at the boundary — so that every failure
            // reaches the diagnostics bundle whatever path produced it, and no
            // individual call site has to remember to log.
            log.record(
                &Event::error("render", "scene failed")
                    .with("scene_index", request.scene_index.to_string())
                    .with("image", request.image.display().to_string())
                    .with("audio", request.audio.display().to_string())
                    .with("out", request.out.display().to_string())
                    .with("detail", error.to_string()),
            );
            Err(error)
        }
    }
}

fn render_scene_inner(
    tools: &Tools,
    request: &SceneRequest,
    cancel: &Cancel,
    log: &dyn Diagnostics,
    on_progress: &mut dyn FnMut(Progress),
) -> Result<RenderedScene, MediaError> {
    // 1. Measure. Audio duration is authoritative and it is measured on the
    //    normalized artifact, never estimated and never read from a header
    //    (D-021). Both probes are time-bounded from the first call.
    let image_probe = probe::probe(tools, &request.image, DEFAULT_PROBE_TIMEOUT)?;
    let source = image_probe.source_geometry()?;

    let audio_probe = probe::probe(tools, &request.audio, DEFAULT_PROBE_TIMEOUT)?;
    let narration = audio_probe
        .audio_duration()
        .ok_or_else(|| MediaError::UnusableInput {
            path: request.audio.clone(),
            detail: "carries no usable audio duration — an empty, truncated, or \
                     non-audio file cannot drive a scene (D-021)"
                .into(),
        })?;

    let fps = request.output.fps();
    let frames = timing::frames_for_duration(narration, fps);
    let duration = timing::duration_for_frames(frames, fps);
    let pad = timing::pad_seconds(narration, frames, fps);

    // 2. Decide the move. Seeded from stable identity so a re-render is
    //    byte-identical and the cache stays warm (D-035, D-043).
    let motion = match request.motion {
        Some(motion) => motion,
        None => {
            let content_hash = hash_file(&request.image)?;
            MotionSpec::seeded(&request.project_id, request.scene_index, &content_hash)
        }
    };

    let filter = build_filter(source, request.output, motion, frames);
    let expected = SegmentProfile::for_output(request.output);

    // The resolved scene, written down before anything expensive happens. When
    // a render is wrong rather than failed, this is the record that says
    // whether the wrongness entered at measurement or at encoding.
    log.record(
        &Event::info("render", "scene resolved")
            .with("scene_index", request.scene_index.to_string())
            .with("image", request.image.display().to_string())
            .with("source", format!("{}x{}", source.width(), source.height()))
            .with("audio", request.audio.display().to_string())
            .with("narration_s", format!("{narration:.6}"))
            .with("frames", frames.to_string())
            .with("duration_s", format!("{duration:.6}"))
            .with("pad_s", format!("{pad:.6}"))
            .with(
                "output",
                format!(
                    "{}x{}@{}",
                    request.output.width(),
                    request.output.height(),
                    fps
                ),
            )
            .with("motion", motion.descriptor())
            .with("motion_seed", format!("{:016x}", motion.seed))
            .with("filter", filter.clone()),
    );

    // 3. Render to a temporary path beside the destination — same directory, so
    //    the move at the end is a rename within one filesystem and therefore
    //    atomic. A temp file in the system temp directory would make it a copy.
    let temporary = partial_path(&request.out);
    ensure_parent(&temporary)?;

    // The caption bands are drawn before FFmpeg starts and deleted when this
    // binding drops, on every path out of this function.
    let captions = Captions::write(request.subtitles.as_ref(), request.output, &temporary)?;
    if !captions.is_empty() {
        log.record(
            &Event::info("render", "subtitles drawn")
                .with("scene_index", request.scene_index.to_string())
                .with("cues", captions.bands.len().to_string()),
        );
    }

    let result = run_ffmpeg(
        tools,
        request,
        &filter,
        frames,
        &expected,
        &temporary,
        &captions,
        cancel,
        log,
        on_progress,
    );

    // 4. Validate before anything downstream can see the file. On any failure
    //    the temporary is removed, so a partial render never survives as
    //    something a later run could mistake for a finished segment.
    let probe = match result.and_then(|()| validate(tools, &temporary, &expected, frames, log)) {
        Ok(probe) => probe,
        Err(error) => {
            let _ = std::fs::remove_file(&temporary);
            return Err(error);
        }
    };

    // 5. Only now does the destination path come into existence.
    move_into_place(&temporary, &request.out)?;

    Ok(RenderedScene {
        path: request.out.clone(),
        frames,
        duration,
        narration,
        pad,
        motion,
        probe,
    })
}

/// Build and run the FFmpeg invocation. Argument vectors only.
#[allow(clippy::too_many_arguments)]
fn run_ffmpeg(
    tools: &Tools,
    request: &SceneRequest,
    filter: &str,
    frames: u32,
    expected: &SegmentProfile,
    temporary: &Path,
    captions: &Captions,
    cancel: &Cancel,
    log: &dyn Diagnostics,
    on_progress: &mut dyn FnMut(Progress),
) -> Result<(), MediaError> {
    let fps = request.output.fps();
    let samples = timing::samples_for_frames(frames, fps);

    // D-022: pad the narration up to the frame grid, never trim the video down
    // to the audio. `apad` extends with silence, `atrim` cuts at an exact
    // sample count rather than a rounded decimal, and `asetpts` rebases the
    // timestamps so the segment starts at zero.
    let audio_chain =
        format!("[1:a]aresample={SAMPLE_RATE},apad,atrim=end_sample={samples},asetpts=N/SR/TB[a]");

    // D-106: the subtitle overlays go *after* the motion chain's own tail, so
    // D-033's `setsar=1` is still the last filter before `format=yuv420p` and
    // D-037's colour pinning is still where it was. `overlay` inherits the
    // frame's SAR and colour properties and changes neither — asserted, not
    // assumed: the profile check in `validate` below reads them back off the
    // finished file (D-041).
    //
    // With no cues this is byte-identical to the graph a project without
    // subtitles produces, which is what makes the cache key honest.
    let graph = if captions.is_empty() {
        format!("[0:v]{filter}[v];{audio_chain}")
    } else {
        // 0 is the still and 1 is the narration, so the bands start at 2.
        format!(
            "[0:v]{filter}[vbase];{overlays}{audio_chain}",
            overlays = captions.graph(2, fps)
        )
    };

    let mut command = FfmpegCommand::new(tools.ffmpeg());
    command
        .args(["-hide_banner", "-nostats", "-loglevel", "warning", "-y"])
        // D-030: a single still, with no `-loop`. The unbounded `-loop 1` form
        // is the five-hour "hang", and it is unreachable from here because
        // nothing in this function can add that flag.
        .input(&request.image)
        .input(&request.audio);

    // One `rawvideo` input per cue. Raw rather than an encoded image because
    // it needs no decoder to be present and no alpha-capable codec to be
    // chosen; the bands are transient files beside the segment, and the
    // largest of them is a few hundred kilobytes.
    for band in &captions.bands {
        command
            .args(["-f", "rawvideo", "-pixel_format", "rgba"])
            .arg("-video_size")
            .arg(format!("{}x{}", band.width, band.height))
            .arg("-framerate")
            .arg(fps.to_string())
            .input(&band.path);
    }

    command
        .arg("-filter_complex")
        .arg(&graph)
        .args(["-map", "[v]", "-map", "[a]"])
        // The frame count, structurally, for the second time.
        .arg("-frames:v")
        .arg(frames.to_string())
        // D-162. `libx264` unless this run explicitly asked for hardware, and
        // the quality flags come with the encoder because only x264 has `-crf`.
        .args(["-c:v", request.encode.encoder.name()])
        .args(
            request
                .encode
                .encoder
                .quality_args(&request.encode.preset, request.encode.crf),
        )
        .args(["-profile:v", "high"])
        .arg("-level:v")
        .arg(expected.video_level.to_string())
        .args(["-c:a", "aac", "-b:a", profile::AUDIO_BITRATE])
        .arg("-ar")
        .arg(SAMPLE_RATE.to_string())
        .arg("-ac")
        .arg(profile::CHANNELS.to_string())
        // Pins the time base so it is a constant rather than a function of the
        // frame rate the operator happened to choose.
        .arg("-video_track_timescale")
        .arg(profile::VIDEO_TIMESCALE.to_string())
        // D-206. The *movie* timescale is where an MP4 states a track's length
        // (its edit list), and FFmpeg's default is 1000: a 119-frame segment,
        // 3.966667 s, was declared 3.966 s. Harmless alone; the concat demuxer
        // starts each scene at the previous one's declared end, so 52 of 800
        // scenes each losing 0.67 ms put a finished 4K film 38 ms short and
        // the film's own assertion refused it. Same clock as the track.
        .arg("-movie_timescale")
        .arg(profile::VIDEO_TIMESCALE.to_string())
        .with_progress()
        .arg(temporary);

    let mut child = command.spawn()?;
    let display = child.display().to_string();

    // Every command executed, recorded in a form an operator can paste into a
    // terminal. lossless-cut's LastCommands panel is the pattern: when a render
    // fails at scene 147, the first useful move is to run that exact command by
    // hand, and making someone reconstruct it means they reconstruct it wrong.
    log.record(&Event::info("ffmpeg", "running").with("command", display.clone()));

    loop {
        // Drain progress without blocking, so a cancellation is noticed
        // promptly even on a scene that reports rarely.
        while let Ok(progress) = child.progress().try_recv() {
            on_progress(progress);
        }

        if cancel.is_requested() {
            // D-045: ask, wait, force. Whatever it wrote is a temporary file
            // and gets removed by the caller.
            let finished = child.cancel(CANCEL_GRACE);
            log.record(
                &Event::warn("ffmpeg", "cancelled")
                    .with("command", display.clone())
                    .with("stderr", finished.stderr),
            );
            return Err(MediaError::Cancelled { command: display });
        }

        match child.try_status() {
            Ok(Some(_)) => break,
            Ok(None) => {}
            Err(source) => {
                return Err(MediaError::Spawn {
                    command: display,
                    source,
                });
            }
        }
        std::thread::sleep(Duration::from_millis(20));
    }

    let finished = child.wait()?;
    if !finished.status.success() {
        // Retained raw stderr, not a parser's summary of it: the FFmpeg
        // failures that matter do not always announce themselves at error
        // level, and this is the only copy that will exist later.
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
    }
    finished.ok()?;
    Ok(())
}

/// The D-040/D-041 gate. Everything the profile pins, plus the frame count.
fn validate(
    tools: &Tools,
    path: &Path,
    expected: &SegmentProfile,
    frames: u32,
    log: &dyn Diagnostics,
) -> Result<ProbeResult, MediaError> {
    // Counted, not declared. A container's frame count is metadata; this
    // decodes the file and reports what is actually in it — so the time it
    // takes is the length of the segment, not the size of its header, and the
    // ceiling is derived from the frames we are about to make it read (D-096).
    let probe = probe::probe_counting_frames(tools, path, probe::counting_timeout(frames))?;

    if let Err(mismatches) = profile::assert_matches_profile(expected, &probe) {
        // Each field on its own record, so a bundle can be scanned for "which
        // field went wrong" across a whole batch rather than read line by line.
        for mismatch in &mismatches {
            log.record(
                &Event::error("profile", "segment field does not match")
                    .with("path", path.display().to_string())
                    .with("field", mismatch.field)
                    .with("expected", mismatch.expected.clone())
                    .with("actual", mismatch.actual.clone()),
            );
        }
        return Err(MediaError::ProfileMismatch {
            path: path.to_path_buf(),
            mismatches,
        });
    }

    let actual = probe.video().and_then(|v| v.nb_read_frames);
    if actual != Some(u64::from(frames)) {
        return Err(MediaError::ProfileMismatch {
            path: path.to_path_buf(),
            mismatches: vec![profile::Mismatch {
                field: "nb_read_frames",
                expected: frames.to_string(),
                actual: actual.map_or_else(|| "<uncounted>".to_string(), |v| v.to_string()),
            }],
        });
    }

    Ok(probe)
}

/// Stable content hash of a file, for the motion seed and the cache key.
///
/// Content, never the path (D-043): moving a file must not re-roll its motion,
/// and `Automated-Video-Generator`'s path-keyed asset cache is the mistake this
/// avoids. With BYOK a cache miss costs the operator money, so this is a
/// correctness requirement rather than an optimisation.
pub fn hash_file(path: &Path) -> Result<String, MediaError> {
    use std::io::Read;

    // Streamed, not read whole (D-126). A still can be a 400 MB scan, and
    // there is no reason for the whole of one to be resident to hash it.
    // `spoonstill-app` had already written this loop for the film path; having
    // it twice meant two functions that must agree on the cache key, and only
    // one of them bounded.
    let mut file = std::fs::File::open(path).map_err(|source| MediaError::Io {
        doing: "reading",
        path: path.to_path_buf(),
        source,
    })?;
    let mut hash = spoonstill_core::hash::Fnv1a::new();
    let mut buffer = vec![0_u8; 64 * 1024];
    loop {
        let read = file.read(&mut buffer).map_err(|source| MediaError::Io {
            doing: "reading",
            path: path.to_path_buf(),
            source,
        })?;
        if read == 0 {
            break;
        }
        hash.write(&buffer[..read]);
    }
    Ok(format!("{:016x}", hash.finish()))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// **The Windows rule for D-106, pinned.**
    ///
    /// A caption band reaches FFmpeg as an *input*, never as a path inside the
    /// filter graph. That is the whole reason this design works on both
    /// platforms (D-071): a filter graph is one string that FFmpeg parses
    /// itself, where `:` separates options, `,` separates filters and `\`
    /// escapes — so `C:\Users\vijay\project\.seg.cap00.rgba` is not a path
    /// FFmpeg can be made to read, it is a syntax error with a drive letter in
    /// it. The `subtitles=filename=` filter has exactly this problem, and
    /// working around it is the tax every tool that burns ASS subtitles pays.
    ///
    /// We do not pay it, and this test is what keeps it that way.
    #[test]
    fn no_path_ever_enters_the_filter_graph() {
        // Fictional paths, deliberately hostile in both platforms' idioms.
        // `Captions::drop` removes them, which for a path that does not exist
        // is the no-op it is written to be.
        let captions = Captions {
            bands: vec![
                Band {
                    path: PathBuf::from(r"C:\Users\a b\.seg.partial-1-0.cap00.rgba"),
                    width: 1920,
                    height: 140,
                    y: 880,
                    start: 0.0,
                    end: 1.5,
                },
                Band {
                    path: PathBuf::from("/home/a b/it's a 'project'/.seg.cap01.rgba"),
                    width: 1920,
                    height: 96,
                    y: 900,
                    start: 1.5,
                    end: 3.0,
                },
            ],
        };
        let graph = captions.graph(2, 30);

        for forbidden in ["rgba", "C:", "/home", "a b", "it's", "\\"] {
            assert!(
                !graph.contains(forbidden),
                "a path reached the filter graph ({forbidden:?}): {graph}"
            );
        }
        // What it does carry: input indices and numbers.
        assert!(
            graph.contains("[2:v]") && graph.contains("[3:v]"),
            "{graph}"
        );
        assert!(
            graph.contains("y=880") && graph.contains("y=900"),
            "{graph}"
        );
    }

    /// Half-open windows, so two consecutive cues never both draw on the frame
    /// they share. `between()` is closed at both ends and would.
    #[test]
    fn the_overlay_chain_tiles_and_ends_at_the_video_label() {
        let captions = Captions {
            bands: vec![
                Band {
                    path: PathBuf::from("a"),
                    width: 8,
                    height: 4,
                    y: 10,
                    start: 0.0,
                    end: 1.5,
                },
                Band {
                    path: PathBuf::from("b"),
                    width: 8,
                    height: 4,
                    y: 12,
                    start: 1.5,
                    end: 3.0,
                },
                Band {
                    path: PathBuf::from("c"),
                    width: 8,
                    height: 4,
                    y: 14,
                    start: 3.0,
                    end: 4.25,
                },
            ],
        };
        let graph = captions.graph(2, 30);

        assert!(graph.starts_with("[vbase][2:v]overlay="), "{graph}");
        // Frames 45 to 89 at 30 fps, each edge half a frame early.
        assert!(
            graph.contains("enable='gte(t,1.483333)*lt(t,2.983333)'"),
            "the middle cue's window is not half-open: {graph}"
        );
        // The first cue starts with the scene: on from before the first frame.
        assert!(
            graph.contains("enable='gte(t,-0.016667)*lt(t,1.483333)'"),
            "{graph}"
        );
        assert!(
            graph.contains("[v];") && graph.ends_with("[v];"),
            "the chain must end at the label the render maps: {graph}"
        );
        assert_eq!(graph.matches("overlay=").count(), 3, "{graph}");
        // Each overlay feeds the next, and only the last is [v].
        assert_eq!(graph.matches("[vcap").count(), 4, "{graph}");
    }

    /// D-214. The frame a cue starts on is counted, not compared: a cue at
    /// exactly 3.700 s starts on frame 111 at 30 fps, and one a millisecond
    /// later on frame 112 — at every frame rate this renders, and for every
    /// frame of a long scene.
    #[test]
    fn a_cue_starts_on_the_first_frame_at_or_after_its_time() {
        assert_eq!(first_frame_at(0.0, 30), 0);
        assert_eq!(first_frame_at(1.300, 30), 39);
        assert_eq!(first_frame_at(1.301, 30), 40);
        assert_eq!(first_frame_at(1.299, 30), 39);
        assert_eq!(first_frame_at(1.660, 30), 50);
        // The four frames of the first ten seconds whose own time, as FFmpeg
        // computes it, is a hair *below* the same time written in milliseconds.
        for (frame, seconds) in [(111u64, 3.7), (207, 6.9), (222, 7.4), (237, 7.9)] {
            #[allow(clippy::cast_precision_loss)]
            let as_computed = frame as f64 * (1.0 / 30.0);
            assert!(as_computed < seconds, "{frame}: {as_computed}");
            assert_eq!(first_frame_at(seconds, 30), frame);
        }
        assert_eq!(first_frame_at(2.0, 24), 48);
        assert_eq!(first_frame_at(2.001, 24), 49);
        assert_eq!(first_frame_at(-1.0, 30), 0);
        assert_eq!(first_frame_at(f64::NAN, 30), 0);

        // The edge written for frame `f` separates `f - 1` from `f` whatever
        // the last bit of either product is: half a frame is sixteen
        // milliseconds, and rounding moves a timestamp by a femtosecond.
        for fps in [24u32, 25, 30, 60] {
            for frame in 1..=20_000u64 {
                let edge = half_a_frame_before(frame, fps);
                #[allow(clippy::cast_precision_loss)]
                let (before, at) = (
                    (frame - 1) as f64 * (1.0 / f64::from(fps)),
                    frame as f64 * (1.0 / f64::from(fps)),
                );
                assert!(before < edge && edge < at, "{frame} at {fps} fps");
            }
        }
    }

    /// No cues is no graph at all, which is what makes a subtitle-less scene
    /// byte-identical to one rendered before this feature existed.
    #[test]
    fn no_cues_is_no_overlay_chain() {
        let captions = Captions { bands: Vec::new() };
        assert!(captions.is_empty());
        assert_eq!(captions.graph(2, 30), "");
    }

    /// D-036 defaults, pinned. Changing these invalidates every cached segment
    /// and belongs in decisions.md.
    #[test]
    fn encoder_defaults_are_the_recorded_ones() {
        let e = EncodeSettings::default();
        assert_eq!(e.preset, "medium");
        assert_eq!(e.crf, 18);
    }

    #[test]
    fn cancellation_is_observable_across_clones() {
        let cancel = Cancel::new();
        let handle = cancel.clone();
        assert!(!cancel.is_requested());
        handle.request();
        assert!(cancel.is_requested());
    }

    /// D-043: identical bytes at different paths must hash identically, and
    /// different bytes must not.
    #[test]
    fn content_hashing_ignores_the_path() {
        let dir = std::env::temp_dir().join(format!("spoonstill-hash-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let a = dir.join("a.bin");
        let b = dir.join("b.bin");
        let c = dir.join("c.bin");
        std::fs::write(&a, b"same bytes").unwrap();
        std::fs::write(&b, b"same bytes").unwrap();
        std::fs::write(&c, b"other bytes").unwrap();

        assert_eq!(hash_file(&a).unwrap(), hash_file(&b).unwrap());
        assert_ne!(hash_file(&a).unwrap(), hash_file(&c).unwrap());

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A missing file must name itself rather than surface as a bare io error.
    #[test]
    fn hashing_a_missing_file_names_it() {
        let err = hash_file(Path::new("/nonexistent/scene-42.jpg")).unwrap_err();
        assert!(err.to_string().contains("scene-42.jpg"), "{err}");
    }
}
