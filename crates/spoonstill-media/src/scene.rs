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
use spoonstill_core::motion::final_frame_filter;
use spoonstill_core::transition::{Transition, held_frame};
use spoonstill_core::{
    Fit, MotionSpec, OutputSpec, SAMPLE_RATE, SourceGeometry, build_filter, timing,
};

use crate::atomic::{ensure_parent, move_into_place, partial_path};
use crate::caption::{self, WordsImage};
use crate::command::{FfmpegCommand, Progress};
use crate::error::MediaError;
use crate::hardware::VideoEncoder;
use crate::living::{Drawer, LivingShot};
use crate::probe::{self, DEFAULT_PROBE_TIMEOUT, ProbeResult};
use crate::profile::{self, SegmentProfile};
use crate::strip::Strip;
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
    /// Where it goes instead when a living picture in it could not be drawn
    /// and stands flat (D-225): a good scene, and not the one that was asked
    /// for, so not to be found again as that one (D-253). `None` is `out`.
    pub stand_in: Option<PathBuf>,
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
    /// What this scene opens with, drawn over its first frames (D-221).
    /// `None` is a plain cut — nearly every one (D-249) — and leaves the graph
    /// exactly what it was before transitions existed: no filter, and no
    /// frame of the scene before.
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

/// What a scene opens with, when it does not simply cut (D-221).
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
            stand_in: None,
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

/// A scene's captions, drawn: every picture they show, in a small video beside
/// the temporary segment, and where on the frame it goes (D-250).
///
/// **One input and one `overlay`, whatever the look and however many words.**
/// The pictures are all one size, the smallest box that holds everything
/// drawn, and the file says when each is up ([`Strip`]), so the command says
/// nothing that grows with the narration.
///
/// The file is removed by [`Drop`], so a failed render, a cancelled render and
/// a panicking one all leave the same nothing behind. It is beside the
/// temporary segment rather than in the system temp directory, for the same
/// reason that is (D-042): one directory, one filesystem, one thing to clean.
struct Captions {
    path: PathBuf,
    place: Place,
    pictures: usize,
}

/// What one moment of a scene's captions draws: the cue, its lit word, and its
/// size while popping in (as bits, so two moments can be compared). `None` is
/// nothing at all.
pub(crate) type Moment = Option<(usize, Option<usize>, u64)>;

/// Every moment of a scene's captions, in frames: from which frame on each
/// thing is drawn (D-220).
///
/// A cue is drawn from its first frame to the frame before its end. In a look
/// timed by the word the picture also changes on each frame of its pop and on
/// the first frame of each word, and the lit word is the last one whose first
/// frame has come. Frames are counted by [`first_frame_at`], so a word lights
/// on the frame a cue of its own would appear on.
pub(crate) fn moments(spec: &SubtitleSpec, fps: u32) -> Vec<(u64, Moment)> {
    let highlight = spec.theme.highlight();
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let pop_frames = highlight.as_ref().map_or(0, |look| {
        (look.pop_seconds * f64::from(fps)).ceil().max(0.0) as u64
    });
    let lights = highlight
        .as_ref()
        .is_some_and(|look| look.lights(spec.theme.style().fill));
    // A phrase is up before it is said (D-248), and until its first word is, no
    // word of it is the one being said.
    let waits = highlight.as_ref().is_some_and(|look| look.is_phrase());
    let reveals = highlight.as_ref().is_some_and(|look| look.reveal);
    let mut moments: Vec<(u64, Moment)> = vec![(0, None)];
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
        if reveals {
            for from in &lit_from {
                changes.extend(*from..*from + pop_frames);
            }
        }
        changes.retain(|frame| (first..end).contains(frame));
        changes.sort_unstable();
        changes.dedup();
        for frame in changes {
            let said = lit_from.iter().rposition(|from| *from <= frame);
            let lit = if waits || lit_from.is_empty() {
                said
            } else {
                Some(said.unwrap_or(0))
            };
            let since = match (reveals, lit) {
                (true, Some(newest)) => lit_from[newest],
                _ => first,
            };
            #[allow(clippy::cast_precision_loss)]
            let age = (frame - since) as f64 / f64::from(fps);
            let scale = highlight.as_ref().map_or(1.0, |look| look.pop(age));
            moments.push((frame, Some((index, lit, scale.to_bits()))));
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

/// A rectangle of the frame, its right and bottom edges not included: where a
/// scene's captions go, no larger than their ink needs, because FFmpeg
/// converts and blends all of it on every frame (D-247).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Place {
    left: i64,
    top: i64,
    right: i64,
    bottom: i64,
}

impl Place {
    /// How far past the ink a caption's box reaches.
    ///
    /// FFmpeg halves a caption's colour to 4:2:0 with a filter a few pixels
    /// wide, so ink at the very edge of its picture would be coloured by the
    /// edge. Eight pixels of nothing round it is what every caption had when
    /// its picture was the whole canvas.
    const ROOM: i64 = 8;

    /// Where on the frame `image` is.
    fn of(image: &WordsImage) -> Place {
        Place {
            left: image.x,
            top: image.y,
            right: image.x + i64::from(image.canvas.width()),
            bottom: image.y + i64::from(image.canvas.height()),
        }
    }

    /// The smallest box holding both.
    fn with(self, other: Place) -> Place {
        Place {
            left: self.left.min(other.left),
            top: self.top.min(other.top),
            right: self.right.max(other.right),
            bottom: self.bottom.max(other.bottom),
        }
    }

    /// The box with [`Self::ROOM`] round it, on the frame, its corners on even
    /// columns and rows. `None` when none of it is on the frame.
    ///
    /// Even because of 4:2:0, where two pixels by two share one colour.
    /// `overlay` moves a picture that starts on an odd column or row back by
    /// one, so a caption laid out on an odd row was burned in a pixel above
    /// where the preview shows it, and a bar meant for the frame's bottom edge
    /// could leave a line of photograph under it. And a picture of odd size has
    /// its colour halved to one sample more than half, which spreads every
    /// sample off its pixels: against the same caption laid over the whole
    /// frame, an odd box is wrong by up to 45 levels of 255 along its edges and
    /// an even one is the same to the bit.
    fn with_room(self, output: OutputSpec) -> Option<Place> {
        // The frame's own sides are even (`OutputSpec`).
        let along = |from: i64, to: i64, end: u32| {
            let on_frame = |at: i64| at.clamp(0, i64::from(end));
            let start = on_frame(from - Self::ROOM);
            let stop = on_frame(to + Self::ROOM);
            (start - start % 2, stop + stop % 2)
        };
        let (left, right) = along(self.left, self.right, output.width());
        let (top, bottom) = along(self.top, self.bottom, output.height());
        (right > left && bottom > top).then_some(Place {
            left,
            top,
            right,
            bottom,
        })
    }

    fn width(self) -> usize {
        (self.right - self.left) as usize
    }

    fn height(self) -> usize {
        (self.bottom - self.top) as usize
    }

    /// Put into `picture` — the pixels of this box, as RGBA — what of `image`
    /// falls in it.
    fn cut_into(self, image: &WordsImage, picture: &mut [u8]) {
        let (w, h) = (
            i64::from(image.canvas.width()),
            i64::from(image.canvas.height()),
        );
        let from = (self.left - image.x).clamp(0, w);
        let to = (self.right - image.x).clamp(0, w);
        if to <= from {
            return;
        }
        let bytes = image.canvas.bytes();
        for row in 0..h {
            let y = image.y + row;
            if !(self.top..self.bottom).contains(&y) {
                continue;
            }
            let source = &bytes[((row * w + from) * 4) as usize..((row * w + to) * 4) as usize];
            let column = (image.x + from - self.left) as usize;
            let at = ((y - self.top) as usize * self.width() + column) * 4;
            picture[at..at + source.len()].copy_from_slice(source);
        }
    }
}

impl Drop for Captions {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

impl Captions {
    /// The most memory a scene's pictures wait in. The box that holds them all
    /// is not known until the last is drawn, and a look timed by the word draws
    /// a dozen a second: this is about ten seconds of the heaviest at 4K. In a
    /// scene with more, the ones past it are drawn a second time.
    const WAITING: usize = 128 << 20;

    /// Draw everything `spec` shows and write it beside `temporary`. `None`
    /// when it shows nothing, which adds no input and no filter — see
    /// [`SceneRequest::subtitles`].
    fn write(
        spec: &SubtitleSpec,
        output: OutputSpec,
        temporary: &Path,
        cancel: &Cancel,
    ) -> Result<Option<Captions>, MediaError> {
        Captions::write_within(Captions::WAITING, spec, output, temporary, cancel)
    }

    fn write_within(
        mut memory: usize,
        spec: &SubtitleSpec,
        output: OutputSpec,
        temporary: &Path,
        cancel: &Cancel,
    ) -> Result<Option<Captions>, MediaError> {
        let moments = moments(spec, output.fps());
        let draw = |moment: &Moment| {
            moment.and_then(|moment| caption::draw_moment(spec, moment, output).trimmed())
        };
        let mut inked: Option<Place> = None;
        let mut waiting: Vec<Option<WordsImage>> = Vec::with_capacity(moments.len());
        for (_, moment) in &moments {
            stopped_before(cancel, "drawing the subtitles")?;
            let image = draw(moment).inspect(|image| {
                let own = Place::of(image);
                inked = Some(inked.map_or(own, |so_far| so_far.with(own)));
            });
            let image = image.filter(|image| image.canvas.bytes().len() <= memory);
            memory -= image.as_ref().map_or(0, |own| own.canvas.bytes().len());
            waiting.push(image);
        }
        let Some(place) = inked.and_then(|inked| inked.with_room(output)) else {
            return Ok(None);
        };

        // Made before the file is, so that a failure part of the way through
        // it takes it away.
        let captions = Captions {
            path: temporary.with_extension("captions.mov"),
            place,
            pictures: moments.len(),
        };
        let failed = |source| MediaError::Io {
            doing: "writing the subtitles",
            path: captions.path.clone(),
            source,
        };
        let size = (place.width(), place.height());
        let mut strip = Strip::create(&captions.path, size, output.fps()).map_err(failed)?;
        let mut picture = vec![0; size.0 * size.1 * 4];
        for ((from, moment), image) in moments.iter().zip(waiting) {
            stopped_before(cancel, "writing the subtitles")?;
            picture.fill(0);
            if let Some(image) = image.or_else(|| draw(moment)) {
                place.cut_into(&image, &mut picture);
            }
            strip.show(*from, &picture).map_err(failed)?;
        }
        strip.finish().map_err(failed)?;
        Ok(Some(captions))
    }

    /// The half of the filter graph that lays them, `input`, over `[vbase]`.
    ///
    /// Each picture is up from its own frame until the next one's, and the last
    /// for as long as the scene goes on. `overlay` inherits the frame's SAR and
    /// colour and changes neither (D-033, D-037).
    fn graph(&self, input: usize) -> String {
        let Place { left, top, .. } = self.place;
        format!("[vbase][{input}:v]overlay=x={left}:y={top}:eof_action=repeat[v];")
    }
}

/// Go no further with a run that has been stopped: `next` is what it was about
/// to do.
fn stopped_before(cancel: &Cancel, next: &str) -> Result<(), MediaError> {
    if cancel.is_requested() {
        return Err(MediaError::Cancelled {
            command: format!("before {next}"),
        });
    }
    Ok(())
}

/// The first frame at or after `seconds`, counted from the scene's first.
///
/// From the time **as the cache key holds it** — to the millisecond (D-043) —
/// and in whole numbers, so the frame a cue starts on is a fact about the cue
/// and not about how a binary fraction rounds.
pub(crate) fn first_frame_at(seconds: f64, fps: u32) -> u64 {
    if !seconds.is_finite() || seconds <= 0.0 {
        return 0;
    }
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let milliseconds = (seconds * 1000.0).round() as u64;
    (milliseconds * u64::from(fps)).div_ceil(1000)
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
    // The scenes a pool has handed out when Stop is pressed each come through
    // here once more.
    stopped_before(cancel, "the scene was started")?;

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
    let mut undrawn = false;
    let drawer = drawn(
        || match (&request.living, motion.camera, motion.shot) {
            (Some(living), spoonstill_core::motion::Camera::Recap, Some(shot)) => Drawer::new(
                tools,
                &request.image,
                source,
                request.output,
                request.fit,
                shot,
                living,
                frames,
            )
            .map(Some),
            _ => Ok(None),
        },
        request,
        log,
        &mut undrawn,
    );
    let filter = if drawer.is_some() {
        spoonstill_core::motion::drawn_frames_filter(request.output)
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

    // The captions are drawn before FFmpeg starts and their file goes when this
    // binding drops, on every path out of this function.
    let captions = match &request.subtitles {
        Some(spec) => Captions::write(spec, request.output, &temporary, cancel)?,
        None => None,
    };
    if let (Some(captions), Some(spec)) = (&captions, &request.subtitles) {
        log.record(
            &Event::info("render", "subtitles drawn")
                .with("scene_index", request.scene_index.to_string())
                .with("cues", spec.cues.len().to_string())
                .with("pictures", captions.pictures.to_string()),
        );
    }

    // The outgoing shot's last frame, when it was a living one: drawn as its
    // own render drew it, to a raw file beside the segment (D-225).
    let held = drawn(
        || held_living_frame(tools, request, &temporary),
        request,
        log,
        &mut undrawn,
    );
    let result = run_ffmpeg(
        tools,
        request,
        drawer.as_ref(),
        held.as_ref().map(HeldFrame::path),
        &filter,
        frames,
        &expected,
        &temporary,
        captions.as_ref(),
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
    let out = request.stand_in.as_ref().filter(|_| undrawn);
    let out = out.unwrap_or(&request.out);
    move_into_place(&temporary, out)?;

    Ok(RenderedScene {
        path: out.clone(),
        frames,
        duration,
        narration,
        pad,
        motion,
        probe,
    })
}

/// A living picture or a frame of one, or `None` when there is none to draw or
/// it could not be drawn, which is logged and marked `undrawn`.
///
/// Tried twice: what stops it is nearly always passing, such as an FFmpeg that
/// was ended because memory ran short.
fn drawn<T>(
    draw: impl Fn() -> Result<Option<T>, MediaError>,
    request: &SceneRequest,
    log: &dyn Diagnostics,
    undrawn: &mut bool,
) -> Option<T> {
    draw().or_else(|_| draw()).unwrap_or_else(|error| {
        log.record(
            &Event::warn("render", "living picture not drawn")
                .with("scene_index", request.scene_index.to_string())
                .with("detail", error.to_string()),
        );
        *undrawn = true;
        None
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
/// For one that cannot be drawn the still's own last frame does.
fn held_living_frame(
    tools: &Tools,
    request: &SceneRequest,
    temporary: &Path,
) -> Result<Option<HeldFrame>, MediaError> {
    let previous = request
        .transition
        .as_ref()
        .filter(|transition| transition.kind.needs_previous())
        .and_then(|transition| transition.previous.as_ref());
    let Some((previous, living, shot)) = previous
        .and_then(|previous| Some((previous, previous.living.as_ref()?, previous.motion.shot?)))
    else {
        return Ok(None);
    };
    // The previous shot's own length does not matter: its last frame is the
    // end of its move, which is the same at any length but for the sway,
    // which a planned length of two seconds fixes.
    let frames = 2 * request.output.fps();
    let drawer = Drawer::new(
        tools,
        &previous.image,
        previous.geometry,
        request.output,
        request.fit,
        shot,
        living,
        frames,
    )?;
    let mut frame = vec![0u8; drawer.frame_len()];
    drawer.draw(frames - 1, &mut frame);
    // Held before it is written, so a disk that fills up part way leaves
    // nothing behind.
    let held = HeldFrame(temporary.with_extension("held.yuv"));
    std::fs::write(held.path(), &frame).map_err(|source| MediaError::Io {
        doing: "writing the previous shot's last frame",
        path: held.path().to_path_buf(),
        source,
    })?;
    Ok(Some(held))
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
            spoonstill_core::motion::drawn_frames_filter(output)
        } else {
            final_frame_filter(shot.geometry, output, request.fit, shot.motion)
        };
        held_frame(2, &last, transition.frames, output.fps(), "old")
    });
    let drawn_cut = transition.kind.graph(
        transition.frames,
        output.fps(),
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
    captions: Option<&Captions>,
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
    let video_out = if captions.is_none() { "v" } else { "vbase" };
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
    // 0 is the still and 1 is the narration, so the captions are input 2 — or
    // 3, after a transition's outgoing still.
    let captioned = captions.map_or_else(String::new, |own| own.graph(first_caption));
    let graph = format!("{camera}{captioned}{audio_chain}");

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

    if let Some(captions) = captions {
        command.args(["-f", "mov"]).input(&captions.path);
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

    // A run stopped while its captions were drawn starts nothing it would have
    // to stop again.
    if cancel.is_requested() {
        return Err(MediaError::Cancelled {
            command: command.display(),
        });
    }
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
                // An FFmpeg fed its frames cannot be asked to stop, because
                // what it would be asked on is where the frames go. Ended
                // before the feeder is waited for: one that has stopped
                // reading, on a disk that has stalled, would hold it (D-250).
                if drawer.is_some() {
                    let _ = child.kill();
                }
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
    use crate::strip::read_back;

    /// A scene's captions, drawn in `dir`.
    fn drawn(spec: &SubtitleSpec, output: OutputSpec, dir: &Path) -> Captions {
        let temporary = dir.join("scene.mp4");
        let written = Captions::write(spec, output, &temporary, &Cancel::new());
        written.expect("written").expect("it shows something")
    }

    /// **The Windows rule for D-106, pinned.**
    ///
    /// A scene's captions reach FFmpeg as an *input*, never as a path inside
    /// the filter graph. That is the whole reason this design works on both
    /// platforms (D-071): a filter graph is one string that FFmpeg parses
    /// itself, where `:` separates options, `,` separates filters and `\`
    /// escapes — so `C:\Users\me\project\.seg.captions.mov` is not a path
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
        for path in [
            r"C:\Users\a b\.seg.partial-1-0.captions.mov",
            "/home/a b/it's a 'project'/.seg.partial-1-0.captions.mov",
        ] {
            let captions = Captions {
                path: PathBuf::from(path),
                place: Place {
                    left: 96,
                    top: 880,
                    right: 1824,
                    bottom: 1020,
                },
                pictures: 2,
            };
            // Two numbers and a place, and nothing else.
            assert_eq!(
                captions.graph(2),
                "[vbase][2:v]overlay=x=96:y=880:eof_action=repeat[v];"
            );
        }
    }

    /// D-250. Every look goes to FFmpeg the same way: a cue is up from its
    /// first frame to the frame before its end, two that follow each other
    /// never share one, and a gap between two is empty.
    #[test]
    fn a_cue_is_up_until_the_next_one_or_until_its_end() {
        use spoonstill_core::captions::{Cue, Placement, SubtitleTheme};

        let cue = |start, end| Cue {
            start,
            end,
            text: "The ferry left early.".to_owned(),
            words: Vec::new(),
            breaks: Vec::new(),
        };
        let spec = SubtitleSpec {
            theme: SubtitleTheme::Classic,
            placement: Placement::Bottom,
            lift: 0.0,
            cues: vec![cue(0.0, 1.5), cue(1.5, 3.0), cue(3.4, 4.25)],
        };
        let shown: Vec<(u64, Option<usize>)> = moments(&spec, 30)
            .into_iter()
            .map(|(from, moment)| (from, moment.map(|(cue, ..)| cue)))
            .collect();
        let wanted = [
            (0, Some(0)),
            (45, Some(1)),
            (90, None),
            (102, Some(2)),
            (128, None),
        ];
        assert_eq!(shown, wanted);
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
    }

    /// D-250. A scene whose pictures do not all fit in memory draws the rest
    /// twice, and writes the same file.
    #[test]
    fn captions_past_the_memory_they_wait_in_are_drawn_the_same() {
        use spoonstill_core::Aspect;
        use spoonstill_core::captions::{Cue, Placement, SpokenWord, SubtitleTheme};

        let dir = std::env::temp_dir().join(format!("spoonstill-memory-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("a folder of its own");
        let words = "The baker carried twenty loaves up the hill.";
        #[allow(clippy::cast_precision_loss)]
        let word = |(index, text): (usize, &str)| SpokenWord {
            text: text.to_owned(),
            start: index as f64 * 0.3,
            end: (index + 1) as f64 * 0.3,
        };
        let cue = Cue {
            start: 0.0,
            end: 2.4,
            text: words.to_owned(),
            words: words.split(' ').enumerate().map(word).collect(),
            breaks: vec![4],
        };
        let spec = SubtitleSpec {
            theme: SubtitleTheme::Reveal,
            placement: Placement::Bottom,
            lift: 0.0,
            cues: vec![cue],
        };
        let output = OutputSpec::new(Aspect::Landscape16x9, 360, 30).expect("a size it renders");
        let write = |memory: usize| {
            let temporary = dir.join(format!("{memory}.mp4"));
            let written = Captions::write_within(memory, &spec, output, &temporary, &Cancel::new())
                .expect("written")
                .expect("captions");
            (
                written.place,
                std::fs::read(&written.path).expect("the file"),
            )
        };
        let all = write(Captions::WAITING);
        // Room for none of them, and for about a third.
        for memory in [0, 1 << 19] {
            assert!(write(memory) == all, "with {memory} bytes to wait in");
        }
        assert_eq!(std::fs::read_dir(&dir).expect("the folder").count(), 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// D-253. What stops a picture being drawn is nearly always passing, so it
    /// is tried twice. Only the second failure costs the scene its living move,
    /// and is written down.
    #[test]
    fn a_living_picture_that_fails_once_is_tried_again() {
        use spoonstill_core::Aspect;
        use spoonstill_core::diagnostics::Event;

        struct Lines(std::sync::atomic::AtomicUsize);
        impl Diagnostics for Lines {
            fn record(&self, _: &Event) {
                self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            }
        }
        let request = SceneRequest::new(
            PathBuf::from("still.jpg"),
            PathBuf::from("narration.wav"),
            PathBuf::from("out.mp4"),
            OutputSpec::new(Aspect::Landscape16x9, 360, 30).expect("a size it renders"),
        );
        for (failures, wanted) in [(0, Some(7)), (1, Some(7)), (2, None)] {
            let (tries, log) = (std::cell::Cell::new(0), Lines(0.into()));
            let mut undrawn = false;
            let draw = || {
                tries.set(tries.get() + 1);
                if tries.get() <= failures {
                    return Err(MediaError::Io {
                        doing: "drawing",
                        path: PathBuf::from("still.jpg"),
                        source: std::io::ErrorKind::OutOfMemory.into(),
                    });
                }
                Ok(Some(7))
            };
            let got = super::drawn(draw, &request, &log, &mut undrawn);
            assert_eq!(got, wanted);
            assert_eq!(undrawn, wanted.is_none(), "after {failures} failures");
            assert_eq!(log.0.into_inner(), usize::from(undrawn));
        }
    }

    /// D-250. After Stop the pool still hands out the scenes it had waiting,
    /// and each of those started an FFmpeg only to end it.
    #[test]
    fn a_scene_that_begins_after_stop_starts_no_program() {
        use spoonstill_core::Aspect;

        let output = OutputSpec::new(Aspect::Landscape16x9, 360, 30).expect("a size it renders");
        let request = SceneRequest::new(
            PathBuf::from("/nowhere/still.jpg"),
            PathBuf::from("/nowhere/narration.wav"),
            std::env::temp_dir().join("never.mp4"),
            output,
        );
        let cancel = Cancel::new();
        cancel.request();
        let error = render_scene(
            &Tools::at("/nowhere/ffmpeg", "/nowhere/ffprobe"),
            &request,
            &cancel,
            &spoonstill_core::diagnostics::Noop,
            &mut |_| {},
        )
        .expect_err("a stopped run renders nothing");
        assert!(error.was_stopped(), "it went on to start one: {error}");
    }

    /// D-247. A caption reaches FFmpeg as a picture no larger than its letters
    /// need, and what lands on the frame is, to the byte, what the same caption
    /// drawn over the whole frame gives. A box an odd number of pixels across,
    /// which is what cropping to the letters alone comes to half the time, is
    /// not: its colour is spread off its pixels.
    #[test]
    fn a_captions_own_box_draws_what_the_whole_frame_would() {
        use spoonstill_core::Aspect;
        use spoonstill_core::captions::{Cue, Placement, SpokenWord, SubtitleTheme};

        let dir = std::env::temp_dir().join(format!("spoonstill-box-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("a folder of its own");
        // One frame of `base` with a picture laid over it, by the graph that
        // lays it over a scene.
        let laid_over = |output: OutputSpec, picture: &[u8], place: Place| -> Vec<u8> {
            let base = dir.join("base.yuv");
            let out = dir.join("out.yuv");
            let (w, h) = (output.width() as usize, output.height() as usize);
            // Every brightness, and every pair of colours, next to each other.
            #[allow(clippy::cast_possible_truncation)]
            let grain = |k: usize| (16 + (k.wrapping_mul(2_654_435_761) >> 7) % 220) as u8;
            std::fs::write(&base, (0..w * h * 3 / 2).map(grain).collect::<Vec<u8>>())
                .expect("a base frame");
            let captions = Captions {
                path: dir.join("picture.mov"),
                place,
                pictures: 1,
            };
            let mut strip =
                Strip::create(&captions.path, (place.width(), place.height()), 30).expect("a file");
            strip.show(0, picture).expect("written");
            strip.finish().expect("finished");
            let mut c = FfmpegCommand::new(Tools::from_env().ffmpeg());
            c.args(["-hide_banner", "-loglevel", "error", "-y"])
                .args(["-f", "rawvideo", "-pix_fmt", "yuv420p", "-s"])
                .arg(format!("{w}x{h}"))
                .input(&base)
                .args(["-f", "mov"])
                .input(&captions.path)
                .arg("-filter_complex")
                .arg(format!("[0:v]null[vbase];{}", captions.graph(1)))
                .args(["-map", "[v]", "-frames:v", "1", "-f", "rawvideo"])
                .args(["-pix_fmt", "yuv420p"])
                .arg(&out);
            let done = c.spawn().and_then(crate::FfmpegChild::wait);
            done.and_then(crate::Finished::ok)
                .expect("one frame is laid over");
            std::fs::read(&out).expect("the frame")
        };

        let words = "The baker carried twenty loaves up the hill.";
        #[allow(clippy::cast_precision_loss)]
        let word = |(index, text): (usize, &str)| SpokenWord {
            text: text.to_owned(),
            start: index as f64 * 0.3,
            end: (index + 1) as f64 * 0.3,
        };
        let cue = Cue {
            start: 0.0,
            end: 3.0,
            text: words.to_owned(),
            words: words.split(' ').enumerate().map(word).collect(),
            breaks: vec![4],
        };
        let (mut compared, mut odd_ones_wrong) = (0, 0);
        for aspect in [Aspect::Landscape16x9, Aspect::Portrait9x16] {
            let output = OutputSpec::new(aspect, 720, 30).expect("a size it renders");
            let whole = Place {
                left: 0,
                top: 0,
                right: i64::from(output.width()),
                bottom: i64::from(output.height()),
            };
            for theme in [
                SubtitleTheme::Classic,
                SubtitleTheme::Pill,
                SubtitleTheme::Glow,
                SubtitleTheme::Episode,
                SubtitleTheme::Reveal,
                SubtitleTheme::Karaoke,
                SubtitleTheme::Follow,
            ] {
                let spec = SubtitleSpec {
                    theme,
                    placement: Placement::Bottom,
                    lift: 0.0,
                    cues: vec![cue.clone()],
                };
                let captions = drawn(&spec, output, &dir);
                let place = captions.place;
                // The picture that is up at frame 45, and the canvas it was
                // cut from.
                let pictures = read_back(&captions.path, (place.width(), place.height()));
                let own = pictures.iter().rfind(|(from, _)| *from <= 45);
                let own = &own.expect("a moment").1;
                let image = caption::shown_at(&spec, 1.5, output).expect("it is up");
                assert!(
                    place.width() * place.height() * 3 < whole.width() * whole.height(),
                    "{theme:?}: {place:?} is hardly smaller than the frame"
                );
                let cut = |place: Place| {
                    let mut picture = vec![0; place.width() * place.height() * 4];
                    place.cut_into(&image, &mut picture);
                    laid_over(output, &picture, place)
                };
                let wanted = cut(whole);
                assert!(
                    laid_over(output, own, place) == wanted,
                    "{theme:?} in {place:?} is not what the whole frame draws"
                );
                compared += 1;
                let odd = Place {
                    right: place.right - 1,
                    ..place
                };
                odd_ones_wrong += usize::from(cut(odd) != wanted);
            }
        }
        assert!(
            odd_ones_wrong > 0,
            "an odd box reads the same, so this comparison sees nothing"
        );
        assert_eq!(compared, 14);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// D-248. The window's preview and the film are the same pictures at the
    /// same moments, for every look: on each frame where the caption changes
    /// and the frame before it, what [`caption::shown_at`] draws is what the
    /// renderer wrote for that frame — the lit word and the pop included.
    #[test]
    fn the_preview_shows_what_the_film_shows_on_every_frame_that_changes() {
        use spoonstill_core::Aspect;
        use spoonstill_core::captions::{Placement, SpokenWord, SubtitleTheme};

        let dir = std::env::temp_dir().join(format!("spoonstill-shown-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("a folder of its own");
        let output = OutputSpec::new(Aspect::Landscape16x9, 360, 30).expect("a size it renders");
        // Two sentences with a second and a half between them.
        let text = "The ferry left early. Nobody saw it go.";
        let starts = [0.31, 0.44, 0.72, 0.97, 2.83, 3.09, 3.27, 3.41];
        let heard: Vec<SpokenWord> = text
            .split(' ')
            .zip(starts)
            .map(|(word, start)| SpokenWord {
                text: word.to_owned(),
                start,
                end: start + 0.1,
            })
            .collect();
        let mut lit_frames = 0;
        for theme in SubtitleTheme::ALL {
            let spec = SubtitleSpec {
                theme,
                placement: Placement::Bottom,
                lift: 0.0,
                cues: caption::cut(text, 4.2, theme, output, Some(&heard), None).cues,
            };
            let captions = drawn(&spec, output, &dir);
            let place = captions.place;
            // Every frame something changes on, and what FFmpeg is given for
            // it.
            let written = read_back(&captions.path, (place.width(), place.height()));
            assert!(written.len() >= 3, "{theme:?}: {}", written.len());
            let changes = written.iter().map(|(from, _)| *from);
            for frame in changes.flat_map(|from| [from.saturating_sub(1), from]) {
                let up = written.iter().rfind(|(from, _)| *from <= frame);
                let (_, picture) = up.expect("every scene starts with something written");
                // The middle of the frame's own time, so that no rounding of
                // the clock is what is being tested.
                #[allow(clippy::cast_precision_loss)]
                let seconds = (frame as f64 + 0.5) / 30.0;
                let mut previewed = vec![0; picture.len()];
                if let Some(image) = caption::shown_at(&spec, seconds, output) {
                    place.cut_into(&image, &mut previewed);
                }
                assert!(
                    previewed == *picture,
                    "{theme:?} at frame {frame}: the preview and the film differ"
                );
                lit_frames += usize::from(theme.highlight().is_some());
            }
        }
        assert!(lit_frames > 200, "{lit_frames}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// No cues is no input and no filter, which is what makes a subtitle-less
    /// scene byte-identical to one rendered before captions existed.
    #[test]
    fn no_cues_is_nothing_to_lay_over_the_scene() {
        use spoonstill_core::Aspect;
        use spoonstill_core::captions::{Placement, SubtitleTheme};

        let output = OutputSpec::new(Aspect::Landscape16x9, 360, 30).expect("a size it renders");
        for theme in SubtitleTheme::ALL {
            let spec = SubtitleSpec {
                theme,
                placement: Placement::Bottom,
                lift: 0.0,
                cues: Vec::new(),
            };
            let nowhere = Path::new("nowhere/scene.mp4");
            let written = Captions::write(&spec, output, nowhere, &Cancel::new());
            assert!(written.expect("nothing to go wrong").is_none(), "{theme:?}");
        }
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
