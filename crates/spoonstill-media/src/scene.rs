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

use spoonstill_core::captions::{Highlight, SubtitleSpec, drawn_words};
use spoonstill_core::diagnostics::{Diagnostics, Event};
use spoonstill_core::motion::final_frame_filter;
use spoonstill_core::transition::{Transition, held_frame};
use spoonstill_core::{
    Fit, MotionSpec, OutputSpec, SAMPLE_RATE, SourceGeometry, build_filter, timing,
};

use crate::atomic::{ensure_parent, move_into_place, partial_path};
use crate::caption;
use crate::command::{FfmpegCommand, Progress};
use crate::error::MediaError;
use crate::hardware::VideoEncoder;
use crate::living::{Drawer, LivingShot};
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
    /// What a still that is not the output's shape becomes (D-240): this
    /// scene's, and the outgoing one a transition starts from.
    pub fit: Fit,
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
    /// The cut into this scene, drawn over its first frames (D-221). `None`
    /// is a plain cut, and leaves the graph exactly what it was before
    /// transitions existed — which is what keeps every cached segment of a
    /// film that never asked for one.
    pub transition: Option<TransitionIn>,
    /// The living picture (D-225): its depth map and how it travels. With a
    /// planned Recap shot, the frames are drawn by spoonstill instead of by
    /// `zoompan`; `None` leaves the graph exactly what it was.
    pub living: Option<LivingShot>,
    /// Pre-measured source geometry, when the caller has already probed the
    /// still during project validation. `None` probes the still here.
    pub source_geometry: Option<SourceGeometry>,
    /// Pre-measured normalized narration duration in seconds, when the caller
    /// just resolved and measured the audio artifact. `None` probes the audio
    /// file here.
    pub narration_duration: Option<f64>,
}

/// How a scene is cut into (D-221).
#[derive(Debug, Clone, PartialEq)]
pub struct TransitionIn {
    /// Which effect.
    pub kind: Transition,
    /// How many of the scene's first frames it takes.
    pub frames: u32,
    /// The outgoing scene, when the effect is drawn from its last frame.
    pub previous: Option<PreviousShot>,
}

/// What the outgoing scene's last frame is made from: its still, how that
/// measured, and its move — the frame is drawn again here rather than taken
/// from the previous segment, so the two still render side by side.
#[derive(Debug, Clone, PartialEq)]
pub struct PreviousShot {
    /// The outgoing scene's still.
    pub image: PathBuf,
    /// How it measured, for the same square-pixel and cover-fit steps.
    pub geometry: SourceGeometry,
    /// Its move, whose end is the frame held.
    pub motion: MotionSpec,
    /// Its living picture, when its frames were drawn by spoonstill (D-225):
    /// the frame held is then drawn the same way, or the cut would jump.
    pub living: Option<LivingShot>,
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
            fit: Fit::default(),
            motion: None,
            project_id: "single-scene".to_string(),
            scene_index: 0,
            encode: EncodeSettings::default(),
            subtitles: None,
            transition: None,
            living: None,
            source_geometry: None,
            narration_duration: None,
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
    /// A word-timed theme's whole scene, as one stream (D-220). When there
    /// is one there are no bands.
    track: Option<Track>,
}

/// Every moment of a scene's word-timed captions — each change of lit word,
/// each frame of a cue popping in, each gap — as the frames of one `rawvideo`
/// stream, and the frame of the scene each is shown from (D-220).
///
/// **One input and one `overlay` however many words**, where a band per
/// moment would be a hundred inputs for a long scene. Every picture is the
/// same size — the smallest box holding all of them — because a raw stream's
/// frames are; `setpts` moves each to the frame it belongs on, and `overlay`
/// holds it until the next arrives.
struct Track {
    path: PathBuf,
    width: u32,
    height: u32,
    x: u32,
    y: u32,
    /// The scene frame each picture is shown from, strictly increasing, the
    /// first always 0.
    from: Vec<u64>,
}

/// What one moment of a word-timed scene draws: the cue, its lit word, and
/// its size while popping in (as bits, so a moment can be compared and
/// hashed). `None` is nothing at all.
type Moment = Option<(usize, Option<usize>, u64)>;

impl Track {
    /// Work out every moment, draw each different one once, and write the
    /// stream beside `temporary`. `None` when nothing in the scene is shown.
    fn write(
        spec: &SubtitleSpec,
        highlight: &Highlight,
        output: OutputSpec,
        temporary: &Path,
    ) -> Result<Option<Track>, MediaError> {
        let fps = output.fps();
        let moments = moments(spec, highlight, fps);
        if moments.iter().all(|(_, moment)| moment.is_none()) {
            return Ok(None);
        }

        let mut drawn: std::collections::HashMap<(usize, Option<usize>, u64), caption::WordsImage> =
            std::collections::HashMap::new();
        for (_, moment) in &moments {
            let Some((cue, lit, scale)) = *moment else {
                continue;
            };
            drawn.entry((cue, lit, scale)).or_insert_with(|| {
                let cue = &spec.cues[cue];
                let written: Vec<&str> = if cue.words.is_empty() {
                    cue.text.split_whitespace().collect()
                } else {
                    cue.words.iter().map(|word| word.text.as_str()).collect()
                };
                caption::render_words(
                    &drawn_words(&written, highlight),
                    lit,
                    f64::from_bits(scale),
                    spec.theme,
                    spec.placement,
                    output,
                )
            });
        }

        // The smallest box on the frame that holds every picture.
        let (frame_w, frame_h) = (i64::from(output.width()), i64::from(output.height()));
        let left = drawn
            .values()
            .map(|image| image.x)
            .min()
            .unwrap_or(0)
            .clamp(0, frame_w);
        let top = drawn
            .values()
            .map(|image| image.y)
            .min()
            .unwrap_or(0)
            .clamp(0, frame_h);
        let right = drawn
            .values()
            .map(|image| image.x + i64::from(image.canvas.width()))
            .max()
            .unwrap_or(0)
            .clamp(left, frame_w);
        let bottom = drawn
            .values()
            .map(|image| image.y + i64::from(image.canvas.height()))
            .max()
            .unwrap_or(0)
            .clamp(top, frame_h);
        if right <= left || bottom <= top {
            return Ok(None);
        }
        let (width, height) = ((right - left) as usize, (bottom - top) as usize);

        let path = temporary.with_extension("words.rgba");
        let failed = |source| MediaError::Io {
            doing: "writing the word-timed subtitles",
            path: path.clone(),
            source,
        };
        let file = std::fs::File::create(&path).map_err(failed)?;
        let mut out = std::io::BufWriter::with_capacity(1 << 20, file);
        let mut picture = vec![0u8; width * height * 4];
        for (_, moment) in &moments {
            picture.fill(0);
            if let Some(key) = moment {
                let image = &drawn[key];
                let (w, h) = (image.canvas.width() as i64, image.canvas.height() as i64);
                let bytes = image.canvas.bytes();
                for row in 0..h {
                    let y = image.y + row - top;
                    if !(0..height as i64).contains(&y) {
                        continue;
                    }
                    let from_x = (left - image.x).clamp(0, w);
                    let to_x = (right - image.x).clamp(0, w);
                    if to_x <= from_x {
                        continue;
                    }
                    let source = ((row * w + from_x) * 4) as usize..((row * w + to_x) * 4) as usize;
                    let at = ((y as usize * width) + (image.x + from_x - left) as usize) * 4;
                    picture[at..at + source.len()].copy_from_slice(&bytes[source]);
                }
            }
            std::io::Write::write_all(&mut out, &picture).map_err(failed)?;
        }
        std::io::Write::flush(&mut out).map_err(failed)?;

        Ok(Some(Track {
            path,
            width: width as u32,
            height: height as u32,
            x: left as u32,
            y: top as u32,
            from: moments.iter().map(|(frame, _)| *frame).collect(),
        }))
    }

    /// The `setpts` expression that puts picture `N` on its frame: a sum of
    /// steps, `F0 + (N>=1)*(F1-F0) + ...`, in the stream's own time base of
    /// one frame.
    fn timestamps(&self) -> String {
        let mut expression = self.from.first().copied().unwrap_or(0).to_string();
        for (index, pair) in self.from.windows(2).enumerate() {
            expression.push_str(&format!("+gte(N,{})*{}", index + 1, pair[1] - pair[0]));
        }
        expression
    }
}

/// Every moment of a word-timed scene, in frames: from which frame on each
/// thing is drawn (D-220).
///
/// A cue is drawn from its first frame to the frame before its end. Inside it
/// the picture changes on each frame of its pop and on the first frame of each
/// word, and the lit word is the last one whose first frame has come. Frames
/// are counted by [`first_frame_at`], the rule every other cue's window uses,
/// so a word lights on the same frame a cue of its own would appear on.
fn moments(spec: &SubtitleSpec, highlight: &Highlight, fps: u32) -> Vec<(u64, Moment)> {
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let pop_frames = (highlight.pop_seconds * f64::from(fps)).ceil().max(0.0) as u64;
    let mut moments: Vec<(u64, Moment)> = vec![(0, None)];
    let lights = highlight.lights(spec.theme.style().fill);
    for (index, cue) in spec.cues.iter().enumerate() {
        let first = first_frame_at(cue.start, fps);
        let end = first_frame_at(cue.end, fps);
        if end <= first {
            continue;
        }
        // A theme that lights no word draws one picture a cue (D-222).
        let lit_from: Vec<u64> = if lights {
            cue.words
                .iter()
                .map(|word| first_frame_at(word.start, fps).max(first))
                .collect()
        } else {
            Vec::new()
        };
        let mut changes: Vec<u64> = (first..first + pop_frames).collect();
        changes.push(first);
        changes.extend(lit_from.iter().copied());
        // A revealing line pops each word as it arrives, not the cue.
        if highlight.reveal {
            for from in &lit_from {
                changes.extend(*from..*from + pop_frames);
            }
        }
        changes.retain(|frame| (first..end).contains(frame));
        changes.sort_unstable();
        changes.dedup();
        for frame in changes {
            let lit = (!lit_from.is_empty()).then(|| {
                lit_from
                    .iter()
                    .rposition(|from| *from <= frame)
                    .unwrap_or(0)
            });
            let since = match (highlight.reveal, lit) {
                (true, Some(newest)) => lit_from[newest],
                _ => first,
            };
            #[allow(clippy::cast_precision_loss)]
            let age = (frame - since) as f64 / f64::from(fps);
            moments.push((frame, Some((index, lit, highlight.pop(age).to_bits()))));
        }
        moments.push((end, None));
    }
    // A later moment on the same frame replaces an earlier one — a cue's end
    // is the next one's start — and a moment that draws what is already
    // there is no change.
    let mut kept: Vec<(u64, Moment)> = Vec::with_capacity(moments.len());
    for (frame, moment) in moments {
        if let Some(last) = kept.last_mut()
            && last.0 == frame
        {
            last.1 = moment;
        } else {
            kept.push((frame, moment));
        }
    }
    kept.dedup_by(|later, earlier| later.1 == earlier.1);
    kept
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
        if let Some(track) = &self.track {
            let _ = std::fs::remove_file(&track.path);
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
        let mut captions = Captions {
            bands: Vec::new(),
            track: None,
        };
        let Some(spec) = spec else {
            return Ok(captions);
        };
        if let Some(highlight) = spec.theme.highlight() {
            // The file is created before anything can fail inside `write`, so
            // a failure leaves a partial track for `Drop` to find: hold the
            // path first.
            captions.track =
                Track::write(spec, &highlight, output, temporary).inspect_err(|_| {
                    let _ = std::fs::remove_file(temporary.with_extension("words.rgba"));
                })?;
            return Ok(captions);
        }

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
        self.bands.is_empty() && self.track.is_none()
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
        if let Some(track) = &self.track {
            // The quotes are FFmpeg's, for the commas inside `gte(N,...)`.
            return format!(
                "[{first_input}:v]setpts='{steps}'[words];[vbase][words]overlay=x={x}:y={y}:eof_action=repeat[v];",
                steps = track.timestamps(),
                x = track.x,
                y = track.y,
            );
        }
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
        // Not a failure: a stopped render is not something to look into, and
        // the child's own row already says it was cancelled (D-238).
        Err(error) if error.was_stopped() => Err(error),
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
    //    (D-021). When the project pipeline has already probed the still and
    //    the normalized audio artifact, reusing those measurements saves two
    //    `ffprobe` process spawns per scene; standalone calls still probe
    //    with the same bounded timeout.
    let source = match request.source_geometry {
        Some(geometry) => geometry,
        None => {
            probe::probe_still(tools, &request.image, DEFAULT_PROBE_TIMEOUT)?.source_geometry()?
        }
    };

    let narration = match request.narration_duration {
        Some(seconds) if seconds.is_finite() && seconds > 0.0 => seconds,
        _ => {
            let audio_probe = probe::probe(tools, &request.audio, DEFAULT_PROBE_TIMEOUT)?;
            audio_probe
                .audio_duration()
                .ok_or_else(|| MediaError::UnusableInput {
                    path: request.audio.clone(),
                    detail: "carries no usable audio duration — an empty, truncated, or \
                             non-audio file cannot drive a scene (D-021)"
                        .into(),
                })?
        }
    };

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

    // D-225: a living picture's frames are drawn here; anything that stops
    // them being drawn costs the living move, never the scene.
    let drawer = match (&request.living, motion.camera, motion.shot) {
        (Some(living), spoonstill_core::motion::Camera::Recap, Some(shot)) => {
            match Drawer::new(
                tools,
                &request.image,
                source,
                request.output,
                request.fit,
                motion,
                shot,
                living,
                frames,
            ) {
                Ok(drawer) => Some(drawer),
                Err(error) => {
                    log.record(
                        &Event::warn("render", "living picture not drawn")
                            .with("scene_index", request.scene_index.to_string())
                            .with("detail", error.to_string()),
                    );
                    None
                }
            }
        }
        _ => None,
    };
    let filter = if drawer.is_some() {
        spoonstill_core::motion::drawn_frames_filter(request.output, "c")
    } else {
        build_filter(source, request.output, request.fit, motion, frames)
    };
    let expected = SegmentProfile::for_output(request.output);

    // The resolved scene, written down before anything expensive happens. When
    // a render is wrong rather than failed, this is the record that says
    // whether the wrongness entered at measurement or at encoding.
    let mut resolved = Event::info("render", "scene resolved");
    // D-221: which cut opens the scene, and over how many frames.
    if let Some(cut) = &request.transition {
        resolved = resolved.with(
            "transition",
            format!("{}/{}", cut.kind.as_str(), cut.frames),
        );
    }
    log.record(
        &resolved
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
            .with(
                "living",
                match (&drawer, &request.living) {
                    (Some(d), Some(l)) => {
                        format!("{} canvas={:.3}", l.living.descriptor(), d.scale())
                    }
                    _ => "off".to_owned(),
                },
            )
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
        // Every cue the scene shows. A word-timed theme draws none of them as
        // a band, so counting bands logged `cues=0` for a scene that had its
        // captions (D-220); its pictures are counted on their own.
        let mut event = Event::info("render", "subtitles drawn")
            .with("scene_index", request.scene_index.to_string())
            .with(
                "cues",
                request
                    .subtitles
                    .as_ref()
                    .map_or(0, |spec| spec.cues.len())
                    .to_string(),
            );
        if let Some(track) = &captions.track {
            event = event.with("word_pictures", track.from.len().to_string());
        }
        log.record(&event);
    }

    // The outgoing shot's last frame, when it was a living one: drawn as its
    // own render drew it, to a raw file beside the segment (D-225).
    let held = held_living_frame(tools, request, &temporary, log);
    let result = run_ffmpeg(
        tools,
        request,
        drawer.as_ref(),
        held.as_ref().map(HeldFrame::path),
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

/// A transition's part of the graph, and the still it reads.
struct Cut<'a> {
    graph: String,
    previous: Option<&'a Path>,
    /// Whether `previous` is a drawn frame, raw, rather than a still (D-225).
    raw: bool,
}

/// A drawn frame on disk for as long as the scene renders.
struct HeldFrame(PathBuf);

impl HeldFrame {
    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for HeldFrame {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// The outgoing living shot's last frame, drawn to a raw file (D-225), or
/// `None` when the cut needs no previous frame or that shot was not living.
/// A frame that cannot be drawn falls back to the still's own last frame.
fn held_living_frame(
    tools: &Tools,
    request: &SceneRequest,
    temporary: &Path,
    log: &dyn Diagnostics,
) -> Option<HeldFrame> {
    let transition = request.transition.as_ref()?;
    if !transition.kind.needs_previous() {
        return None;
    }
    let previous = transition.previous.as_ref()?;
    let living = previous.living.as_ref()?;
    let shot = previous.motion.shot?;
    let fps = request.output.fps();
    // The previous shot's own length does not matter: its last frame is the
    // end of its move, which is the same at any length but for the sway,
    // which a planned length of two seconds fixes.
    let frames = 2 * fps;
    let drawn = Drawer::new(
        tools,
        &previous.image,
        previous.geometry,
        request.output,
        request.fit,
        previous.motion,
        shot,
        living,
        frames,
    )
    .and_then(|drawer| {
        let mut frame = vec![0u8; drawer.frame_len()];
        drawer.draw(frames - 1, &mut frame);
        let path = temporary.with_extension("held.yuv");
        std::fs::write(&path, &frame).map_err(|source| MediaError::Io {
            doing: "writing the previous shot's last frame",
            path: path.clone(),
            source,
        })?;
        Ok(HeldFrame(path))
    });
    match drawn {
        Ok(held) => Some(held),
        Err(error) => {
            log.record(
                &Event::warn("render", "living picture not drawn")
                    .with("scene_index", request.scene_index.to_string())
                    .with("detail", format!("the previous shot's last frame: {error}")),
            );
            None
        }
    }
}

/// The filter text for the cut into this scene, from the camera's `[cam]` into
/// `out`, or `None` when the scene simply starts (D-221).
fn transition_graph<'a>(
    request: &'a SceneRequest,
    out: &str,
    held: Option<&'a Path>,
) -> Option<Cut<'a>> {
    let transition = request.transition.as_ref()?;
    let output = request.output;
    let previous = transition
        .previous
        .as_ref()
        .filter(|_| transition.kind.needs_previous());
    let drawn = held.is_some();
    let held_graph = previous.map(|shot| {
        let last = if drawn {
            spoonstill_core::motion::drawn_frames_filter(output, "h")
        } else {
            final_frame_filter(shot.geometry, output, request.fit, shot.motion)
        };
        held_frame(2, &last, transition.frames, output.fps(), "old")
    });
    let drawn_cut = transition.kind.graph(
        transition.frames,
        output.fps(),
        output.height(),
        "cam",
        previous.map(|_| "old"),
        out,
    )?;
    Some(Cut {
        graph: format!("{}{drawn_cut}", held_graph.unwrap_or_default()),
        previous: previous.map(|shot| held.unwrap_or(shot.image.as_path())),
        raw: held.is_some() && previous.is_some(),
    })
}

/// Build and run the FFmpeg invocation. Argument vectors only.
#[allow(clippy::too_many_arguments)]
fn run_ffmpeg(
    tools: &Tools,
    request: &SceneRequest,
    drawer: Option<&Drawer>,
    held: Option<&Path>,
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
    //
    // D-221: a transition goes between the two — after the camera, under the
    // words — and the outgoing still, when it needs one, is input 2.
    let video_out = if captions.is_empty() { "v" } else { "vbase" };
    let cut = transition_graph(request, video_out, held);
    let first_caption = if cut.as_ref().is_some_and(|c| c.previous.is_some()) {
        3
    } else {
        2
    };
    let camera = match &cut {
        Some(cut) => format!("[0:v]{filter}[cam];{}", cut.graph),
        None => format!("[0:v]{filter}[{video_out}];"),
    };
    let graph = if captions.is_empty() {
        format!("{camera}{audio_chain}")
    } else {
        // 0 is the still and 1 is the narration, so the bands start at 2 —
        // or at 3, after a transition's outgoing still.
        format!(
            "{camera}{overlays}{audio_chain}",
            overlays = captions.graph(first_caption, fps)
        )
    };

    let raw_frames = |command: &mut FfmpegCommand| {
        command
            .args(["-f", "rawvideo", "-pixel_format", "yuv420p"])
            .arg("-video_size")
            .arg(format!(
                "{}x{}",
                request.output.width(),
                request.output.height()
            ))
            .arg("-framerate")
            .arg(fps.to_string());
    };
    let mut command = FfmpegCommand::new(tools.ffmpeg());
    command.args(["-hide_banner", "-nostats", "-loglevel", "warning", "-y"]);
    if drawer.is_some() {
        // D-225: the frames, drawn here, on stdin — exactly `frames` of them.
        raw_frames(&mut command);
        command.args(["-i", "pipe:0"]);
    } else {
        // D-030: a single still, with no `-loop`. The unbounded `-loop 1` form
        // is the five-hour "hang", and it is unreachable from here because
        // nothing in this function can add that flag.
        command.input(&request.image);
    }
    command.input(&request.audio);
    // The outgoing still: one picture, decoded once and held by the `loop`
    // filter — no `-loop` here either (D-030). A living shot's is its drawn
    // last frame, raw (D-225).
    if let Some(cut) = cut.as_ref()
        && let Some(previous) = cut.previous.as_ref()
    {
        if cut.raw {
            raw_frames(&mut command);
        }
        command.input(previous);
    }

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
    // The word-timed track: at the scene's own rate, so its time base is one
    // frame and `setpts` speaks in frames (D-220).
    if let Some(track) = &captions.track {
        command
            .args(["-f", "rawvideo", "-pixel_format", "rgba"])
            .arg("-video_size")
            .arg(format!("{}x{}", track.width, track.height))
            .arg("-framerate")
            .arg(fps.to_string())
            .input(&track.path);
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
    let feed = drawer.and_then(|_| child.take_stdin());

    // Every command executed, recorded in a form an operator can paste into a
    // terminal. lossless-cut's LastCommands panel is the pattern: when a render
    // fails at scene 147, the first useful move is to run that exact command by
    // hand, and making someone reconstruct it means they reconstruct it wrong.
    log.record(&Event::info("ffmpeg", "running").with("command", display.clone()));

    // How the wait ended: FFmpeg exited, the render was cancelled, or the
    // child could not be asked.
    enum Waited {
        Exited,
        Cancelled,
        Lost(std::io::Error),
    }
    let waited = std::thread::scope(|scope| {
        // The feeder (D-225): every frame drawn and written, then stdin
        // closed, which is FFmpeg's end of input. It stops early when the
        // render is cancelled or FFmpeg stops reading.
        let feeder = match (drawer, feed) {
            (Some(drawer), Some(mut stdin)) => {
                Some(scope.spawn(move || drawer.stream(&mut stdin, &|| cancel.is_requested())))
            }
            _ => None,
        };
        let waited = loop {
            // Drain progress without blocking, so a cancellation is noticed
            // promptly even on a scene that reports rarely.
            while let Ok(progress) = child.progress().try_recv() {
                on_progress(progress);
            }
            if cancel.is_requested() {
                break Waited::Cancelled;
            }
            match child.try_status() {
                Ok(Some(_)) => break Waited::Exited,
                Ok(None) => {}
                Err(source) => break Waited::Lost(source),
            }
            std::thread::sleep(Duration::from_millis(20));
        };
        if let Some(feeder) = feeder {
            let sent = feeder.join().unwrap_or(0);
            if sent != frames && matches!(waited, Waited::Exited) {
                log.record(
                    &Event::warn("render", "living picture cut short")
                        .with("scene_index", request.scene_index.to_string())
                        .with("frames_sent", sent.to_string())
                        .with("frames", frames.to_string()),
                );
            }
        }
        waited
    });
    match waited {
        Waited::Exited => {}
        Waited::Cancelled => {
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
        Waited::Lost(source) => {
            return Err(MediaError::Spawn {
                command: display,
                source,
            });
        }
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
            track: None,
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
            track: None,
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
        let captions = Captions {
            bands: Vec::new(),
            track: None,
        };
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
