//! Rendering a whole project: the film (D-040, D-042, D-044).
//!
//! `still render DIR` is this function. It is M1's single scene, multiplied
//! and ordered:
//!
//! ```text
//! import        every problem at once; nothing renders if any of them is an error
//! lock          one render per project at a time
//! audio pool    every scene resolved to (normalized path, measured duration)
//! render pool   every scene rendered to a validated segment, N at a time
//! concat        stream copy, then assert the film's own profile and length
//! ```
//!
//! ## Two pools, not one (D-044)
//!
//! The audio phase is I/O — and at slice 4 it becomes network I/O against a
//! rate-limited API. The render phase is CPU and memory: a 1080p segment peaks
//! near 780 MB (`ffmpeg-findings.md` §10b). Sizing those from one number would
//! mean either starving the network queue or exhausting memory, so they have
//! independent caps and run as separate phases.
//!
//! ## Concurrency changes the timing and nothing else
//!
//! Every scene's move is seeded from stable identity *before* the pool starts
//! (D-035), each worker writes to its own content-addressed segment path, and
//! results are collected in scene order by [`crate::pool`]. So `--jobs 8` and
//! `--jobs 1` produce the same film, byte for byte. That is asserted by the M2
//! gates rather than assumed.
//!
//! ## A failed scene does not discard the finished ones
//!
//! D-042: segments live in `.spoonstill/segments/`, named by content, and each
//! one only gets that name after passing the profile assertion. A run that
//! fails at scene 147 leaves 146 valid segments, and the next run reuses them
//! rather than re-encoding. The state *database* that makes this a real resume
//! story is M3; the content-addressed directory is what M2 can offer without
//! it, and it is enough to make a re-run cheap.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use spoonstill_core::accent::{self, Accent, Moment};
use spoonstill_core::captions::{self, Cue, OnScreen, Placement, SubtitleSpec, SubtitleTheme};
use spoonstill_core::diagnostics::{Diagnostics, Event};
use spoonstill_core::direct::{Scene, TALL_PANEL, direct};
use spoonstill_core::lettering::{self, Area, Row, Words};
use spoonstill_core::living::Living;
use spoonstill_core::look::{self, Look, SceneEnergy, VisualMood};
use spoonstill_core::motion::seen_at;
use spoonstill_core::panels::{Artwork, Page, Panel as PagePanel, Spot};
use spoonstill_core::project::{AudioSource, MotionRequest, Problem, ProblemKind};
use spoonstill_core::shot::{self, Shot};
use spoonstill_core::story::{self, Beat, Told};
use spoonstill_core::transition::{self, Drawn, Meeting};
use spoonstill_core::window::Window;
use spoonstill_core::{
    Aspect, Camera, Fit, MotionSpec, OutputSpec, Panel, STATE_DIR, SourceGeometry, hash, timing,
};
use spoonstill_media::hardware::VideoEncoder;
use spoonstill_media::lettering::Seen;
use spoonstill_media::living::{DepthMap, LivingShot};
use spoonstill_media::scene::{Cancel, EncodeSettings, PreviousShot, SceneRequest, TransitionIn};
use spoonstill_media::{MediaError, Tools, concat, profile, sound};
use spoonstill_tts::kokoro::{self, Kit, Unseen};

use crate::audio::{AudioCache, AudioError, ResolvedAudio};
use crate::capacity;
use crate::import::{ImportError, ProbeCheck, Project, ResolvedScene};
use crate::pool::{self, Outcome};

/// Where validated segments live, under [`STATE_DIR`].
pub const SEGMENTS_DIR: &str = "segments";

/// The lock file that keeps two renders of one project apart.
pub const LOCK_FILE: &str = "render.lock";

/// What to render, and how hard.
#[derive(Debug, Clone)]
pub struct RenderProjectOptions {
    /// The project folder.
    pub root: PathBuf,
    /// Where the film goes. `None` means the project's own `output` setting.
    pub out: Option<PathBuf>,
    /// Segments rendered at once (D-044). `None` derives it from the machine
    /// and this run's geometry (D-144).
    ///
    /// An override, like [`Self::aspect`] and for a sharper reason: the cost of
    /// a worker is decided by the output size, and the output size is not known
    /// until [`apply_geometry_override`] has run. A number fixed at
    /// construction is a number chosen before the question was asked — which is
    /// how four 4K workers came to be the default on a machine that could
    /// afford two.
    pub jobs: Option<usize>,
    /// Narrations resolved at once (D-044).
    ///
    /// Not geometry-derived: ingest normalization is short and I/O-bound, and
    /// holds no canvas. D-144 is about the segment pool only.
    pub audio_jobs: usize,
    /// Take the lock even if another run appears to hold it.
    pub force: bool,
    /// The voice for scenes that name none — the machine's fallback (D-092,
    /// D-168), which is not an override: a project that asks for a voice keeps
    /// it, and so does a `--voice` on the same run.
    ///
    /// The window leaves this `None` and passes its already-resolved answer in
    /// [`Self::voice`] instead, because it has to **display** which voice will
    /// speak before the render starts and a terminal has no such requirement.
    /// Both routes end at the same scene voices, and a test says so.
    pub fallback_voice: Option<String>,

    /// Speak every spoken scene in this voice instead of the project's own.
    ///
    /// `project.yaml` is an input and the renderer never writes to it (D-013),
    /// so a voice chosen in the window — or on the command line — is an
    /// override for **this run**, not a change to the project. An operator who
    /// wants it to stick writes it into `project.yaml` themselves, which is
    /// also the only way it survives into someone else's checkout.
    pub voice: Option<String>,
    /// The same, for the provider.
    pub provider: Option<String>,
    /// Burn subtitles for this run, whatever `project.yaml` says (D-106).
    ///
    /// An override for one run, exactly like [`Self::voice`] and for the same
    /// reason: `project.yaml` is an input and the renderer never writes to it
    /// (D-013). `None` means "whatever the project decided".
    pub subtitles: Option<bool>,
    /// The same, for which look.
    pub subtitle_theme: Option<SubtitleTheme>,
    /// The same, for which edge they sit against.
    ///
    /// Worth overriding per run more than the others: whether a caption
    /// collides with words already in the artwork is a fact about *these*
    /// photographs, and the answer can change between one batch and the next.
    pub subtitle_placement: Option<Placement>,
    /// How the camera cuts and moves, for this run (D-220). `None` means
    /// whatever `project.yaml` says, which is [`Camera::Classic`] unless it
    /// says `camera: recap`.
    pub camera: Option<Camera>,
    /// What the pictures are, under the Recap camera, for this run (D-255):
    /// `None` is what `project.yaml` says, which is [`Artwork::Auto`] unless it
    /// says something else.
    pub artwork: Option<Artwork>,
    /// Living pictures under the Recap camera, for this run (D-225): `None`
    /// and `Some(true)` draw them wherever the kit can read a picture's
    /// depth; `Some(false)` keeps every shot a flat move.
    pub living: Option<bool>,
    /// Drawn transitions under the Recap camera, and the Story camera's effects
    /// (D-259), for this run (D-254): `None`
    /// and `Some(true)` draw one on a cut that has a reason for it;
    /// `Some(false)` makes every cut a plain one.
    pub transitions: Option<bool>,
    /// What a picture that is not the film's shape becomes, for this run
    /// (D-240). `None` means whatever `project.yaml` says, which is
    /// [`Fit::Blur`] unless it says `fit: crop`.
    pub fit: Option<Fit>,
    /// How fast every written line is read, for this run: 1.0 is the voice's
    /// own pace, 0.5 to 2.0 allowed. Said to each provider in its own terms —
    /// Kokoro's and Piper's `speed`, Edge's `rate` — over whatever
    /// `project.yaml` set.
    /// `None` leaves the project's settings alone.
    pub voice_speed: Option<f64>,
    /// Save the film's subtitles as a `.srt` beside it, for this run (D-214).
    ///
    /// Independent of [`Self::subtitles`]: the file is what an upload form
    /// asks for, and it is asked for by people who burn the words in as well
    /// as by people who do not. `None` means "whatever the project decided",
    /// which is *no* unless `project.yaml` says `subtitles.srt: true`.
    pub subtitle_file: Option<bool>,
    /// Encode with hardware instead of `libx264` for this run (D-162).
    ///
    /// `None` is D-036's default on every platform, and is what an unflagged
    /// render has always used. An override for one run rather than a project
    /// setting, for D-013's reason and one more: which encoders exist is a fact
    /// about the *machine*, and a `project.yaml` naming `h264_nvenc` would be a
    /// project that cannot render on the operator's other laptop.
    ///
    /// Nothing derives this from the hardware on its own — see
    /// [`spoonstill_media::best_hardware`], which the control surfaces call when
    /// the operator asks for `auto`. A render that silently picked an encoder
    /// because of the card it found would produce different pixels on two
    /// machines from one project, which is the opposite of D-077.
    pub encoder: Option<VideoEncoder>,
    /// Keep every segment this render did not use, instead of sweeping the
    /// oldest generations (D-109).
    ///
    /// Off by default, because a project that is iterated on accumulates one
    /// dead generation per render and nothing ever removed them. On for an
    /// operator who would rather spend the disk than ever re-encode.
    pub keep_cache: bool,
    /// Render this run in a different aspect than `project.yaml` asks for
    /// (D-143).
    ///
    /// An override for one run, like [`Self::voice`] and for the same reason:
    /// `project.yaml` is an input and the renderer never writes to it (D-013).
    /// The same folder of photographs is a landscape film and a YouTube Short
    /// on two consecutive runs, and neither run edits the project.
    pub aspect: Option<Aspect>,
    /// The same, for the output's short edge — 1440 for 2K, 2160 for 4K.
    ///
    /// A number rather than a [`spoonstill_core::Resolution`], because the
    /// name is a surface convenience and this is the layer below it: both
    /// control surfaces resolve a name to its short edge before they get here,
    /// and a project that sets `short_edge: 900` is still overridable.
    pub short_edge: Option<u32>,
    /// The same, for the frame rate.
    pub fps: Option<u32>,
}

impl RenderProjectOptions {
    /// Defaults for a project folder: the project's own output setting, and a
    /// worker count derived from the machine.
    #[must_use]
    pub fn for_project(root: impl Into<PathBuf>) -> Self {
        RenderProjectOptions {
            root: root.into(),
            out: None,
            // Left undecided here on purpose: `render_project` resolves it
            // once the geometry override has been applied (D-144).
            jobs: None,
            // Ingest normalization is a short, I/O-bound FFmpeg run, so it can
            // afford more workers than the encoder can. At slice 4 the TTS
            // provider's own rate limit becomes the binding constraint on this
            // number (D-023) — which is exactly why it is a separate one.
            audio_jobs: pool::default_jobs().saturating_mul(2).max(1),
            // D-036's libx264, on every platform. D-162 is opt-in.
            encoder: None,
            force: false,
            voice: None,
            fallback_voice: None,
            provider: None,
            subtitles: None,
            subtitle_theme: None,
            subtitle_placement: None,
            camera: None,
            artwork: None,
            living: None,
            transitions: None,
            fit: None,
            voice_speed: None,
            subtitle_file: None,
            keep_cache: false,
            aspect: None,
            short_edge: None,
            fps: None,
        }
    }
}

/// What happened, as it happens. Called from worker threads, hence `Sync`.
#[derive(Debug, Clone)]
pub enum FilmEvent {
    /// The plan, before any work starts.
    Planned {
        /// How many scenes will render.
        scenes: usize,
        /// Segment workers.
        jobs: usize,
        /// Audio workers.
        audio_jobs: usize,
        /// Estimated memory for one segment worker at this geometry (D-144).
        per_worker: u64,
        /// Whether memory, rather than the core count, chose `jobs`.
        ///
        /// Only ever true when the operator did not name a number themselves:
        /// an explicit `--jobs` is obeyed and warned about, never quietly
        /// lowered (D-076 — the flag is not capped in either direction).
        limited_by_memory: bool,
        /// What encodes the video, in the operator's terms (D-199) — so "is it
        /// using my graphics card" is answered on every render.
        encoder: String,
    },
    /// The number of scenes drawn at once changed while the film was being
    /// made, because memory was freed or ran short (D-243).
    Workers {
        /// Scene workers running now.
        jobs: usize,
    },
    /// This run is planning to use more memory than the machine should give it
    /// (D-144).
    ///
    /// Emitted before any worker starts, and only when the operator asked for
    /// the count themselves — the automatic count already respects the budget.
    MemoryPressure(crate::capacity::Pressure),
    /// Something the validation found that does not stop the render.
    ///
    /// `still validate` has always printed these; `still render` dropped them
    /// on the floor, which meant the one surface most operators use never said
    /// that every photograph in the film was being enlarged (F-13), or that a
    /// recording paired with nothing. Emitted **before the pool starts**, for
    /// the same reason as [`FilmEvent::MemoryPressure`]: a line printed under
    /// five minutes of progress output is a line nobody reads.
    Warned {
        /// The problem, already phrased for an operator.
        detail: String,
    },
    /// Pictures that were not looked at before are being looked at now, beside
    /// the narration: for writing, and by the kit for the Recap camera.
    Preparing {
        /// What is being read, in plain words.
        what: &'static str,
        /// Pictures finished so far (`0` when starting).
        done: usize,
        /// Pictures to read in this step.
        total: usize,
    },
    /// One scene's narration is resolved.
    Audio {
        /// Position in render order.
        index: usize,
        /// The operator's scene id.
        id: String,
        /// What the source was: `tts`, `file` or `silent`.
        kind: &'static str,
        /// Measured duration (D-021).
        duration: f64,
        /// Whether the cache already held it (D-043).
        reused: bool,
    },
    /// One scene's segment is finished and validated.
    Segment {
        /// Position in render order.
        index: usize,
        /// The operator's scene id.
        id: String,
        /// Frame count, asserted against the file.
        frames: u32,
        /// Segment duration.
        duration: f64,
        /// Whether a validated segment was already on disk.
        reused: bool,
    },
    /// A scene's narration was not spoken this time, for a reason that passes
    /// — the voice service answered with silence, or stopped answering for a
    /// while (D-231) — or its picture was not drawn, for one that may
    /// (D-254). Every other scene carries on, and this one is tried again
    /// once they have all had their turn. A [`FilmEvent::Failed`] follows
    /// only if it does not work then.
    Retrying {
        /// Position in render order.
        index: usize,
        /// The operator's scene id.
        id: String,
        /// What went wrong this time, already phrased for an operator.
        detail: String,
        /// Whether it is the drawing that is tried again, not the voice.
        drawing: bool,
    },
    /// A scene failed. The run continues so that every failure is reported.
    Failed {
        /// Position in render order.
        index: usize,
        /// The operator's scene id.
        id: String,
        /// What went wrong, already phrased for an operator.
        detail: String,
    },
    /// Whether the render is waiting on the voice service right now (D-213).
    ///
    /// The throttle warning above it is said once per streak, as a sentence;
    /// this is the *state*, sent when it starts, every
    /// [`WAITING_REPORT_EVERY`] while it lasts, and once more with `None` when
    /// it ends. On 2026-11-01 one project was started twelve times and the
    /// window closed on it twelve times inside four hours, each time while a
    /// counter that had stopped moving said nothing about why.
    VoiceWaiting {
        /// How long the service has been turning this machine away, or `None`
        /// once it answers again.
        seconds: Option<u64>,
    },
    /// Every segment is valid; the join is starting.
    Joining {
        /// How many segments.
        segments: usize,
    },
}

/// One scene that did not render.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SceneFailure {
    /// Position in render order.
    pub index: usize,
    /// The operator's scene id.
    pub id: String,
    /// What went wrong.
    pub detail: String,
}

impl SceneFailure {
    /// What went wrong, in one line.
    #[must_use]
    pub fn said(&self) -> &str {
        first_line(&self.detail)
    }
}

impl std::fmt::Display for SceneFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "scene {}: {}", self.id, self.detail)
    }
}

/// The finished film.
#[derive(Debug, Clone)]
pub struct RenderedFilm {
    /// Where it is.
    pub path: PathBuf,
    /// Its measured duration.
    pub duration: f64,
    /// The duration computed from the scenes, which it was checked against.
    pub expected_duration: f64,
    /// How many scenes it holds.
    pub scenes: usize,
    /// Total frames across the scenes.
    pub frames: u64,
    /// Narrations that came from the cache (D-043).
    pub reused_audio: usize,
    /// Segments that were already rendered and still valid (D-042).
    pub reused_segments: usize,
    /// Where the segments are, for a re-run and for diagnostics.
    pub segments_dir: PathBuf,
    /// Bytes swept after the join — superseded segments (D-109) and the
    /// derived half of the audio cache (D-147). Zero when there was nothing to
    /// sweep, and when `keep_cache` asked us not to.
    pub freed_bytes: u64,
    /// The subtitle file written beside the film, when one was asked for and
    /// the film has words (D-214).
    pub subtitle_file: Option<SubtitleFile>,
}

/// A film's subtitles, as the file they were saved to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubtitleFile {
    /// Where it is: the film's own name, with `.srt`.
    pub path: PathBuf,
    /// How many lines it holds.
    pub lines: usize,
}

/// Why a project did not render.
#[derive(Debug)]
pub enum FilmError {
    /// The folder could not be read as a project at all.
    Import(ImportError),
    /// Validation found errors. They have already been reported; this is the
    /// refusal to render on top of them.
    HasProblems {
        /// How many stop the render.
        errors: usize,
    },
    /// A project with nothing to render.
    NoScenes,
    /// Another render holds this project.
    Locked {
        /// The lock file.
        path: PathBuf,
        /// What it says about its owner.
        held_by: String,
        /// Whether the operator passed `--force`, so the message can say why
        /// it did not help (D-113).
        forced: bool,
    },
    /// The project's `output` setting points outside the project (D-054).
    OutputOutsideProject {
        /// The setting, as written.
        value: String,
    },
    /// A geometry override for this run is not one this renders (D-143).
    ///
    /// Its own variant rather than a [`Problem`](spoonstill_core::Problem),
    /// because it is not a fact about the project: `project.yaml` may be
    /// perfectly valid and the flag wrong, and blaming the folder for a
    /// command-line typo sends the operator to the wrong file.
    UnusableGeometry {
        /// The refusal, already phrased as a sentence by `GeometryError`.
        detail: String,
    },
    /// The voice service is not usable, and scenes need it (D-002, D-094).
    ///
    /// Found before the pool starts, not at scene 340 of 500.
    VoiceService {
        /// Which provider the project asked for.
        provider: String,
        /// The sentence naming the fix.
        detail: String,
        /// How many scenes were going to need it.
        scenes: usize,
    },
    /// One or more narrations could not be resolved.
    Audio {
        /// Every failure, in render order.
        failures: Vec<SceneFailure>,
        /// How many scenes were never started because of them (D-174).
        not_started: usize,
    },
    /// One or more segments could not be rendered.
    Render {
        /// Every failure, in render order.
        failures: Vec<SceneFailure>,
        /// How many scenes were never started because of them (D-174).
        not_started: usize,
    },
    /// The run was cancelled (D-045).
    Cancelled,
    /// The join, or a probe of the film, failed.
    Media(Box<MediaError>),
    /// Filesystem trouble, with the path attached.
    Io {
        /// What we were doing.
        doing: &'static str,
        /// The path.
        path: PathBuf,
        /// The underlying error.
        source: std::io::Error,
    },
    /// The film is finished and its subtitle file could not be written
    /// (D-214).
    ///
    /// Its own variant because the two halves of the answer pull in opposite
    /// directions and both have to be said: the run did not do everything it
    /// was asked, so it is a failure — and the film is there, so nothing needs
    /// rendering again.
    SubtitleFile {
        /// The film, which is complete.
        film: PathBuf,
        /// The subtitle file that is not.
        path: PathBuf,
        /// What stopped it, already a sentence.
        detail: String,
    },
}

impl std::fmt::Display for FilmError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            FilmError::Import(e) => write!(f, "{e}"),
            FilmError::HasProblems { errors } => write!(
                f,
                "{errors} problem{} stop{} this render — fix them, or run `still validate` \
                 to see them again",
                if *errors == 1 { "" } else { "s" },
                if *errors == 1 { "s" } else { "" }
            ),
            FilmError::NoScenes => f.write_str("there are no scenes to render"),
            FilmError::Locked {
                path,
                held_by,
                forced,
            } => {
                write!(f, "another render is working on this project ({held_by})")?;
                if *forced {
                    // The lock is the operating system's now (D-113), so this
                    // is not a leftover file: some process really is holding
                    // it. Overriding that is what produced three concurrent
                    // renders of one project.
                    f.write_str(
                        "\n--force cannot take a lock a running render holds. \
                         Wait for it, or stop it.",
                    )
                } else {
                    write!(
                        f,
                        "\nWait for it to finish. A run this machine lost releases \
                         its lock by itself, so {} is never left holding one.",
                        path.display()
                    )
                }
            }
            FilmError::OutputOutsideProject { value } => write!(
                f,
                "the project's output setting {value:?} points outside the project folder \
                 (D-054). Pass --out to write somewhere else deliberately."
            ),
            FilmError::UnusableGeometry { detail } => write!(
                f,
                "this run asked for geometry that will not render: {detail}\n\
                 `still resolutions` lists the sizes and aspects that will."
            ),
            FilmError::VoiceService {
                provider,
                detail,
                scenes,
            } => write!(
                f,
                "{scenes} scene{} need{} the {provider} voice service, and it is not \
                 usable: {detail}\n\
                 Nothing was rendered. This is asked before the first scene rather than \
                 discovered at the last one (D-002).",
                plural(*scenes),
                if *scenes == 1 { "s" } else { "" }
            ),
            FilmError::Audio {
                failures,
                not_started,
            } => {
                write!(
                    f,
                    "{} narration{} could not be resolved:",
                    failures.len(),
                    plural(failures.len())
                )?;
                for failure in failures {
                    write!(f, "\n  {failure}")?;
                }
                write_not_started(f, *not_started, "a narration failed before them")
            }
            FilmError::Render {
                failures,
                not_started,
            } => {
                write!(
                    f,
                    "{} scene{} failed to render:",
                    failures.len(),
                    plural(failures.len())
                )?;
                for failure in failures {
                    write!(f, "\n  {failure}")?;
                }
                write_not_started(f, *not_started, "an earlier scene failed")
            }
            FilmError::Cancelled => f.write_str(
                "cancelled — finished segments are kept, so the next run resumes from them",
            ),
            FilmError::Media(e) => write!(f, "{e}"),
            FilmError::Io {
                doing,
                path,
                source,
            } => {
                write!(f, "{doing} {}: {source}", path.display())
            }
            FilmError::SubtitleFile { film, path, detail } => write!(
                f,
                "the film is finished, at {}, but its subtitle file could not be \
                 written to {}: {detail}. Render again and only the file is made — \
                 every scene is reused.",
                film.display(),
                path.display()
            ),
        }
    }
}

impl std::error::Error for FilmError {}

impl FilmError {
    /// What stopped the run, for a screen: all of it but the command lines and
    /// the tools' own output, which a window has somewhere to fold away
    /// (D-105, D-250). A terminal prints the whole.
    #[must_use]
    pub fn said(&self) -> String {
        let brief = |failures: &[SceneFailure]| -> Vec<SceneFailure> {
            let first = |own: &SceneFailure| SceneFailure {
                detail: own.said().to_owned(),
                ..own.clone()
            };
            failures.iter().map(first).collect()
        };
        match self {
            FilmError::Audio {
                failures,
                not_started,
            } => FilmError::Audio {
                failures: brief(failures),
                not_started: *not_started,
            }
            .to_string(),
            FilmError::Render {
                failures,
                not_started,
            } => FilmError::Render {
                failures: brief(failures),
                not_started: *not_started,
            }
            .to_string(),
            FilmError::Media(error) => match **error {
                MediaError::Spawn { .. } | MediaError::Exit { .. } | MediaError::Timeout { .. } => {
                    first_line(&error.to_string()).to_owned()
                }
                _ => error.to_string(),
            },
            _ => self.to_string(),
        }
    }
}

/// The sentence a failure opens with. What backs it up — the command, what the
/// tool printed — is on the lines under it.
fn first_line(text: &str) -> &str {
    text.lines().next().unwrap_or_default()
}

impl From<MediaError> for FilmError {
    fn from(e: MediaError) -> Self {
        FilmError::Media(Box::new(e))
    }
}

fn plural(n: usize) -> &'static str {
    if n == 1 { "" } else { "s" }
}

/// One line for the scenes that never started, or nothing at all (D-174).
///
/// One line rather than one row each, for the reason a cancelled run collapses
/// to one line a few branches up: *a list of "we stopped" is not a list an
/// operator needs to read*, and printing it makes one broken narration look
/// like six broken scenes. The header counts the real failures, which are the
/// ones with a file to go and look at.
fn write_not_started(
    f: &mut std::fmt::Formatter<'_>,
    not_started: usize,
    because: &str,
) -> std::fmt::Result {
    if not_started == 0 {
        return Ok(());
    }
    write!(
        f,
        "\n  {not_started} more scene{} {} not started, because {because}.",
        plural(not_started),
        if not_started == 1 { "was" } else { "were" }
    )
}

/// Render a project folder into one film.
///
/// `on_event` is called from worker threads and must be safe to call from
/// several at once — which is why it is `Sync` rather than `FnMut`. The CLI
/// wraps a line printer in a mutex; the Tauri shell at M4 will push into a
/// channel.
///
/// # Errors
///
/// [`FilmError`]. Every scene-level failure is collected and reported
/// together, because an operator with 500 scenes cannot fix one per run
/// (D-002, D-055).
pub fn render_project(
    options: &RenderProjectOptions,
    cancel: &Cancel,
    on_event: &(dyn Fn(FilmEvent) + Sync),
) -> Result<RenderedFilm, FilmError> {
    // From the first file read to the last byte of the film (D-242).
    let _awake = crate::awake::Awake::for_render();
    // The importer can be stopped now (D-186). At n=500 a SIGINT during this
    // phase used to take **1.06 s** to be obeyed against 0.08 s during the
    // pool, and the gap was exactly the validation still to do — which grows
    // with the project and with the storage.
    let mut project = crate::import::load(&options.root, &ProbeCheck::from_env(), cancel).map_err(
        |e| match e {
            ImportError::Cancelled => FilmError::Cancelled,
            other => FilmError::Import(other),
        },
    )?;
    apply_voice_override(&mut project, options);
    apply_geometry_override(&mut project, options)?;
    apply_subtitle_override(&mut project, options);

    let errors = project.errors().count();
    if errors > 0 {
        return Err(FilmError::HasProblems { errors });
    }
    if project.scenes.is_empty() {
        return Err(FilmError::NoScenes);
    }

    // The geometry is final, so the cost of a worker is knowable and the pool
    // can be sized against it (D-144). This is the earliest point it could be:
    // `apply_geometry_override` decided the output spec four lines up.
    // With a card encoding, more scenes run at once, and every count fits in
    // what is free once the voice and the depth model have their share
    // (D-234).
    let graphics = options.encoder.as_ref().is_some_and(|e| !e.is_software());
    let reserve = if runs_a_local_model(&project, options) {
        capacity::LOCAL_MODEL_RESERVE_BYTES
    } else {
        capacity::SERVICE_RESERVE_BYTES
    };
    let capacity = capacity::plan(project.settings.output_spec, graphics, reserve);
    let jobs = options.jobs.map_or(capacity.jobs, |asked| asked.max(1));
    // How far that may grow while the film is made (D-243). A number the
    // operator gave stays that number (D-076).
    let most_jobs = options.jobs.map_or(capacity.most(), |_| jobs);
    let audio_jobs = options.audio_jobs.max(1);
    let pressure = capacity::pressure(project.settings.output_spec, jobs, graphics);

    let out = destination(&project, options)?;

    // The log is opened before the work, not after a failure (D-016). Two
    // sinks, not one: the project's own JSON Lines, which is the authority and
    // travels with the folder, and the machine's CSV, which is the only place
    // that can answer "what went wrong just now" without already knowing which
    // folder to look in (D-093). Either may be absent; neither may fail a
    // render.
    let journal = spoonstill_state::Journal::for_project(&project.root);
    let sink: &dyn Diagnostics = &journal;

    let _lock = Lock::take(&project.root, options.force)?;

    sink.record(
        &Event::info("render", "project invoked")
            .with("root", project.root.display().to_string())
            .with("out", out.display().to_string())
            .with("scenes", project.scenes.len().to_string())
            .with("jobs", jobs.to_string())
            .with("audio_jobs", audio_jobs.to_string())
            .with(
                "geometry",
                format!(
                    "{}x{}@{}",
                    project.settings.output_spec.width(),
                    project.settings.output_spec.height(),
                    project.settings.output_spec.fps()
                ),
            )
            .with("worker_memory", capacity::gigabytes(capacity.per_worker))
            .with(
                "jobs_by",
                format!(
                    "cores {}, budget {}, free {}",
                    capacity.by_cores,
                    capacity
                        .by_memory
                        .map_or_else(|| "?".to_owned(), |n| n.to_string()),
                    capacity
                        .by_free
                        .map_or_else(|| "?".to_owned(), |n| n.to_string()),
                ),
            )
            // The look of this run, overrides included, so a log can say what
            // a film was asked to be (D-220).
            .with(
                "camera",
                options.camera.unwrap_or(project.settings.camera).as_str(),
            )
            .with("fit", project.settings.fit.as_str())
            .with(
                "subtitles",
                if options.subtitles.unwrap_or(project.settings.subtitles) {
                    options
                        .subtitle_theme
                        .unwrap_or(project.settings.subtitle_theme)
                        .as_str()
                } else {
                    "none"
                },
            )
            .with(
                "encoder",
                options
                    .encoder
                    .clone()
                    .unwrap_or_default()
                    .name()
                    .to_owned(),
            ),
    );

    on_event(FilmEvent::Planned {
        scenes: project.scenes.len(),
        jobs,
        audio_jobs,
        per_worker: capacity.per_worker,
        limited_by_memory: options.jobs.is_none() && capacity.limited_by_memory(),
        encoder: crate::tooling::encoder_label(&options.encoder.clone().unwrap_or_default()),
    });

    // Said before the pool starts, because the thing it warns about is a
    // machine that stops responding — an operator cannot read a warning that
    // arrives after their machine has frozen (D-144).
    if let Some(pressure) = pressure {
        sink.record(
            &Event::warn("render", "this render may exhaust memory")
                .with("jobs", pressure.jobs.to_string())
                .with("needed", capacity::gigabytes(pressure.needed))
                .with("budget", capacity::gigabytes(pressure.budget))
                .with("fits", pressure.fits.to_string()),
        );
        on_event(FilmEvent::MemoryPressure(pressure));
    }

    // Everything validation found that does not stop the run. Said here rather
    // than never: `render` used to discard the whole warning list, so an
    // operator who never runs `still validate` was told nothing at all.
    for problem in project.warnings() {
        sink.record(&Event::warn("render", "project warning").with("detail", problem.to_string()));
        on_event(FilmEvent::Warned {
            detail: problem.to_string(),
        });
    }

    // Not a `Problem`, because it is not a fact about the folder: it depends on
    // what *this run* asked for, and `still validate` cannot see `--voice`.
    // Same placement as the geometry warning (D-145) and for the same reason —
    // after the override that can silence it, before the pool that would bury
    // it under progress output (D-167).
    if let Some(detail) = unchosen_voice_warning(&project) {
        sink.record(&Event::warn("render", "no voice chosen").with("detail", detail.clone()));
        on_event(FilmEvent::Warned { detail });
    }
    if let Some(detail) = word_timing_warning(options, &project) {
        sink.record(
            &Event::warn("render", "words timed by estimate").with("detail", detail.clone()),
        );
        on_event(FilmEvent::Warned { detail });
    }

    let tools = Tools::from_env();

    // Which FFmpeg made this film (D-151). One `-version` spawn per run, not
    // per file. The major version moved from 8 to 9 under this project between
    // two sessions and nothing noticed — D-041 asserts a strict profile against
    // whatever it finds, so a report from a stranger's machine has to say which
    // build produced it or the assertion is checking our own guess.
    sink.record(
        &Event::info("render", "tooling")
            .with("ffmpeg", tools.ffmpeg_version())
            .with("ffmpeg_path", tools.ffmpeg().display().to_string()),
    );

    let output = project.settings.output_spec;
    let encode = EncodeSettings {
        preset: project.settings.preset.clone(),
        crf: project.settings.crf,
        // An override for this run, like the voice and the subtitles above it:
        // `project.yaml` is an input and the renderer never writes to it
        // (D-013). `None` is D-036's libx264 on every platform.
        encoder: options.encoder.clone().unwrap_or_default(),
    };

    let segments_dir = project.root.join(STATE_DIR).join(SEGMENTS_DIR);
    std::fs::create_dir_all(&segments_dir).map_err(|source| FilmError::Io {
        doing: "creating the segment directory",
        path: segments_dir.clone(),
        source,
    })?;

    // The two stages, overlapped (D-146). A scene needs only **its own**
    // narration measured before it can be planned and encoded, so the barrier
    // that used to sit between them was stronger than the dependency it
    // enforced — and it left the CPU idle for a fifth of every cold render
    // while `edge-tts` waited on the network.
    //
    // Beside them, a watcher for the voice service turning this machine away
    // (D-199). Lines wait that out now rather than failing, for up to an
    // hour, and a render whose narration column stops moving for that long
    // reads as a hang — which is how D-195 was first reported ("it pauses and
    // crashes"). So the first sign of each streak is said once, as a warning,
    // on both surfaces.
    let scenes = |on_event: &(dyn Fn(FilmEvent) + Sync)| {
        with_the_voice_watched(sink, on_event, || {
            resolve_and_render(
                &project,
                options,
                audio_jobs,
                jobs,
                most_jobs,
                &segments_dir,
                output,
                &encode,
                &tools,
                cancel,
                sink,
                on_event,
            )
        })
    };
    let (mut audio, mut rendered) = scenes(on_event)?;

    // Phase three: the join. Only reached when every segment above passed its
    // own profile assertion (D-040).
    on_event(FilmEvent::Joining {
        segments: rendered.len(),
    });

    let total = |rendered: &[Segment]| rendered.iter().map(|s| u64::from(s.frames)).sum::<u64>();
    // Computed from the asserted frame counts, never measured back off the
    // segments: the film is checked against what the scenes *are*, and a
    // segment that drifted would already have failed its own assertion.
    let length = |rendered: &[Segment]| -> f64 {
        rendered
            .iter()
            .map(|s| timing::duration_for_frames(s.frames, output.fps()))
            .sum()
    };
    // Everything the join is told comes from the scenes it joins. A second pass
    // may give one another name: its picture was replaced meanwhile, or a
    // reading that failed came off this time.
    let join = |audio: &[ResolvedAudio], rendered: &[Segment]| {
        let sound = film_sound(
            &tools,
            &project.root,
            audio,
            rendered,
            output.fps(),
            cancel,
            sink,
        )?;
        let paths: Vec<PathBuf> = rendered.iter().map(|s| s.path.clone()).collect();
        // Per segment as well as in total: the total says a film is short, and
        // these say which scene the join stopped at (D-178).
        let segment_frames: Vec<u64> = rendered.iter().map(|s| u64::from(s.frames)).collect();
        let film = concat::concat(
            &tools,
            &paths,
            &sound,
            &out,
            &concat::Expectation {
                profile: &profile::SegmentProfile::for_output(output),
                frames: total(rendered),
                segment_frames: &segment_frames,
                duration: length(rendered),
                fps: output.fps(),
            },
            cancel,
            sink,
        )
        .map_err(unless_stopped)?;
        Ok((film, sound))
    };
    let joined = match join(&audio, &rendered) {
        // A scene from an earlier render whose header is whole and whose
        // picture is not (D-178). It is drawn again now, not when the operator
        // has read an error and pressed Render again (D-252). A scene drawn a
        // minute ago that reads no better is a failing disk, and is said.
        Err(stopped) if stopped_at_a_saved_scene(&stopped, &rendered) && !cancel.is_requested() => {
            let gone = discard_unreadable(&tools, &rendered, jobs, cancel, sink);
            if gone.is_empty() {
                // It could not be deleted, so it would only be found again.
                return Err(stopped);
            }
            let ids: Vec<&str> = gone
                .iter()
                .map(|&index| project.scenes[index].spec.id.as_str())
                .collect();
            on_event(FilmEvent::Warned {
                detail: drawn_again(&ids),
            });
            // Every other scene and every narration is found again, so this
            // draws those scenes and nothing else.
            let (mut audio_again, mut again) = scenes(&|event| {
                if matches!(event, FilmEvent::Failed { .. }) {
                    on_event(event);
                }
            })?;
            // What this run had to make is what either pass made.
            for (own, first) in audio_again.iter_mut().zip(&audio) {
                own.reused &= first.reused;
            }
            for (own, first) in again.iter_mut().zip(&rendered) {
                own.reused &= first.reused;
            }
            (audio, rendered) = (audio_again, again);
            on_event(FilmEvent::Joining {
                segments: rendered.len(),
            });
            join(&audio, &rendered)
        }
        joined => joined,
    };
    let (film, sound) = joined?;
    let (frames, expected_total) = (total(&rendered), length(&rendered));

    // The subtitle file, when this run asked for one (D-214). After the film
    // and never before it: a `.srt` beside a film that failed its own
    // assertion would describe a file that is not there. Its lines come from
    // the same cues the picture was drawn with — there is one cut and one
    // timing, and this is a second rendering of them, not a second opinion.
    let subtitle_file = if wants_subtitle_file(&project, options) {
        let lines = subtitle_lines(&rendered, output.fps());
        let written = write_subtitle_file(&film.path, &lines)?;
        match &written {
            Some(file) => sink.record(
                &Event::info("render", "subtitle file written")
                    .with("out", file.path.display().to_string())
                    .with("lines", file.lines.to_string()),
            ),
            None => {
                // Asked for and not made is said, on both surfaces, rather
                // than left for the operator to notice in a file browser.
                let detail = "no scene in this film has words, so there is no subtitle \
                              file to write"
                    .to_owned();
                sink.record(
                    &Event::warn("render", "no subtitle file").with("detail", detail.clone()),
                );
                on_event(FilmEvent::Warned { detail });
            }
        }
        written
    } else {
        None
    };

    // The film is made and asserted. Only now is a superseded segment safe to
    // sweep — a failed or cancelled render leaves the whole cache alone, so
    // the next attempt is as fast as this one would have been (D-109).
    let freed = if options.keep_cache {
        0
    } else {
        // Both layers, on one rule (D-109, D-147). The audio cache's *spoken*
        // half is untouched — `prune_audio` cannot see it.
        let narrations: Vec<PathBuf> = audio.iter().map(|a| a.path.clone()).collect();
        let segments: Vec<PathBuf> = rendered.iter().map(|s| s.path.clone()).collect();
        prune_segments(&segments_dir, &segments, sink)
            + prune_audio(
                AudioCache::in_project(&project.root).directory(),
                &narrations,
                sink,
            )
            + sound.path.parent().map_or(0, |dir| {
                prune(
                    dir,
                    std::slice::from_ref(&sound.path),
                    is_our_sound,
                    "sound",
                    sink,
                )
            })
    };

    // `reused` and `spoken` are the two numbers that say **why** a run took the
    // time it did (D-151). A 112-scene re-render finished in 9.9 s and the log
    // could not say whether the cache had done its job or the machine had got
    // faster; every performance question asked of this file needed the render
    // to be repeated by hand to answer.
    let reused_audio = audio.iter().filter(|a| a.reused).count();
    let reused_segments = rendered.iter().filter(|s| s.reused).count();
    sink.record(
        &Event::info("render", "film complete")
            .with("out", film.path.display().to_string())
            .with("duration_s", format!("{:.6}", film.duration))
            .with("scenes", rendered.len().to_string())
            .with("frames", frames.to_string())
            .with("reused_segments", reused_segments.to_string())
            .with("reused_audio", reused_audio.to_string())
            .with(
                "spoken",
                audio.iter().filter(|a| !a.reused).count().to_string(),
            )
            .with("freed_bytes", freed.to_string()),
    );

    Ok(RenderedFilm {
        path: film.path,
        duration: film.duration,
        expected_duration: expected_total,
        scenes: rendered.len(),
        frames,
        reused_audio,
        reused_segments,
        segments_dir,
        freed_bytes: freed,
        subtitle_file,
    })
}

/// How many superseded generations of segments to keep beside the live one.
///
/// Not zero, and the reason is the operator's actual working loop: choosing
/// between subtitle themes, or between two voices, means rendering A, then B,
/// then A again. Keeping only what the last film used would make every one of
/// those flips a full re-encode — at 200 scenes, seven and a half minutes to
/// see a theme you already rendered. Two spares makes flipping between three
/// answers free and still bounds the directory at three times the film.
const SPARE_GENERATIONS: usize = 2;

/// A temporary abandoned by a render that did not finish (D-115).
///
/// `atomic::partial_path` writes `.<name>.partial-<pid>-<n>.<ext>` beside the
/// artifact and renames it into place on success, so a run that is killed —
/// the window closed mid-encode, a crash, a power cut — leaves these behind and
/// **nothing ever removed them**. They are not segments, so D-109's sweep did
/// not see them either: it matches only names that earned their place.
///
/// Safe to delete at the point the sweep runs because the render lock is held
/// for the whole run and is exclusive per project (D-113): no other render of
/// this project can exist, and this run's own temporaries have all been renamed
/// away by the time the film is joined. So anything still called `.partial-` is
/// litter from a run that is gone.
fn is_abandoned_partial(name: &str) -> bool {
    name.starts_with('.') && name.contains(".partial-")
}

/// Whether the join stopped at a scene an earlier render left, rather than at
/// one this run has just drawn.
fn stopped_at_a_saved_scene(error: &FilmError, rendered: &[Segment]) -> bool {
    let FilmError::Media(error) = error else {
        return false;
    };
    matches!(**error, MediaError::JoinStopped { ordinal, .. }
        if rendered.get(ordinal.wrapping_sub(1)).is_some_and(|scene| scene.reused))
}

/// Remove every segment that cannot be read to its end, once a join has
/// stopped at one of them (D-252): where a disk has damaged one, it may well
/// have damaged others, and each would stop a join of its own.
///
/// The places of those that are gone now, the one the join removed among them.
fn discard_unreadable(
    tools: &Tools,
    rendered: &[Segment],
    jobs: usize,
    cancel: &Cancel,
    log: &dyn Diagnostics,
) -> Vec<usize> {
    let read = pool::run(rendered, jobs, cancel, |_, segment: &Segment| {
        !segment.path.exists()
            || concat::reads_through(tools, &segment.path, cancel).unwrap_or(true)
    });
    for (segment, outcome) in rendered.iter().zip(read) {
        if matches!(outcome, Outcome::Done(false)) {
            let _ = std::fs::remove_file(&segment.path);
            log.record(
                &Event::warn("render", "a saved scene cannot be read; drawing it again")
                    .with("segment", segment.path.display().to_string()),
            );
        }
    }
    (0..rendered.len())
        .filter(|&index| !rendered[index].path.exists())
        .collect()
}

/// What is said of the scenes being drawn again, named while there are few.
fn drawn_again(ids: &[&str]) -> String {
    match ids {
        [one] => format!("the saved video of scene {one} is damaged, so it is being drawn again"),
        some if some.len() <= 6 => format!(
            "the saved video of scenes {} is damaged, so they are being drawn again",
            some.join(", ")
        ),
        many => format!(
            "the saved video of {} scenes is damaged, so they are being drawn again",
            many.len()
        ),
    }
}

/// Where a film's sound is kept, under [`STATE_DIR`] (D-251).
pub const SOUND_CACHE_DIR: [&str; 2] = ["cache", "sound"];

/// The film's sound, as one track: encoded, or the one already there.
///
/// Named after what is heard, the narrations in order and how long each scene
/// is. A film where only the pictures or the captions changed has the same
/// sound, and does not encode it again.
fn film_sound(
    tools: &Tools,
    root: &Path,
    audio: &[ResolvedAudio],
    rendered: &[Segment],
    fps: u32,
    cancel: &Cancel,
    log: &dyn Diagnostics,
) -> Result<sound::Sound, FilmError> {
    let parts: Vec<sound::Part> = audio
        .iter()
        .zip(rendered)
        .map(|(narration, segment)| sound::Part {
            narration: narration.path.clone(),
            frames: segment.frames,
        })
        .collect();

    let path = SOUND_CACHE_DIR
        .iter()
        .fold(root.join(STATE_DIR), |path, part| path.join(part))
        .join(format!(
            "track-{:016x}.aac",
            sound_key(audio, rendered, fps)
        ));
    sound::track(tools, &parts, fps, &path, cancel, log).map_err(unless_stopped)
}

/// What a film's sound is made of (D-251).
fn sound_key(audio: &[ResolvedAudio], rendered: &[Segment], fps: u32) -> u64 {
    let scenes: Vec<[u8; 12]> = audio
        .iter()
        .zip(rendered)
        .map(|(narration, segment)| {
            let mut scene = [0; 12];
            scene[..8].copy_from_slice(&narration.key.to_be_bytes());
            scene[8..].copy_from_slice(&segment.frames.to_be_bytes());
            scene
        })
        .collect();
    let fps = fps.to_be_bytes();
    let mut fields: Vec<&[u8]> = vec![b"sound/v1", profile::AUDIO_BITRATE.as_bytes(), &fps];
    fields.extend(scenes.iter().map(<[u8; 12]>::as_slice));
    hash::fnv1a_prefixed(&fields)
}

/// A join the operator stopped is a cancellation and not a media failure
/// (D-181): `FilmError::Cancelled` is the sentence that says finished scenes
/// are kept, which is what the next run will do with them.
fn unless_stopped(error: MediaError) -> FilmError {
    match error {
        MediaError::Cancelled { .. } => FilmError::Cancelled,
        other => FilmError::from(other),
    }
}

/// Is this a file we made, and are therefore entitled to delete?
///
/// The pattern `plan_scene` writes, and nothing else: `seg-`, sixteen hex,
/// `.mp4`. A sweep that deleted by extension would eventually meet an operator
/// who put something in this folder, and a cache is not a licence to delete a
/// stranger's file.
///
/// **The older `seg-0007-<key>.mp4` form is matched too** (D-153). Those were
/// written by every build before the index left the name, and a project that
/// has been rendered once is full of them; not matching them would leave the
/// segment directory holding a dead generation nothing would ever sweep.
fn is_our_segment(name: &str) -> bool {
    let Some(rest) = name.strip_prefix("seg-") else {
        return false;
    };
    let Some(rest) = rest.strip_suffix(".mp4") else {
        return false;
    };
    let is_key = |text: &str| text.len() == 16 && text.bytes().all(|b| b.is_ascii_hexdigit());

    match rest.split_once('-') {
        Some((index, key)) => {
            index.len() == 4 && index.bytes().all(|b| b.is_ascii_digit()) && is_key(key)
        }
        None => is_key(rest),
    }
}

/// Is this a sound track we made? The pattern [`film_sound`] writes, and
/// nothing else.
fn is_our_sound(name: &str) -> bool {
    name.strip_prefix("track-")
        .and_then(|rest| rest.strip_suffix(".aac"))
        .is_some_and(|key| key.len() == 16 && key.bytes().all(|b| b.is_ascii_hexdigit()))
}

/// Sweep superseded segments, keeping the live set and `SPARE_GENERATIONS`
/// more of the rest, newest first (D-109).
fn prune_segments(dir: &Path, live: &[PathBuf], log: &dyn Diagnostics) -> u64 {
    prune(dir, live, is_our_segment, "segments", log)
}

/// The same sweep, over the **derived** half of the audio cache (D-147).
///
/// Derived from the author's own log: 861 MB of normalized WAV protecting
/// 26.5 MB of spoken MP3, a ratio of 32:1, on a network volume. D-109 spared
/// the audio cache entirely and was right to — *"a segment is CPU, a narration
/// is a network call and under D-014 money"* — but that is a sentence about
/// the **spoken** layer. The normalized artifact is a separate cache layer on
/// top of it (D-084), and it is one local FFmpeg pass away from the MP3 that
/// is still sitting there.
///
/// So the sweep takes `file-`, `silent-` and `tts-` and never `spoken-`
/// ([`AudioCache::is_derived_name`]). Nothing that cost a network call, or
/// money, is ever removed.
fn prune_audio(dir: &Path, live: &[PathBuf], log: &dyn Diagnostics) -> u64 {
    prune(dir, live, AudioCache::is_derived_name, "narrations", log)
}

/// Keep the live set and `SPARE_GENERATIONS` more of the rest, newest first.
///
/// Returns the bytes reclaimed. **Never fails a render**: a cache that cannot
/// be tidied is not a reason to withhold a film that is already made and
/// already asserted, so every error here is logged and stepped over.
///
/// `is_ours` decides what this sweep is entitled to delete, and it is a
/// parameter rather than two copies of the same loop because the two caches
/// differ in **exactly** that: everything else — the spare budget, the
/// newest-first ordering, the litter, the refusal to touch a stranger's file —
/// is one rule and belongs in one place.
///
/// `live` may name the same file twice: many scenes resolving to one narration
/// is the ordinary case (D-108), so the budget counts *distinct* live files.
fn prune(
    dir: &Path,
    live: &[PathBuf],
    is_ours: fn(&str) -> bool,
    what: &str,
    log: &dyn Diagnostics,
) -> u64 {
    let keep: std::collections::HashSet<&std::ffi::OsStr> =
        live.iter().filter_map(|p| p.file_name()).collect();

    let Ok(entries) = std::fs::read_dir(dir) else {
        return 0;
    };

    let mut freed = 0;
    let mut swept = 0;

    // (modified, size, path) for everything we made and did not just use.
    let mut dead: Vec<(std::time::SystemTime, u64, PathBuf)> = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name();
        if keep.contains(name.as_os_str()) {
            continue;
        }
        let Some(name) = name.to_str() else {
            continue;
        };
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        if !meta.is_file() {
            continue;
        }

        // Litter from a run that never finished. Removed outright rather than
        // kept as a spare: a partial is not an artifact and can never be
        // reused. Safe in either cache for D-115's reason — the render lock is
        // exclusive per project, so nothing else in this folder is being
        // written right now.
        if is_abandoned_partial(name) {
            if std::fs::remove_file(&path).is_ok() {
                freed += meta.len();
                swept += 1;
            }
            continue;
        }

        if !is_ours(name) {
            continue;
        }
        let when = meta.modified().unwrap_or(std::time::UNIX_EPOCH);
        dead.push((when, meta.len(), path));
    }

    // Newest first, so the spares kept are the generations most likely to be
    // flipped back to.
    dead.sort_unstable_by(|a, b| b.0.cmp(&a.0));

    let spare = keep.len().saturating_mul(SPARE_GENERATIONS);
    for (_, size, path) in dead.into_iter().skip(spare) {
        if std::fs::remove_file(&path).is_ok() {
            freed += size;
            swept += 1;
        }
    }

    if swept > 0 {
        log.record(
            &Event::info("render", "swept superseded files")
                .with("what", what)
                .with("files", swept.to_string())
                .with("bytes", freed.to_string())
                .with("kept_spare", spare.to_string()),
        );
    }
    freed
}

/// Where the film goes, and whether we are allowed to write it there.
///
/// An explicit `--out` is an argument the operator typed and is honoured
/// wherever it points. The `output:` setting is *manifest data* and is held to
/// D-054 like every other path in the file — a project that renders itself
/// into `../../etc` is the thing containment exists to prevent.
/// Point every spoken scene at the voice this run asked for.
///
/// Applied to the loaded model rather than to the file, and applied before the
/// cache key is computed — so switching voices is a cache miss, as it must be,
/// and switching back is a hit (D-043).
/// Whether this render can start a model on this computer beside its scene
/// workers: an on-computer voice for any scene, or a camera that is planned, which
/// has the same kit look at the pictures (D-225, D-259). Asked after the
/// overrides, so it sees the provider each scene will actually use.
fn runs_a_local_model(project: &crate::import::Project, options: &RenderProjectOptions) -> bool {
    let camera = options.camera.unwrap_or(project.settings.camera);
    camera.is_planned()
        || project.scenes.iter().any(|scene| {
            matches!(
                &scene.spec.source,
                AudioSource::Tts { provider, .. }
                    if !provider.0.eq_ignore_ascii_case(spoonstill_tts::edge::ID)
            )
        })
}

fn apply_voice_override(project: &mut crate::import::Project, options: &RenderProjectOptions) {
    if options.voice.is_none()
        && options.provider.is_none()
        && options.fallback_voice.is_none()
        && options.voice_speed.is_none()
    {
        return;
    }
    for scene in &mut project.scenes {
        if let AudioSource::Tts {
            provider,
            voice,
            settings,
            ..
        } = &mut scene.spec.source
        {
            // D-092's precedence, for one scene, in the one place the render
            // path expresses it: this run's voice, then the scene's own, then
            // the machine's fallback. `resolve` is the same function the
            // window draws its Voice screen from (D-166, D-168), so a screen
            // that promises a voice and a render that uses another one cannot
            // happen by one of them being edited alone.
            let choice = crate::voice::resolve(
                options.voice.as_deref(),
                &voice.0,
                options.fallback_voice.as_deref(),
                "",
            );
            if let Some(chosen) = choice.override_for_render {
                *voice = spoonstill_core::project::VoiceId(chosen);
            }
            if let Some(chosen) = &options.provider {
                *provider = spoonstill_core::project::ProviderId(chosen.clone());
            }
            if let Some(speed) = options.voice_speed {
                speed_setting(&mut settings.values, &provider.0, speed);
            }
        }
    }
}

/// [`speed_setting`] on its own, for an audition.
#[must_use]
pub fn speed_values(provider: &str, speed: f64) -> Vec<(String, String)> {
    let mut values = Vec::new();
    speed_setting(&mut values, provider, speed);
    values
}

/// One speed, said the way `provider` takes it: Kokoro's and Piper's `speed`
/// is the multiple itself, Edge's `rate` is a percentage either side of its
/// own pace. Replaces whatever either was set to; a provider with neither knob
/// is left alone.
fn speed_setting(values: &mut Vec<(String, String)>, provider: &str, speed: f64) {
    let speed = speed.clamp(0.5, 2.0);
    // Any case, as `spoonstill_tts::provider` finds it: `tts.provider: Kokoro`
    // speaks through Kokoro, and used to lose the window's speed on the way.
    let (name, value) = match provider.to_ascii_lowercase().as_str() {
        spoonstill_tts::kokoro::ID | spoonstill_tts::piper::ID => ("speed", format!("{speed:.2}")),
        spoonstill_tts::edge::ID => {
            #[allow(clippy::cast_possible_truncation)]
            let percent = ((speed - 1.0) * 100.0).round() as i32;
            ("rate", format!("{percent:+}%"))
        }
        _ => return,
    };
    values.retain(|(key, _)| key != "speed" && key != "rate");
    if (speed - 1.0).abs() > 1e-9 {
        values.push((name.to_owned(), value));
    }
}

/// The spoken scenes this run leaves to the renderer's own judgement (D-167).
///
/// By the time this is asked, [`apply_voice_override`] has run, so a scene's
/// voice is either the one this run named or the one `project.yaml` did.
/// `default` is neither: it is the word for *nobody has chosen* (D-086), and
/// D-158 then picks a voice per line from the script that line is written in.
///
/// That rule is a **feature for one project and a trap across ten**. Reported
/// as a workflow: one video cut into ten parts, ten project folders, and the
/// voice remembered for some of them. Each render succeeds, each film is
/// correct on its own, and the ten do not match — which is only discovered at
/// the end, when the fix is nine more renders.
///
/// So it is a warning and never a refusal. `default` is a legal, documented,
/// deliberately-supported answer, and D-158 exists because refusing to guess
/// here makes a render *fail*. One line for the project, not one per scene —
/// `undersized_sources`' rule (D-145), and for its reason: the fix is one
/// setting, so restating it 500 times says nothing new 499 times.
fn unchosen_voice_warning(project: &crate::import::Project) -> Option<String> {
    let unchosen = project
        .scenes
        .iter()
        .filter(|scene| match &scene.spec.source {
            AudioSource::Tts { voice, .. } => {
                let named = voice.0.trim();
                named.is_empty() || named == crate::import::settings::DEFAULT_VOICE
            }
            _ => false,
        })
        .count();

    if unchosen == 0 {
        return None;
    }

    // The fallback is named first and the two per-run answers second, because
    // the report this warning comes from is *several projects*, and only the
    // first of the three fixes that (D-168).
    Some(format!(
        "{unchosen} spoken scene{} name{} no voice, so each line is read in \
         whatever voice its own script suggests — `still voices --use NAME` \
         sets one for every project on this machine; `--voice NAME` or \
         `tts.voice:` in project.yaml answers just this one",
        if unchosen == 1 { "" } else { "s" },
        if unchosen == 1 { "s" } else { "" },
    ))
}

/// Replace the project's geometry with this run's, if it named one (D-143),
/// and what becomes of a picture that is not that shape (D-240).
///
/// Mutating `project.settings.output_spec` rather than threading a second spec
/// through the render is deliberate: the spec is read in five places — the
/// segment key, the filter graph, the caption rasterizer, the profile
/// assertion, and the film's own assertion — and two of them disagreeing is a
/// segment that is cached under one geometry and asserted against another.
/// There is one spec, and this is where it is decided.
///
/// # Errors
///
/// [`FilmError::UnusableGeometry`] when the requested combination is not one
/// [`OutputSpec::new`] accepts. Every rule is that constructor's; nothing is
/// re-derived here (D-114).
fn apply_geometry_override(
    project: &mut crate::import::Project,
    options: &RenderProjectOptions,
) -> Result<(), FilmError> {
    if options.aspect.is_none()
        && options.short_edge.is_none()
        && options.fps.is_none()
        && options.fit.is_none()
    {
        return Ok(());
    }
    if let Some(fit) = options.fit {
        project.settings.fit = fit;
    }
    let current = project.settings.output_spec;
    let aspect = options.aspect.unwrap_or_else(|| current.aspect());
    let short_edge = options.short_edge.unwrap_or_else(|| current.short_edge());
    let fps = options.fps.unwrap_or_else(|| current.fps());
    project.settings.output_spec =
        OutputSpec::new(aspect, short_edge, fps).map_err(|error| FilmError::UnusableGeometry {
            detail: format!("{short_edge} at {aspect}, {fps} fps — {error}"),
        })?;

    // The undersized-source warning names the frame (F-13), and the frame just
    // changed. Recomputed rather than left: a warning that says 1920x1080 on a
    // run that renders 3840x2160 is a message about a film nobody asked for —
    // and rendering at 4K is exactly when it matters most.
    project
        .problems
        .retain(|p| !matches!(p.kind, ProblemKind::UndersizedSources { .. }));
    if let Some(kind) = crate::import::undersized_sources(
        &project.scenes,
        &project.settings.output_spec,
        project.settings.fit,
    ) {
        project.problems.push(Problem::in_project(kind));
    }
    Ok(())
}

/// Re-decide the undrawable-caption warning for the run that is actually
/// happening (D-157).
///
/// `still validate` answers from `project.yaml`; this run may have said
/// `--no-subtitles`, in which case nothing is drawn and there is nothing to
/// warn about — or `--subtitles band` on a project whose settings say off, in
/// which case the boxes are about to be burned in and validate never mentioned
/// it. Both directions matter, which is why this replaces rather than removes.
///
/// The same shape as the recomputation in [`apply_geometry_override`], and the
/// same reason: a warning that describes a different run is worse than none.
fn apply_subtitle_override(project: &mut crate::import::Project, options: &RenderProjectOptions) {
    let Some(subtitles) = options.subtitles else {
        return;
    };
    if subtitles == project.settings.subtitles {
        return;
    }
    project
        .problems
        .retain(|p| !matches!(p.kind, ProblemKind::UndrawableCaption { .. }));
    if let Some(kind) = crate::import::undrawable_captions(&project.scenes, subtitles) {
        project.problems.push(Problem::in_project(kind));
    }
}

/// Where this run's film will be written.
///
/// Public because the window has to be able to *show* the operator the file
/// before they press Render — "no option to see where it saves" was a real
/// complaint, and the honest answer is one the renderer already computes.
/// Resolving it in two places would be two answers; this is the one.
///
/// # Errors
///
/// [`FilmError::OutputOutsideProject`] when `project.yaml`'s own `output`
/// setting escapes the project root and no explicit `out` overrides it.
pub fn destination(
    project: &Project,
    options: &RenderProjectOptions,
) -> Result<PathBuf, FilmError> {
    if let Some(out) = &options.out {
        return Ok(out.clone());
    }

    let relative = &project.settings.output;

    // Held to D-054 like every other path in the file, and by the same
    // function (D-112). The lexical test this used to be — reject an absolute
    // path, reject `..` — cannot see a symlink, so a project carrying
    // `escape -> /tmp` and `output: escape/film.mp4` wrote its film outside the
    // folder and reported success.
    spoonstill_core::path_safety::resolve_destination_within(
        &project.root,
        relative,
        &crate::import::StdFs,
    )
    .map_err(|_| FilmError::OutputOutsideProject {
        value: relative.display().to_string(),
    })
}

/// Ask every voice service this run will actually call whether it works, once.
///
/// "Actually call" is doing the work: a line already in the speech cache needs
/// no service, so a re-render of a finished project on a machine that has since
/// lost `edge-tts` still renders. That is the same rule the cache follows
/// everywhere else — the question is never "could this need work", it is
/// "does this need work".
fn check_voice_service(
    project: &Project,
    cache: &AudioCache,
    log: &dyn Diagnostics,
) -> Result<(), FilmError> {
    // Ordered by first appearance rather than sorted: with one provider it
    // makes no difference, and with two the operator reads about theirs in the
    // order their project names them.
    let mut wanted: Vec<(String, usize)> = Vec::new();
    for scene in &project.scenes {
        let Some(id) = crate::audio::provider_needed(cache, &scene.spec.source) else {
            continue;
        };
        match wanted.iter_mut().find(|(name, _)| name == id) {
            Some((_, count)) => *count += 1,
            None => wanted.push((id.to_owned(), 1)),
        }
    }

    for (id, scenes) in wanted {
        let engine = match crate::tts::provider(&id) {
            Ok(engine) => engine,
            Err(e) => {
                return Err(FilmError::VoiceService {
                    provider: id,
                    detail: e.to_string(),
                    scenes,
                });
            }
        };
        if let crate::tts::Availability::Missing(remedy) = engine.availability() {
            return Err(FilmError::VoiceService {
                provider: id,
                detail: remedy.to_string(),
                scenes,
            });
        }
        log.record(
            &spoonstill_core::diagnostics::Event::info("tts", "voice service is ready")
                .with("provider", &id)
                .with("scenes", scenes.to_string()),
        );
    }
    Ok(())
}

/// Say so when the `edge-tts` this run will call is older than the first one
/// that asks again by itself when the service drops a line before any audio
/// (D-231): only when some line needs it, and before the pool, where a
/// warning is read. The `--version` it reads is the one the check above
/// already ran.
///
/// Said rather than fixed: updating fetches from the network, which happens
/// only when the operator presses Update (D-012, D-207).
fn advise_on_voice_tool(
    project: &Project,
    cache: &AudioCache,
    log: &dyn Diagnostics,
    on_event: &(dyn Fn(FilmEvent) + Sync),
) {
    let needs_edge = project.scenes.iter().any(|scene| {
        crate::audio::provider_needed(cache, &scene.spec.source)
            .is_some_and(|id| id.eq_ignore_ascii_case(spoonstill_tts::edge::ID))
    });
    if !needs_edge {
        return;
    }
    let edge = spoonstill_tts::edge::Edge::from_env();
    if let Some(detail) = spoonstill_tts::edge::outdated(edge.program()) {
        log.record(
            &Event::warn("tts", "speech tool is out of date").with("detail", detail.clone()),
        );
        on_event(FilmEvent::Warned { detail });
    }
}

/// Do `work` with the voice service watched beside it ([`watch_voice_service`]).
///
/// The watch ends when the work does, however it does. It used to wait for a
/// flag that a panic never set, so a render that had one never ended and could
/// not be stopped (D-253).
fn with_the_voice_watched<T>(
    log: &dyn Diagnostics,
    on_event: &(dyn Fn(FilmEvent) + Sync),
    work: impl FnOnce() -> T,
) -> T {
    struct Finished<'a>(&'a std::sync::atomic::AtomicBool);
    impl Drop for Finished<'_> {
        fn drop(&mut self) {
            self.0.store(true, std::sync::atomic::Ordering::Release);
        }
    }
    let finished = std::sync::atomic::AtomicBool::new(false);
    std::thread::scope(|scope| {
        scope.spawn(|| watch_voice_service(&finished, log, on_event));
        let _finished = Finished(&finished);
        work()
    })
}

/// Say so, once per streak, when the voice service starts turning this machine
/// away during a render (D-199). Polls the process-wide gate until `finished`.
///
/// A streak already in progress when the render started was announced by the
/// render that saw it begin — in the window, an earlier render in the same
/// process — and is announced again here only if this render is the one now
/// waiting on it, which is the same thing from the operator's side.
fn watch_voice_service(
    finished: &std::sync::atomic::AtomicBool,
    log: &dyn Diagnostics,
    on_event: &(dyn Fn(FilmEvent) + Sync),
) {
    let gate = spoonstill_tts::pace::Gate::shared();
    let mut told = None;
    // Which report of the waiting state was sent last: `None` for "not
    // waiting", otherwise how many `WAITING_REPORT_EVERY` into the streak.
    let mut reported: Option<u64> = None;
    while !finished.load(std::sync::atomic::Ordering::Acquire) {
        let now = std::time::Instant::now();
        let waiting = gate.throttle().map(|t| t.for_how_long.as_secs());
        let step = waiting.map(|s| s / WAITING_REPORT_EVERY.as_secs());
        if step != reported {
            reported = step;
            on_event(FilmEvent::VoiceWaiting { seconds: waiting });
        }
        if let Some(throttle) = gate.throttle()
            && worth_announcing(told, throttle.episode, now)
        {
            told = Some((throttle.episode, now));
            let offline = spoonstill_tts::edge::lost_network(&throttle.said);
            let detail = if offline {
                LOST_NETWORK_WARNING
            } else {
                throttle_warning(throttle.spoken_any)
            };
            log.record(
                &Event::warn(
                    "render",
                    if offline {
                        "this machine lost its connection to the voice service"
                    } else {
                        "voice service turned this machine away"
                    },
                )
                .with("said", throttle.said.clone()),
            );
            on_event(FilmEvent::Warned {
                detail: detail.to_owned(),
            });
        }
        std::thread::sleep(std::time::Duration::from_millis(250));
    }
}

/// How often [`FilmEvent::VoiceWaiting`] says how long the wait has lasted.
const WAITING_REPORT_EVERY: std::time::Duration = std::time::Duration::from_secs(15);

/// How often a throttle is announced at most, however many streaks it has.
const ANNOUNCE_AT_MOST_EVERY: std::time::Duration = std::time::Duration::from_secs(10 * 60);

/// Whether a streak is worth saying out loud: it is a new one, and the last
/// announcement is long enough ago. A service that lets one line through every
/// few minutes begins a new streak each time — measured on 2026-10-07 — and a
/// warning per line through a half-hour wait is noise, not information.
fn worth_announcing(
    told: Option<(u64, std::time::Instant)>,
    episode: u64,
    now: std::time::Instant,
) -> bool {
    match told {
        None => true,
        Some((last, at)) => {
            last != episode && now.saturating_duration_since(at) >= ANNOUNCE_AT_MOST_EVERY
        }
    }
}

/// What [`watch_voice_service`] says when the network went, not the service
/// (D-212). Only reachable once a line has been spoken: before that a lost
/// network fails the render in seconds, as it always has.
const LOST_NETWORK_WARNING: &str = "This machine lost its connection to Microsoft's voice \
     service partway through. This render is waiting for it to come back (up to an \
     hour) and keeps rendering every scene whose line is already spoken; nothing is \
     lost if you stop and render again later";

/// The sentence [`watch_voice_service`] says.
const fn throttle_warning(spoken_any: bool) -> &'static str {
    if spoken_any {
        "Microsoft's voice service has stopped answering for now — it does this \
         after a few hundred lines. This render is waiting for it (up to an hour) \
         and keeps rendering every scene whose line is already spoken; \
         nothing is lost if you stop and render again later"
    } else {
        // D-205: the same sentence said "up to an hour" here too, and this is
        // the branch where `Pace::patience_cold` applies — measured on
        // 2026-10-15, a render that printed "up to an hour" gave up after
        // **five minutes**. A machine that has spoken nothing is far more
        // likely to be a blocked network than a throttle, which is the whole
        // reason D-199 gave it a shorter patience; telling it to settle in for
        // an hour is the message disagreeing with the code (D-151), and it
        // lands on exactly the operator least able to tell which it is.
        "Microsoft's voice service is not answering this machine, and no line \
         has been spoken yet — so this may be a throttle or it may be your \
         network, VPN or firewall. This render waits a few minutes before \
         giving up, and keeps every scene whose line is already spoken"
    }
}

/// How many more times a line the voice service faltered on is asked for,
/// after every other line has had its turn (D-231). Each time is the
/// provider's whole ladder of attempts again, not one request.
const LATER_ROUNDS: u32 = 2;

/// How long a change in the number of scene workers is given before the next
/// one is considered (D-243).
///
/// A 4K worker holds what it is going to hold within about two seconds of
/// starting. D-234's eight took a machine down because they all started at
/// once on one reading.
const WORKERS_SETTLE: std::time::Duration = std::time::Duration::from_secs(5);

/// How long a line waits after failing before it is asked for again (D-231).
///
/// Only felt at the end of a run: a line that failed early waits behind every
/// other scene anyway. One near the end would otherwise be asked again the
/// moment it failed, into the same bad minute.
const LATER_PAUSE: std::time::Duration = std::time::Duration::from_secs(30);

/// How many lines in a row may fail that way, with none spoken between, before
/// the trouble is the run's rather than the lines' (D-231).
///
/// Twice the audio workers: every worker in flight when a service goes away
/// fails together, so fewer would stop on one bad moment, and the second
/// round of them failing too is what says it has not come back. Never fewer
/// than eight, so a single-worker render is not stopped by a short bad patch.
fn later_streak(audio_jobs: usize) -> usize {
    audio_jobs.saturating_mul(2).max(8)
}

/// Resolve every narration and render every segment, overlapping the two
/// (D-146, `findings.md` F-12).
///
/// These used to be two functions with a barrier between them, and in 4531
/// rows of the author's production log the two phases **never once
/// overlapped**: 78 seconds of a 320-second render had ten cores doing nothing
/// while `edge-tts` waited on the network, and then the network sat idle for
/// the 228 seconds of encoding that followed. A scene needs only *its own*
/// narration measured before it can be planned, so the barrier enforced more
/// than the dependency required.
///
/// **D-077 is not threatened.** Scene identity comes from content and index,
/// never from completion order, so a pipelined run produces the same film byte
/// for byte — which is gate 3, not a comment.
///
/// **D-002's pre-flight stays**, and stays *before* both pools: the whole point
/// of asking the voice service one question up front is that five hundred
/// scenes should not discover its absence one process at a time.
#[allow(clippy::too_many_arguments)]
fn resolve_and_render(
    project: &Project,
    options: &RenderProjectOptions,
    audio_jobs: usize,
    jobs: usize,
    most_jobs: usize,
    segments_dir: &Path,
    output: OutputSpec,
    encode: &EncodeSettings,
    tools: &Tools,
    cancel: &Cancel,
    log: &dyn Diagnostics,
    on_event: &(dyn Fn(FilmEvent) + Sync),
) -> Result<(Vec<ResolvedAudio>, Vec<Segment>), FilmError> {
    let cache = AudioCache::in_project(&project.root)
        .expecting(project.scenes.iter().map(|scene| &scene.spec.source));
    // What a render that was killed outright left in the cache goes before
    // this one starts (D-232). `render.lock` is held, so no other render of
    // this project is writing here.
    let swept = cache.sweep_abandoned();
    if swept > 0 {
        log.record(
            &Event::info("render", "removed what a stopped render left")
                .with("bytes", swept.to_string()),
        );
    }
    let policy = &crate::audio::AudioPolicy {
        trim: spoonstill_media::audio::Trim {
            head_seconds: project.settings.trim_head,
            tail_seconds: project.settings.trim_tail,
        },
    };

    // Before either pool: is the voice service even there? (D-002, D-094.)
    //
    // Every scene that needs speech would otherwise discover this for itself,
    // which at n=500 means five hundred processes failing one at a time, and
    // — if the scenes needing speech come late — forty minutes of rendering
    // thrown away to learn something one `--version` call knew at the start.
    check_voice_service(project, &cache, log)?;
    advise_on_voice_tool(project, &cache, log, on_event);
    let warm_voicekit = std::sync::Mutex::new(Some(spoonstill_tts::kokoro::warm_for_render(
        crate::capacity::total_memory_bytes(),
    )));

    let project_id = project_id(&project.root);
    let occurrences = occurrences_of(project);

    let image_hashes = ImageHashes::default();
    // The cuts are planned beside the narration, not before it (D-231). A
    // cold Recap render reads every picture first — on 2026-12-18, 720 of
    // them took 305 s for the bubbles and 292 s for depth on an 8-core
    // Windows machine, every core busy — and the voice service, which needs
    // none of that, sat idle for the whole ten minutes. Only a segment needs
    // the cuts, so only a segment waits for them.
    let cuts: std::sync::OnceLock<Option<Cuts>> = std::sync::OnceLock::new();
    // Scenes whose narration needs no voice service go first (D-199): a
    // recording, silence, or a line already in the speech cache. Otherwise a
    // few lines the service is throttling occupy every audio worker and the
    // scenes ready behind them wait with the encoders idle. Stable within each
    // half, so a cold project still speaks in film order.
    let (ready, waiting): (Vec<usize>, Vec<usize>) = (0..project.scenes.len()).partition(|&i| {
        crate::audio::provider_needed(&cache, &project.scenes[i].spec.source).is_none()
    });
    let order: Vec<usize> = ready.into_iter().chain(waiting).collect();
    // A line the voice service faltered on goes to the back of the queue
    // rather than stopping the film (D-231).
    let later = |error: &AudioError| error.worth_asking_later();
    // Said when the pool really sends a line back, never of the last try.
    let requeued = |index: usize, error: &AudioError| {
        let id = project
            .scenes
            .get(index)
            .map_or_else(|| index.to_string(), |s| s.spec.id.as_str().to_owned());
        log.record(
            &Event::warn("render", "line asked for again later")
                .with("scene", id.clone())
                .with("detail", error.to_string()),
        );
        on_event(FilmEvent::Retrying {
            index,
            id,
            detail: error.to_string(),
            drawing: false,
        });
    };
    let requeue = pool::Requeue {
        later: &later,
        rounds: LATER_ROUNDS,
        streak: later_streak(audio_jobs),
        pause: LATER_PAUSE,
        requeued: &requeued,
    };
    // The scene workers follow the machine (D-243): one more when another
    // fits, one fewer when memory runs short, a few seconds apart.
    let graphics = !encode.encoder.is_software();
    let begun: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    let room = |_| {
        room_once_drawing(begun.get().map(std::time::Instant::elapsed), || {
            capacity::room_now(output, graphics, capacity::free_memory_bytes())
        })
    };
    let changed = |running: usize| {
        log.record(
            &Event::info("render", "scene workers changed").with("jobs", running.to_string()),
        );
        on_event(FilmEvent::Workers { jobs: running });
    };
    // Every line is spoken and every word heard: the voice's models leave,
    // and what they held is there for another scene worker (D-243).
    let narrated = || {
        let models = warm_voicekit.lock().ok().and_then(|mut held| held.take());
        drop(models);
    };
    let workers = pool::Elastic {
        start: jobs,
        most: most_jobs,
        every: WORKERS_SETTLE,
        room: &room,
        changed: &changed,
        first_done: &narrated,
    };
    // One scene's segment. `last` when a failure is the end of it.
    let draw = |index: usize, scene: &ResolvedScene, audio: &ResolvedAudio, last: bool| {
        let result = plan_scene(
            project,
            options,
            &project_id,
            index,
            scene,
            audio,
            occurrences[index],
            segments_dir,
            output,
            encode,
            &image_hashes,
            cuts.wait().as_ref(),
            cancel,
            log,
        )
        .and_then(|plan| render_one(tools, &plan, cancel, log));
        let id = scene.spec.id.as_str().to_owned();
        match &result {
            Ok(segment) => on_event(FilmEvent::Segment {
                index,
                id,
                frames: segment.frames,
                duration: segment.duration,
                reused: segment.reused,
            }),
            Err(error) if error.was_stopped() => {}
            // Not a failure yet, as with a line: it is tried again below.
            Err(error) if !last && error.may_pass() => on_event(FilmEvent::Retrying {
                index,
                id,
                detail: error.to_string(),
                drawing: true,
            }),
            Err(error) => on_event(FilmEvent::Failed {
                index,
                id,
                detail: error.to_string(),
            }),
        }
        result
    };
    let (audio_outcomes, mut segment_outcomes) = std::thread::scope(|scope| {
        scope.spawn(|| {
            // Released whatever happens here: a segment worker waiting on
            // these cuts must never wait for ever (see `Planning`).
            let planning = Planning {
                cuts: &cuts,
                cancel,
            };
            let planned = plan_cuts(
                project,
                options,
                &project_id,
                &occurrences,
                &image_hashes,
                tools,
                cancel,
                log,
                on_event,
            );
            let _ = cuts.set(planned);
            let _ = begun.set(std::time::Instant::now());
            drop(planning);
        });
        pool::pipeline_requeuing(
            &project.scenes,
            &order,
            audio_jobs,
            &workers,
            cancel,
            &requeue,
            |index, scene: &ResolvedScene| -> Result<ResolvedAudio, AudioError> {
                let resolved = crate::audio::resolve(
                    &cache,
                    tools,
                    &scene.spec.source,
                    scene.audio.as_deref(),
                    policy,
                    cancel,
                    log,
                );
                // The words are heard here, beside the speaking, and kept
                // where the scene looks for them, so nothing drawn later has
                // to load a model (D-243). A failure is not reported from
                // here: the scene asks again and says so.
                if let Ok(audio) = &resolved
                    && let Some(text) = words_to_hear(project, options, scene, audio)
                {
                    let _ = heard_words(
                        project,
                        audio,
                        text,
                        cancel,
                        u32::try_from(index).unwrap_or(u32::MAX),
                        &spoonstill_core::diagnostics::Noop,
                    );
                }
                match &resolved {
                    Ok(audio) => on_event(FilmEvent::Audio {
                        index,
                        id: scene.spec.id.as_str().to_owned(),
                        kind: audio.kind,
                        duration: audio.duration,
                        reused: audio.reused,
                    }),
                    // Not a failure yet: the pool asks for it again after the
                    // rest, and says `Failed` below only if that never works.
                    Err(error) if error.worth_asking_later() => {}
                    // Nor is a run that was stopped: it ends with one
                    // sentence of its own (D-186, D-238).
                    Err(error) if error.was_stopped() => {}
                    Err(error) => on_event(FilmEvent::Failed {
                        index,
                        id: scene.spec.id.as_str().to_owned(),
                        detail: error.to_string(),
                    }),
                }
                resolved
            },
            |index, scene: &ResolvedScene, audio: &ResolvedAudio| draw(index, scene, audio, false),
        )
    });

    // What could not be drawn beside the others is drawn once more, alone
    // (D-254): most of what stops one scene of hundreds is a machine that had
    // no memory for it just then. Not for a film that a line already stopped.
    let narrated = |index: usize| match audio_outcomes.get(index) {
        Some(Outcome::Done(Ok(audio))) => Some(audio),
        _ => None,
    };
    let whole = (0..project.scenes.len()).all(|index| narrated(index).is_some());
    draw_again(
        &mut segment_outcomes,
        &|| cancel.is_requested(),
        |index| {
            let audio = narrated(index).filter(|_| whole)?;
            Some(draw(index, project.scenes.get(index)?, audio, true))
        },
        |index, error| {
            on_event(FilmEvent::Failed {
                index,
                id: project
                    .scenes
                    .get(index)
                    .map_or_else(|| index.to_string(), |s| s.spec.id.as_str().to_owned()),
                detail: error.to_string(),
            });
        },
    );

    // The lines that were asked for again and never spoken are failures now,
    // and said as such on the surface that showed them as retrying (D-231).
    for (index, outcome) in audio_outcomes.iter().enumerate() {
        if let Outcome::Done(Err(error)) = outcome
            && !cancel.is_requested()
            && error.worth_asking_later()
            && let Some(scene) = project.scenes.get(index)
        {
            on_event(FilmEvent::Failed {
                index,
                id: scene.spec.id.as_str().to_owned(),
                detail: error.to_string(),
            });
        }
    }

    // The narrations first, and the order matters: a scene whose narration
    // failed has no segment, so reporting the segment list would name the
    // consequence rather than the cause.
    let audio = collect(project, audio_outcomes, cancel).map_err(|stopped| match stopped {
        Stopped::Cancelled => FilmError::Cancelled,
        Stopped::Failed(failed) => FilmError::Audio {
            failures: failed.failures,
            not_started: failed.not_started,
        },
    })?;
    let rendered = collect(project, segment_outcomes, cancel).map_err(|stopped| match stopped {
        Stopped::Cancelled => FilmError::Cancelled,
        Stopped::Failed(failed) => FilmError::Render {
            failures: failed.failures,
            not_started: failed.not_started,
        },
    })?;

    Ok((audio, rendered))
}

/// Whether another scene worker fits, `drawing_for` being how long there has
/// been anything to draw.
///
/// Not before the workers there are have taken their memory (D-254). While the
/// pictures are read every one of them waits for the cuts and holds nothing,
/// so what is free says that another fits: a 4K film begun with room for one
/// had seven waiting after forty seconds, which then all began at once and
/// left the machine with nothing.
fn room_once_drawing(
    drawing_for: Option<std::time::Duration>,
    room: impl FnOnce() -> pool::Room,
) -> pool::Room {
    match drawing_for {
        Some(long) if long >= WORKERS_SETTLE => room(),
        _ => pool::Room::Enough,
    }
}

/// How many scenes in a row may fail a second time before the trouble is the
/// run's rather than theirs (D-254): a full disk stops every one of them, and
/// says so as well three times as five hundred.
const FAILED_AGAIN: usize = 3;

/// Draw once more, one at a time, the scenes that failed in a way that may
/// pass (D-254). `again` draws one, or is `None` when there is no use in it;
/// `given_up` is told of each that was put off and is not drawn again.
fn draw_again<T>(
    outcomes: &mut [Outcome<Result<T, MediaError>>],
    stopped: &dyn Fn() -> bool,
    mut again: impl FnMut(usize) -> Option<Result<T, MediaError>>,
    mut given_up: impl FnMut(usize, &MediaError),
) {
    let mut in_a_row = 0;
    for (index, outcome) in outcomes.iter_mut().enumerate() {
        let Outcome::Done(Err(error)) = outcome else {
            continue;
        };
        if !error.may_pass() {
            continue;
        }
        if stopped() {
            return;
        }
        let second = if in_a_row < FAILED_AGAIN {
            again(index)
        } else {
            None
        };
        match second {
            Some(result) => {
                in_a_row = if result.is_ok() { 0 } else { in_a_row + 1 };
                *outcome = Outcome::Done(result);
            }
            None => given_up(index, error),
        }
    }
}

/// A segment, and whether this run had to make it.
struct Segment {
    path: PathBuf,
    frames: u32,
    duration: f64,
    reused: bool,
    /// What this scene says in the subtitle file, timed from the scene's own
    /// first frame (D-214). Empty unless a file was asked for.
    captions: Vec<Cue>,
}

/// The cuts being planned beside the narration (D-231), released when it is
/// dropped — normally just after they are set, and during a panic otherwise.
///
/// A segment worker blocks on the cell until it holds something, so a
/// planning thread that died without setting it would hang every one of them
/// and the run with them. Dropped unset, this stops the run first: nothing
/// more is admitted, and a worker already waiting goes on with no cuts into a
/// render that sees the stop before it draws a frame. The panic then reaches
/// the caller from the scope, as it always did.
struct Planning<'a> {
    cuts: &'a std::sync::OnceLock<Option<Cuts>>,
    cancel: &'a Cancel,
}

impl Drop for Planning<'_> {
    fn drop(&mut self) {
        if self.cuts.get().is_none() {
            self.cancel.request();
            let _ = self.cuts.set(None);
        }
    }
}

/// One read per photograph, however many scenes use it (D-173).
///
/// **This is D-108 one layer along, and it is deliberately the same shape.**
///
/// ## The case it is for, stated because it is narrower than it looks
///
/// It hits only when **two scenes resolve to one path**, and measured on an
/// ordinary project that never happens: `fixtures/projects/renderable` renders
/// six scenes with **six misses and no hits**, because convention mode gives
/// every scene its own file and manifest mode derives the scene id from the
/// image stem, so naming one image twice is a `DuplicateId` error. What is
/// left is a link — `img/a.jpg` and a symlink beside it are two scene ids and
/// one resolved path — which is also the shape D-153's `occurrences_of` counts.
///
/// Where it does hit it is worth having, because D-126 records how large one of
/// these can be: *"a still can be a 400 MB scan"*. Measured, eight scenes over
/// one 103 MB photograph: at `--jobs 1`, **7.94–8.30 s with against 9.13–9.94 s
/// without** — about 170 ms per avoided read. At `--jobs 4` the difference is
/// inside the noise, because the reads overlap with encoding.
///
/// ## Why it is single-flight rather than check-unlock-read-lock-insert
///
/// Not for a number: the two are indistinguishable at `--jobs 4` here, since
/// the duplicate concurrent reads come out of the page cache. It is because the
/// cost of the racy version is `jobs` reads rather than one, bounded by nothing
/// the machine promises — and `CLAUDE.md` records this author working from a
/// network volume, where a second read of a 400 MB scan is not a memcpy.
///
/// ## And it is not a pass before the pipeline
///
/// That would be the obvious alternative and it is worse: it reads every
/// photograph in the project before the first narration is even requested,
/// putting a barrier back in front of the network stage D-146 exists to
/// overlap, and paying it in full on the ordinary project where nothing
/// repeats.
#[derive(Default)]
struct ImageHashes {
    entries: Mutex<HashMap<PathBuf, Arc<Mutex<Option<String>>>>>,
}

impl ImageHashes {
    /// The cell one photograph's answer lives in, making it if nobody has.
    ///
    /// Two locks and the order between them is the whole design: the **map**
    /// lock is held only long enough to claim a cell, and the **cell** lock is
    /// held across the read. So two workers wanting one photograph queue behind
    /// each other, and two wanting different ones never meet. Taking the map
    /// lock across the read instead would serialize every photograph in the
    /// project behind whichever one is being read.
    fn entry_for(&self, image: &Path) -> Arc<Mutex<Option<String>>> {
        let mut map = self
            .entries
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        Arc::clone(map.entry(image.to_path_buf()).or_default())
    }

    /// The photograph's content hash, reading it if nobody has yet.
    ///
    /// `read` is a parameter rather than a call so a test can count the reads
    /// (D-144's shape) — what this type exists for is *how many times the file
    /// is opened*, and nothing observable from outside can show that.
    ///
    /// A failed read leaves the cell empty rather than remembering the failure:
    /// a volume that went away for one scene has not made that photograph
    /// permanently unhashable, and the next scene to want it should find out
    /// for itself.
    fn of(
        &self,
        image: &Path,
        read: impl FnOnce(&Path) -> Result<String, MediaError>,
    ) -> Result<String, MediaError> {
        let entry = self.entry_for(image);
        let mut answer = entry
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(hash) = answer.as_deref() {
            return Ok(hash.to_owned());
        }
        let hash = read(image)?;
        *answer = Some(hash.clone());
        Ok(hash)
    }
}

/// At how many steps of a move the writing in the picture is looked for, for
/// the captions to keep clear of (D-253). Between two of them the longest pan
/// goes a quarter as far as captions are tall.
const LOOKS: u32 = 4;

/// The same for a planned shot, which goes further and may cut on its way.
const LOOKS_AT_A_SHOT: u32 = 16;

/// Everything about one scene's segment that is fixed before it is encoded.
///
/// **Nothing here depends on which worker runs it, or on what order the
/// workers ran in** — that is D-077, and it is what makes the overlap in
/// [`resolve_and_render`] safe. The inputs are the scene's own content, its
/// index in the film, and this run's settings; the outputs are a
/// content-addressed name and a frame count.
#[allow(clippy::too_many_arguments)]
fn plan_scene(
    project: &Project,
    options: &RenderProjectOptions,
    project_id: &str,
    index: usize,
    scene: &ResolvedScene,
    audio: &ResolvedAudio,
    occurrence: u32,
    segments_dir: &Path,
    output: OutputSpec,
    encode: &EncodeSettings,
    image_hashes: &ImageHashes,
    cuts: Option<&Cuts>,
    cancel: &Cancel,
    log: &dyn Diagnostics,
) -> Result<Plan, MediaError> {
    let placed = cuts.map(|cuts| cuts.of(index, scene));
    let scene = placed.as_deref().unwrap_or(scene);
    let narration = audio.duration;
    let frames = timing::frames_for_duration(narration, output.fps());
    // One implementation, in `spoonstill-media` (D-126). This used to be a
    // second streaming loop here, and the pair had to agree on the cache
    // key for `still render` and `still render-scene` to share a segment.
    let content = image_hashes.of(&scene.image, spoonstill_media::scene::hash_file)?;

    let index32 = u32::try_from(index).unwrap_or(u32::MAX);
    let mut motion = motion_for(
        &scene.spec.motion,
        project_id,
        index32,
        occurrence,
        &content,
        project,
        options.camera.unwrap_or(project.settings.camera),
    );
    let mut living: Option<LivingShot> = None;
    let mut panels: Vec<Vec<Spot>> = Vec::new();
    let mut on_screen_then: Vec<OnScreen> = Vec::new();
    let transition = match cuts {
        Some(cuts) => {
            let seconds = timing::duration_for_frames(frames, output.fps());
            motion.shot = cuts.shots.get(index).map(|shot| shot.lasting(seconds));
            living = cuts.living.get(index).cloned().flatten();
            panels = cuts.panels.get(index).cloned().unwrap_or_default();
            if let Some(shot) = motion.shot.filter(|shot| shot.parts() > 0) {
                record_page(scene, index, &shot, log);
            }
            if let Some(geometry) = scene.geometry {
                let looks = motion.shot.map_or(LOOKS, |_| LOOKS_AT_A_SHOT);
                let fit = project.settings.fit;
                on_screen_then = (0..=looks)
                    .map(|look| {
                        let p = f64::from(look) / f64::from(looks);
                        let now = |all: &Vec<Vec<Area>>| -> Vec<Area> {
                            let all = all.get(index).into_iter().flatten();
                            all.map(|&area| seen_at(geometry, output, fit, motion, area, p))
                                .collect()
                        };
                        OnScreen {
                            writing: now(&cuts.writing),
                            faces: now(&cuts.faces),
                        }
                    })
                    .collect();
            }
            cuts.for_scene(index, project, image_hashes, frames, output)?
        }
        None => None,
    };
    let captions = captions_for(
        project,
        options,
        scene,
        audio,
        &on_screen_then,
        index32,
        cancel,
        log,
    )?;
    // Burned in or not is one decision and the file is another: a scene's
    // words reach the picture only when subtitles are on, and the cache key
    // only when they reach the picture. Asking for the file alone therefore
    // re-renders nothing.
    let burn = options.subtitles.unwrap_or(project.settings.subtitles);
    let subtitles = captions.clone().filter(|_| burn);
    // A Story picture moves as its caption changes (D-259), which is only known
    // now, and only happens where there is one to be seen.
    let mut beat = None;
    let mut closes = false;
    if let Some(told) = cuts.and_then(|cuts| cuts.told.get(index)) {
        let cues = subtitles.iter().flat_map(|spec| &spec.cues);
        let changes: Vec<f64> = cues.map(|cue| cue.start).collect();
        let seconds = timing::duration_for_frames(frames, output.fps());
        motion.shot = (motion.shot).map(|shot| shot.begun_at(&changes, story::WITH_THE_WORDS));
        let planned = told.shot.seconds();
        beat = (told.beat).and_then(|beat| beat.lasting(planned, seconds, &changes));
        closes = told.closes;
    }
    // Drawn only under a planned Recap shot; anywhere else the map is unused
    // and must not key the segment.
    let living = living.filter(|_| motion.shot.is_some());
    let living_key = living.as_ref().map(|shot| living_key(shot, scene));
    let key = segment_key(
        &content,
        audio.key,
        frames,
        motion,
        output,
        encode,
        subtitles.as_ref(),
        transition.as_ref().map(|(_, key)| key.as_str()),
        living_key.as_deref(),
        place_key(project, scene).as_deref(),
        lit_key(&panels).as_deref(),
        told_key(beat, closes).as_deref(),
    );

    Ok(Plan {
        request: SceneRequest {
            image: scene.image.clone(),
            audio: audio.path.clone(),
            // **The key alone** (D-153). This used to be
            // `seg-{index:04}-{key:016x}.mp4`, and the index in the *name* is
            // D-140's defect one layer down: with a stable motion seed the key
            // of a moved scene is unchanged, and the lookup still missed
            // because the file it looked for was named after where the scene
            // used to sit. The index bought legibility in `ls` and cost every
            // reorder a full re-encode.
            out: segments_dir.join(format!("seg-{key:016x}.mp4")),
            // Named like any other, so it is swept like any other, and never
            // looked for: the next render draws the living picture (D-253).
            stand_in: Some(segments_dir.join(format!(
                "seg-{:016x}.mp4",
                hash::fnv1a_prefixed(&[&key.to_le_bytes(), b"flat"])
            ))),
            output,
            fit: project.settings.fit,
            motion: Some(motion),
            project_id: project_id.to_owned(),
            scene_index: index32,
            encode: encode.clone(),
            subtitles,
            transition: transition.map(|(cut, _)| cut),
            living,
            panels,
            beat,
            closes,
            source_geometry: scene.geometry,
            narration_duration: Some(narration),
        },
        frames,
        captions: if wants_subtitle_file(project, options) {
            captions.map(|spec| spec.cues).unwrap_or_default()
        } else {
            Vec::new()
        },
    })
}

/// What is decided about a film before any of its scenes renders (D-221,
/// D-254): what the camera does in each scene, how each scene begins, and where
/// its picture has writing.
///
/// For the whole film at once, because the first two look at their neighbours:
/// what was done a moment ago is not done again. What a transition shows of the
/// scene before it is drawn from that scene's still and shot, which are known
/// before either has a narration — so the pool still renders scenes in any
/// order.
#[derive(Default)]
struct Cuts {
    /// How each scene begins. `None` is a plain cut: no frame of the scene
    /// before it is drawn, and nothing of that scene is in its key.
    kinds: Vec<Option<Drawn>>,
    /// Each scene's shot, as long as it was planned to be.
    shots: Vec<Shot>,
    /// Each scene's living picture, where its depth was read (D-225).
    living: Vec<Option<LivingShot>>,
    /// The writing in each scene's picture, as places on the frame.
    writing: Vec<Vec<Area>>,
    /// The faces in each scene's picture, where the kit found some.
    faces: Vec<Vec<Area>>,
    /// The panels of each scene's page, corner by corner on the canvas, in the
    /// order its shot goes to them (D-255). None for a picture that is one
    /// drawing, or that is shown whole.
    panels: Vec<Vec<Vec<Spot>>>,
    /// How each scene's picture measures, with the part of it that this film
    /// keeps when it crops. Empty for a film with no shots.
    places: Vec<Option<SourceGeometry>>,
    /// How each scene is told, in a film under the Story camera (D-259); empty
    /// in any other. Its shots and cuts are in `shots` and `kinds` as well, as
    /// any film's are.
    told: Vec<Told>,
}

impl Cuts {
    /// A scene as this film shows it.
    fn of<'a>(
        &self,
        index: usize,
        scene: &'a ResolvedScene,
    ) -> std::borrow::Cow<'a, ResolvedScene> {
        match self.places.get(index) {
            Some(place) if *place != scene.geometry => {
                let geometry = *place;
                std::borrow::Cow::Owned(ResolvedScene {
                    geometry,
                    ..scene.clone()
                })
            }
            _ => std::borrow::Cow::Borrowed(scene),
        }
    }
}

/// What draws a planned shot and the transition into it, as their segment's key
/// has it. The number goes up when the same plan would be drawn differently.
const DRAWN: &str = "reel-1";

/// The same for a shot the Story camera has (D-259), which is drawn as it is and
/// over a background that stays.
const STORY_DRAWN: &str = "story-1";

/// What else happens in a scene the Story camera tells, for its segment's key;
/// `None` for one where nothing does.
fn told_key(beat: Option<Beat>, closes: bool) -> Option<String> {
    let beat = beat.map(|beat| beat.descriptor());
    let closes = closes.then(|| format!("closes:{:.3}", story::CLOSING));
    let both: Vec<String> = beat.into_iter().chain(closes).collect();
    (!both.is_empty()).then(|| both.join("+"))
}

/// How a scene's picture is drawn when it is a panel (D-240), as its segment's
/// key has it. The number goes up when a panel would be drawn differently.
const PANEL_DRAWN: &str = "panel-1";

/// What where a picture lies on the canvas adds to its segment's key: that it is
/// a panel, or which part of it is kept when that is not the middle. `None` for
/// every other, which is drawn as it was before either was thought of.
fn place_key(project: &Project, scene: &ResolvedScene) -> Option<String> {
    if panel_of(project, scene).is_some() {
        return Some(PANEL_DRAWN.to_owned());
    }
    let geometry = scene.geometry?;
    geometry.off_the_middle()?;
    let (left, top) = geometry.kept();
    Some(format!("kept-1:{left}:{top}"))
}

/// How the panels of a page are lit (D-255), as their segment's key has it. The
/// number goes up when the same panels would be lit differently.
const PAGE_LIT: &str = "lit-1";

/// What the panels of a page add to their segment's key, and `None` for a
/// picture without any: where they are is worked out from the picture, but how
/// is not in its bytes.
fn lit_key(panels: &[Vec<Spot>]) -> Option<String> {
    let one = |panel: &Vec<Spot>| {
        let corners = panel.iter().map(|(x, y)| format!("{x:.4}/{y:.4}"));
        corners.collect::<Vec<_>>().join(",")
    };
    let all: Vec<String> = panels.iter().map(one).collect();
    (!panels.is_empty()).then(|| format!("{PAGE_LIT}:{}", all.join(";")))
}

/// How long a scene will last, as far as can be told before it is spoken: as
/// long as it says it is, or as its recording is, or as long as its words take
/// in the voice and at the speed they are asked to be read in.
fn planned_seconds(scene: &ResolvedScene) -> f64 {
    let words = shot::estimated_seconds(scene.spec.caption.as_deref());
    match &scene.spec.source {
        AudioSource::Silent { seconds } => *seconds,
        AudioSource::Tts {
            text,
            provider,
            voice,
            settings,
        } => {
            let ours = provider.0.eq_ignore_ascii_case(kokoro::ID);
            let takes = if ours {
                kokoro::takes(&voice.0, text)
            } else {
                1.0
            };
            words * takes / speed_of(&settings.values)
        }
        AudioSource::File { .. } => scene.length.unwrap_or(words),
    }
}

/// The panel a scene's picture is in this film, or `None` when it fills the
/// frame — which every scene drew before D-240, so only `Some` may reach a
/// segment's key.
fn panel_of(project: &Project, scene: &ResolvedScene) -> Option<Panel> {
    let settings = &project.settings;
    scene.geometry?.panel(&settings.output_spec, settings.fit)
}

/// What this run's scenes need decided first: the shots and cuts of a Recap or
/// a Story film, and where the writing is for a look that keeps clear of it. `None` for
/// a film that needs neither, which is drawn as it always was.
#[allow(clippy::too_many_arguments)]
fn plan_cuts(
    project: &Project,
    options: &RenderProjectOptions,
    project_id: &str,
    occurrences: &[u32],
    image_hashes: &ImageHashes,
    tools: &Tools,
    cancel: &Cancel,
    log: &dyn Diagnostics,
    on_event: &(dyn Fn(FilmEvent) + Sync),
) -> Option<Cuts> {
    let camera = options.camera.unwrap_or(project.settings.camera);
    let keeps_clear = options.subtitles.unwrap_or(project.settings.subtitles)
        && options
            .subtitle_theme
            .unwrap_or(project.settings.subtitle_theme)
            .steps_aside();
    if !camera.is_planned() && !keeps_clear {
        return None;
    }
    let seen = pictures_seen(project, image_hashes, tools, cancel, log, on_event);
    if !camera.is_planned() {
        let writing = (project.scenes.iter().zip(&seen))
            .map(|(scene, seen)| on_the_frame(project, scene, &seen.rows))
            .collect();
        return Some(Cuts {
            writing,
            ..Cuts::default()
        });
    }

    // A Story picture is one picture, and only comes closer.
    let lives = camera == Camera::Recap && options.living.unwrap_or(true);
    let looked = pictures_looked_at(project, lives, image_hashes, tools, cancel, log, on_event);
    // A still that cannot be read has no name here; its scene fails on its own,
    // with its own message, later.
    let pictures: Vec<String> = (project.scenes.iter())
        .map(|scene| {
            image_hashes
                .of(&scene.image, spoonstill_media::scene::hash_file)
                .unwrap_or_default()
        })
        .collect();
    let of_look = |looked: &Looked| looked.look.as_ref().map(|look| (look.mood, look.place));
    let (moods, places): (Vec<_>, Vec<_>) = (looked.iter())
        .map(|looked| of_look(looked).unwrap_or((VisualMood::Normal, None)))
        .unzip();
    let moods = look::telling(&moods);
    let nothing = Look::default();
    let written: Vec<Vec<Words>> = (looked.iter().zip(&seen))
        .map(|(looked, seen)| written_in(looked.look.as_ref().unwrap_or(&nothing), seen))
        .collect();
    // From here on every picture is where this film shows it.
    let film: Vec<ResolvedScene> = (project.scenes.iter().zip(&looked).zip(&written))
        .map(|((scene, looked), words)| kept_in_the_film(project, scene, looked, words))
        .collect();
    let writing: Vec<Vec<Area>> = (film.iter().zip(&seen))
        .map(|(scene, seen)| on_the_frame(project, scene, &seen.rows))
        .collect();
    let is_to_read = |words: &[Words]| {
        let size = |area: &Area| (area.right - area.left) * area.height();
        words.iter().map(|words| size(&words.area)).sum::<f64>() >= MOSTLY_WRITING
    };
    let moments: Vec<Moment> = (project.scenes.iter().zip(&pictures).zip(occurrences))
        .zip(moods.iter().zip(&written))
        .map(|(((scene, picture), occurrence), (&mood, words))| Moment {
            text: scene.spec.caption.as_deref().unwrap_or_default(),
            seconds: planned_seconds(scene),
            mood,
            to_read: is_to_read(words) || mood == VisualMood::System,
            // Seeded by the picture, as the camera is (D-153), so a reordered
            // film keeps most of its shots and cuts.
            seed: hash::fnv1a_fields(&[
                b"cut-seed-v1",
                project_id.as_bytes(),
                picture.as_bytes(),
                &occurrence.to_le_bytes(),
            ]),
        })
        .collect();
    let accents = accent::plan(&moments);
    let weighs = |k: usize, accent: Accent| {
        let given = accents[k].as_ref().filter(|given| given.accent == accent);
        given.map_or(0.0, |given| given.weight)
    };

    let artwork = options.artwork.unwrap_or(project.settings.artwork);
    let pages: Vec<Vec<Vec<PagePanel>>> = (film.iter().zip(&seen))
        .map(|(scene, seen)| page_on_screen(project, scene, seen, artwork))
        .collect();
    let scenes: Vec<Scene> = (film.iter().zip(&moments).zip(looked.iter().zip(&seen)))
        .enumerate()
        .map(|(k, ((scene, moment), (looked, seen)))| {
            let look = (looked.look.clone()).unwrap_or_else(|| nobody_looked(moment.seed));
            let there = |area| on_screen(project, scene, area);
            Scene {
                text: moment.text,
                seconds: moment.seconds,
                energy: look::scene_energy(moment.text, moment.mood),
                heads: (look.heads.iter())
                    .filter_map(|head| there(head.area))
                    .collect(),
                bubble: look.bubble.and_then(|bubble| there(bubble.area)),
                words: (written[k].iter())
                    .filter_map(|words| {
                        let area = there(words.area)?;
                        Some(Words { area, ..*words })
                    })
                    .collect(),
                points: look.points.map(|(x, y)| {
                    let (x, y) = place_on_frame(project, scene, (x, y));
                    (x.clamp(0.0, 1.0), y.clamp(0.0, 1.0))
                }),
                panel: panel_of(project, scene),
                to_read: moment.to_read,
                stacked: seen.stacked || (!pages[k].is_empty() && seen.page.is_stacked()),
                page: (pages[k].iter())
                    .map(|panels| panels.iter().filter_map(PagePanel::on_the_canvas).collect())
                    .collect(),
                insets: seen.insets.iter().copied().filter_map(there).collect(),
                aside: spoonstill_core::inset::aside(&seen.insets)
                    .filter(|_| artwork != Artwork::Landscape && pages[k].is_empty())
                    .and_then(there)
                    .map(|area| (area, closest_to_an_inset(project, scene))),
                blow: weighs(k, Accent::Blow) > 0.0,
                most: closest(project, scene),
                lives: looked.map.is_some() && pages[k].is_empty(),
                seed: moment.seed,
            }
        })
        .collect();
    let same = |k: usize| !pictures[k].is_empty() && pictures[k] == pictures[k - 1];
    let transitions = options.transitions.unwrap_or(true);
    if camera == Camera::Story {
        let again: Vec<bool> = (0..scenes.len()).map(|k| k > 0 && same(k)).collect();
        let told = story::tell(&scenes, &again, transitions);
        let cuts = Cuts {
            kinds: told.iter().map(|told| told.opens).collect(),
            shots: told.iter().map(|told| told.shot).collect(),
            living: vec![None; told.len()],
            writing,
            faces: faces_of(&scenes),
            panels: vec![Vec::new(); told.len()],
            places: film.iter().map(|scene| scene.geometry).collect(),
            told,
        };
        record_plan(project, &scenes, &looked, &cuts, artwork, log);
        return Some(cuts);
    }

    let shots = direct(&scenes);
    let moved = look::somewhere_else(&places);
    // Whether any writing is on the screen when the camera is there.
    let read = |k: usize, at: Window| {
        let words = scenes[k].words.iter().map(|words| words.area);
        let mut places = words.chain(writing[k].iter().copied());
        places.any(|place| at.shows(&place) > 0.3)
    };
    let meetings: Vec<Meeting> = (1..shots.len())
        .map(|k| Meeting {
            text: moments[k].text,
            before: &shots[k - 1],
            after: &shots[k],
            energies: (scenes[k - 1].energy, scenes[k].energy),
            passage: weighs(k, Accent::Passage),
            moved: moved[k],
            same: same(k),
            blow: scenes[k].blow,
            to_read: scenes[k].to_read,
            thought: scenes[k - 1].bubble,
            written: read(k - 1, shots[k - 1].at(shots[k - 1].seconds()))
                && read(k, shots[k].at(0.0)),
            lives: scenes[k - 1].lives,
            seed: moments[k].seed,
        })
        .collect();
    let drawn = if transitions {
        transition::plan(&meetings)
    } else {
        vec![None; meetings.len()]
    };
    let kinds = std::iter::once(Some(Drawn::OPENING)).chain(drawn).collect();

    // D-225: the living pictures, where the kit could read a picture's depth.
    let living = (shots.iter().zip(&scenes))
        .zip(looked.iter().zip(&written).zip(&seen))
        .zip(&film)
        .map(|(((shot, planned), ((looked, words), seen)), scene)| {
            // Near and far are apart in a drawing, and not across a gutter.
            let map = looked.map.as_ref().filter(|_| planned.lives)?;
            let settings = &project.settings;
            let subject = scene.geometry.map_or(shot.subject(), |geometry| {
                geometry.on_picture(&settings.output_spec, settings.fit, shot.subject())
            });
            let depth = DepthMap::read(map).ok()?.subject(subject.0, subject.1);
            let mut living = Living::plan(planned.seed, shot, depth, planned.seconds);
            if planned.to_read {
                living = living.to_be_read();
            }
            if let Some(panel) = planned.panel {
                living = living.on_a_panel(panel);
            }
            let thought = looked.look.as_ref().and_then(|look| look.bubble);
            Some(LivingShot {
                living,
                depth: map.clone(),
                // Writing, a thought, and a drawing set into this one, whose
                // straight edges would bend (D-255).
                still: (words.iter().map(|words| words.area))
                    .chain(thought.map(|thought| thought.area))
                    .chain(seen.insets.iter().copied())
                    .collect(),
            })
        })
        .collect();
    let panels = (shots.iter().zip(&pages))
        .map(|(shot, pages)| {
            let page = pages.iter().find(|page| page.len() == shot.parts());
            page.map_or_else(Vec::new, |page| {
                page.iter().map(|panel| panel.corners.clone()).collect()
            })
        })
        .collect();
    let cuts = Cuts {
        kinds,
        shots,
        living,
        writing,
        faces: faces_of(&scenes),
        panels,
        places: film.iter().map(|scene| scene.geometry).collect(),
        told: Vec::new(),
    };
    record_plan(project, &scenes, &looked, &cuts, artwork, log);
    Some(cuts)
}

/// Where the faces are in each scene's picture.
fn faces_of(scenes: &[Scene]) -> Vec<Vec<Area>> {
    let faces = |scene: &Scene| scene.heads.iter().map(Area::face).collect();
    scenes.iter().map(faces).collect()
}

/// A scene with the part of its picture that a film with `fit: crop` keeps
/// chosen by who and what is in it (D-255), and the scene as it is in any other.
fn kept_in_the_film(
    project: &Project,
    scene: &ResolvedScene,
    looked: &Looked,
    words: &[Words],
) -> ResolvedScene {
    let mut scene = scene.clone();
    if project.settings.fit == Fit::Crop {
        let heads = (looked.look.iter()).flat_map(|look| look.heads.iter().map(|head| head.area));
        let (heads, words): (Vec<Area>, Vec<Area>) = (
            heads.collect(),
            words.iter().map(|words| words.area).collect(),
        );
        scene.geometry = (scene.geometry).map(|geometry| {
            spoonstill_core::keep::keeping(geometry, &project.settings.output_spec, &heads, &words)
        });
    }
    scene
}

/// What the camera is told of a picture nobody has looked at: that there is
/// nobody in it, and something a little to one side of the middle. Which side
/// is the scene's own, so that a film without the kit is not aimed at the same
/// spot from its first picture to its last.
fn nobody_looked(seed: u64) -> Look {
    let side = if (seed >> 17) & 1 == 0 { 0.38 } else { 0.62 };
    Look {
        points: [(side, 0.45), (1.0 - side, 0.45)],
        ..Look::default()
    }
}

/// How many pixels of the frame one of the picture's may become. Line art
/// enlarged 2.8 times still looks drawn; at 3.3 its lines begin to look soft.
const SHARP: f64 = 2.8;

/// The closest the camera goes into a scene's picture, as a zoom: no closer
/// than it stays sharp, but for the least a shot can do with, and never closer
/// than twice; or a little more for a tall panel, which is a third as wide as
/// the frame when all of it is shown.
fn closest(project: &Project, scene: &ResolvedScene) -> f64 {
    const LEAST: f64 = 1.35;
    let settings = &project.settings;
    scene.geometry.map_or(LEAST, |geometry| {
        let enlarged = geometry.enlarged(&settings.output_spec, settings.fit);
        let tall = panel_of(project, scene).is_some_and(|panel| panel.width <= TALL_PANEL);
        (SHARP / enlarged).clamp(LEAST, if tall { 2.4 } else { 2.0 })
    })
}

/// The same for the small picture laid over a drawing (D-256): all of it is
/// shown however close that is, so nothing but how sharp it is limits it.
fn closest_to_an_inset(project: &Project, scene: &ResolvedScene) -> f64 {
    const MOST: f64 = 2.6;
    let settings = &project.settings;
    let sharp = (scene.geometry).map_or(1.0, |geometry| {
        SHARP / geometry.enlarged(&settings.output_spec, settings.fit)
    });
    closest(project, scene).max(sharp.min(MOST))
}

/// Write down when the camera is at each part of a page (D-255), in the order it
/// is read in and as it is in the film: how long the line takes is known by now.
fn record_page(scene: &ResolvedScene, index: usize, shot: &Shot, log: &dyn Diagnostics) {
    let mut told: Vec<(usize, f64)> = Vec::new();
    for key in shot.keys() {
        let part = shot.light(key.t).from;
        if told.last().is_none_or(|(last, _)| *last != part) {
            told.push((part, key.t));
        }
    }
    let told: Vec<String> = (told.into_iter())
        .map(|(part, t)| match part {
            0 => format!("all@{t:.2}"),
            part => format!("{part}@{t:.2}"),
        })
        .collect();
    log.record(
        &Event::info("render", "page told")
            .with("scene", scene.spec.id.as_str().to_owned())
            .with("scene_index", index.to_string())
            .with("told", told.join(" "))
            .with("seconds", format!("{:.2}", shot.seconds())),
    );
}

/// Write down what was planned (D-254): every page there is, and in how many
/// parts it is told (D-255); every cut that is more than a cut, why, and how far
/// it is from the last one; and how often each shot and each kind of cut is
/// used.
fn record_plan(
    project: &Project,
    scenes: &[Scene],
    looked: &[Looked],
    cuts: &Cuts,
    artwork: Artwork,
    log: &dyn Diagnostics,
) {
    for (index, ((scene, planned), shot)) in
        (project.scenes.iter().zip(scenes).zip(&cuts.shots)).enumerate()
    {
        let Some(all) = planned.page.first() else {
            continue;
        };
        log.record(
            &Event::info("render", "page planned")
                .with("scene", scene.spec.id.as_str().to_owned())
                .with("scene_index", index.to_string())
                .with("panels", all.len().to_string())
                .with("parts", shot.parts().to_string()),
        );
    }
    let mut last = 0;
    for (index, (scene, drawn)) in project.scenes.iter().zip(&cuts.kinds).enumerate() {
        let Some(drawn) = drawn.filter(|_| index > 0) else {
            continue;
        };
        log.record(
            &Event::info("render", "transition planned")
                .with("scene", scene.spec.id.as_str().to_owned())
                .with("scene_index", index.to_string())
                .with("kind", drawn.descriptor())
                .with("because", drawn.because)
                .with("scenes_since_last", (index - last).to_string()),
        );
        last = index;
    }
    for (index, (scene, told)) in project.scenes.iter().zip(&cuts.told).enumerate() {
        let Some(beat) = told.beat else {
            continue;
        };
        log.record(
            &Event::info("render", "beat planned")
                .with("scene", scene.spec.id.as_str().to_owned())
                .with("scene_index", index.to_string())
                .with("kind", beat.descriptor())
                .with("because", beat.because),
        );
    }
    let beats = cuts.told.iter().filter_map(|told| told.beat);
    let of_scenes = |wanted: fn(&Scene) -> bool| {
        let some = scenes.iter().filter(|scene| wanted(scene));
        some.count().to_string()
    };
    let living = || cuts.living.iter().flatten();
    let turned = living().filter(|shot| shot.living.rot != 0.0);
    log.record(
        &Event::info("render", "film planned")
            .with("scenes", scenes.len().to_string())
            .with(
                "looked_at",
                (looked.iter().filter(|looked| looked.look.is_some()))
                    .count()
                    .to_string(),
            )
            .with(
                "shots",
                how_often(cuts.shots.iter().map(|shot| shot.kind.as_str())),
            )
            .with(
                "cuts",
                how_often(
                    (cuts.kinds.iter().skip(1))
                        .map(|drawn| drawn.map_or("cut", |drawn| drawn.kind.as_str())),
                ),
            )
            .with("beats", how_often(beats.map(|beat| beat.jolt.as_str())))
            .with("artwork", artwork.as_str())
            .with("pages", of_scenes(|scene| !scene.page.is_empty()))
            .with("living", living().count().to_string())
            .with("turned", turned.count().to_string())
            .with("bubbles", of_scenes(|scene| scene.bubble.is_some()))
            .with("words", of_scenes(|scene| !scene.words.is_empty()))
            .with("to_read", of_scenes(|scene| scene.to_read))
            .with("blows", of_scenes(|scene| scene.blow))
            .with(
                "impact",
                of_scenes(|scene| scene.energy == SceneEnergy::Impact),
            )
            .with("calm", of_scenes(|scene| scene.energy == SceneEnergy::Calm)),
    );
}

/// Each name with how often it comes, the most often first: `push 12, pull 9`.
fn how_often<'a>(names: impl Iterator<Item = &'a str>) -> String {
    let mut counted: Vec<(&str, usize)> = Vec::new();
    for name in names {
        match counted.iter_mut().find(|(other, _)| *other == name) {
            Some((_, times)) => *times += 1,
            None => counted.push((name, 1)),
        }
    }
    counted.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(b.0)));
    let said: Vec<String> = (counted.iter())
        .map(|(name, times)| format!("{name} {times}"))
        .collect();
    said.join(", ")
}

/// The panels of a scene's picture on the canvas, when it is a page in this film:
/// all of them, and then the same page in fewer parts. Nothing for one drawing,
/// and for a page that has lost a panel to a film that crops.
fn page_on_screen(
    project: &Project,
    scene: &ResolvedScene,
    seen: &Seen,
    artwork: Artwork,
) -> Vec<Vec<PagePanel>> {
    let Some(reading) = artwork.reads(&seen.page, seen.sure) else {
        return Vec::new();
    };
    let place = |panel: &PagePanel| panel.moved(|at| place_on_frame(project, scene, at));
    let pages: Vec<Vec<PagePanel>> = (seen.page.parts(reading).iter())
        .map(|panels| panels.iter().map(place).collect())
        .collect();
    let all_there = pages
        .iter()
        .flatten()
        .all(|panel| panel.on_the_canvas().is_some());
    if all_there { pages } else { Vec::new() }
}

/// Where a point of a scene's picture is on the film's frame while the whole
/// canvas is shown.
fn place_on_frame(project: &Project, scene: &ResolvedScene, point: (f64, f64)) -> (f64, f64) {
    let settings = &project.settings;
    scene.geometry.map_or(point, |geometry| {
        geometry.on_frame(&settings.output_spec, settings.fit, point)
    })
}

/// A part of a scene's picture as it is on the film's frame, or `None` when
/// hardly anything of it is, in a film that crops.
fn on_screen(project: &Project, scene: &ResolvedScene, area: Area) -> Option<Area> {
    let place = |x, y| place_on_frame(project, scene, (x, y));
    let ((left, top), (right, bottom)) =
        (place(area.left, area.top), place(area.right, area.bottom));
    let there = Area {
        left: left.max(0.0),
        top: top.max(0.0),
        right: right.min(1.0),
        bottom: bottom.min(1.0),
    };
    let size = |area: &Area| (area.right - area.left).max(0.0) * (area.bottom - area.top).max(0.0);
    let whole = (right - left) * (bottom - top);
    (size(&there) > 0.4 * whole).then_some(there)
}

/// Where a picture's rows of lettering are on the film's frame.
fn on_the_frame(project: &Project, scene: &ResolvedScene, rows: &[Row]) -> Vec<Area> {
    if scene.geometry.is_none() {
        return Vec::new();
    }
    let place = |x, y| place_on_frame(project, scene, (x, y));
    rows.iter()
        .map(|row| {
            let (left, top) = place(row.area.left, row.area.top);
            let (right, bottom) = place(row.area.right, row.area.bottom);
            Area {
                left,
                top,
                right,
                bottom,
            }
        })
        .collect()
}

/// Where the writing that was seen in the pictures is kept (D-249): one small
/// file for each picture, named by its bytes, so a picture is read once
/// whatever scene it is in and however often the film is rendered.
pub const LETTERING_CACHE_DIR: [&str; 2] = ["cache", "lettering"];

/// How they were looked at. Looking differently looks again.
const LETTERING_READER: &str = "rows-7";

/// The lettering and the panels in each scene's picture, from the cache or
/// looked for now: no kit and no model, a tenth of a second a picture. A
/// picture that cannot be read has neither — the failure is logged, and its
/// scene will say what is wrong with it.
fn pictures_seen(
    project: &Project,
    image_hashes: &ImageHashes,
    tools: &Tools,
    cancel: &Cancel,
    log: &dyn Diagnostics,
    on_event: &(dyn Fn(FilmEvent) + Sync),
) -> Vec<Seen> {
    let folder = state_folder(project, LETTERING_CACHE_DIR);
    let saved = |name: &str| folder.join(format!("{name}-{LETTERING_READER}.tsv"));
    let names: Vec<Option<String>> = project
        .scenes
        .iter()
        .map(|scene| reading_name(scene, image_hashes))
        .collect();
    let mut found: HashMap<&str, Seen> = HashMap::new();
    let mut wanted: Vec<(&str, &Path, SourceGeometry)> = Vec::new();
    for (name, scene) in names.iter().zip(&project.scenes) {
        let (Some(name), Some(geometry)) = (name.as_deref(), scene.geometry) else {
            continue;
        };
        if found.contains_key(name) || wanted.iter().any(|(other, ..)| *other == name) {
            continue;
        }
        let kept = std::fs::read_to_string(saved(name));
        match kept.ok().and_then(|text| parse_seen(&text)) {
            Some(seen) => {
                found.insert(name, seen);
            }
            None => wanted.push((name, &scene.image, geometry)),
        }
    }
    if !wanted.is_empty() {
        let started = std::time::Instant::now();
        let what = "Looking for writing in the pictures";
        let total = wanted.len();
        let said = |done| on_event(FilmEvent::Preparing { what, done, total });
        said(0);
        let done = std::sync::atomic::AtomicUsize::new(0);
        // A small child process each, as a probe is: twice the render pool.
        let jobs = pool::default_jobs() * 2;
        let read = pool::run(&wanted, jobs, cancel, |_, (name, image, geometry)| {
            let seen = spoonstill_media::lettering::read(tools, image, *geometry, cancel);
            match &seen {
                Ok(seen) => {
                    keep_reading(&saved(name), &format_seen(seen));
                }
                Err(error) if error.was_stopped() => {}
                Err(error) => log.record(
                    &Event::warn("render", "picture not read for writing")
                        .with("picture", image.display().to_string())
                        .with("detail", error.to_string()),
                ),
            }
            said(done.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1);
            seen.unwrap_or_default()
        });
        for ((name, ..), seen) in wanted.iter().zip(read) {
            found.insert(name, seen.done().unwrap_or_default());
        }
        log.record(
            &Event::info("render", "pictures read for writing")
                .with("pictures", total.to_string())
                .with("seconds", format!("{:.1}", started.elapsed().as_secs_f64())),
        );
    }
    names
        .iter()
        .map(|name| {
            let name = name.as_deref()?;
            found.get(name).cloned()
        })
        .map(Option::unwrap_or_default)
        .collect()
}

/// What was seen, as it is kept: how many rows of lettering, how many balloons,
/// how many insets, whether it is one drawing or panels, the panels, and whether
/// they are sure; then a row, a balloon or an inset to a line, the last two as
/// rows of no letters. The counts, and the end of the last line, are what tell a
/// picture with no writing from a file that was cut short.
fn format_seen(seen: &Seen) -> String {
    let made_of = if seen.stacked { PANELS } else { ONE_DRAWING };
    let sure = if seen.sure { SURE } else { UNSURE };
    let mut text = format!(
        "{}\t{}\t{}\t{made_of}\t{}\t{sure}\n",
        seen.rows.len(),
        seen.balloons.len(),
        seen.insets.len(),
        seen.page.word(),
    );
    let areas = seen.balloons.iter().chain(&seen.insets);
    let areas = areas.map(|&area| Row { letters: 0, area });
    for row in seen.rows.iter().copied().chain(areas) {
        text.push_str(&row.line());
        text.push('\n');
    }
    text
}

/// How [`format_seen`] says what a picture is made of.
const PANELS: &str = "panels";
/// See [`PANELS`].
const ONE_DRAWING: &str = "one";
/// How it says whether its panels are sure.
const SURE: &str = "sure";
/// See [`SURE`].
const UNSURE: &str = "unsure";

/// What [`format_seen`] wrote, or `None` for anything else.
fn parse_seen(text: &str) -> Option<Seen> {
    let mut lines = text.strip_suffix('\n')?.split('\n');
    let mut first = lines.next()?.split('\t');
    let mut count = || first.next()?.parse::<usize>().ok();
    let (many, said, laid) = (count()?, count()?, count()?);
    let stacked = match first.next()? {
        PANELS => true,
        ONE_DRAWING => false,
        _ => return None,
    };
    let page = Page::parse(first.next()?)?;
    let sure = match first.next()? {
        SURE => true,
        UNSURE => false,
        _ => return None,
    };
    let mut rows: Vec<Row> = lines.map(Row::parse).collect::<Option<_>>()?;
    if first.next().is_some() || rows.len() != many.checked_add(said)?.checked_add(laid)? {
        return None;
    }
    let area = |row: &Row| row.area;
    let insets = rows.split_off(many + said).iter().map(area).collect();
    let balloons = rows.split_off(many).iter().map(area).collect();
    Some(Seen {
        rows,
        balloons,
        stacked,
        page,
        sure,
        insets,
    })
}

/// What a picture is mostly for being read when this much of it is writing.
const MOSTLY_WRITING: f64 = 0.30;

/// What is written in a scene's picture, balloon by balloon and caption by
/// caption, in shares of the picture. The thought that the kit saw is known
/// already; and a white face may pass for a balloon with a word in it, but the
/// kit knows a face.
fn written_in(look: &Look, seen: &Seen) -> Vec<Words> {
    let size = |area: &Area| (area.right - area.left).max(0.0) * area.height().max(0.0);
    let is_a_face = |balloon: &Area| {
        let (x, y) = balloon.middle();
        look.heads.iter().any(|head| {
            let head = head.area;
            (head.left..=head.right).contains(&x)
                && (head.top..=head.bottom).contains(&y)
                && size(balloon) < 1.2 * size(&head)
        })
    };
    let balloons: Vec<Area> = (seen.balloons.iter().copied())
        .filter(|balloon| !is_a_face(balloon))
        .collect();
    let mut words = lettering::words(&seen.rows, &balloons);
    if let Some(thought) = &look.bubble {
        let thought = thought.area;
        words.retain(|words| {
            let shared = Area {
                left: words.area.left.max(thought.left),
                top: words.area.top.max(thought.top),
                right: words.area.right.min(thought.right),
                bottom: words.area.bottom.min(thought.bottom),
            };
            size(&shared) < 0.5 * size(&words.area).min(size(&thought))
        });
    }
    words
}

/// A folder of this project's state.
fn state_folder(project: &Project, parts: [&str; 2]) -> PathBuf {
    let mut folder = project.root.join(STATE_DIR);
    folder.extend(parts);
    folder
}

/// Keep a reading for the next render, whole or not at all. One that cannot be
/// written costs reading it again, never the render.
fn keep_reading(path: &Path, text: &str) {
    let partial = spoonstill_media::atomic::partial_path(path);
    let kept = spoonstill_media::atomic::ensure_parent(path).is_ok()
        && std::fs::write(&partial, text).is_ok()
        && spoonstill_media::atomic::move_into_place(&partial, path).is_ok();
    if !kept {
        let _ = std::fs::remove_file(&partial);
    }
}

/// Where what the kit saw in the pictures is kept (D-254), beside
/// [`LETTERING_CACHE_DIR`] and named the same way.
pub const LOOK_CACHE_DIR: [&str; 2] = ["cache", "looks"];

/// What they were looked at with. Looking differently looks again.
const PICTURE_READER: &str = "look-1";

/// Where the depth maps are kept (D-225), named the same way.
pub const DEPTH_CACHE_DIR: [&str; 2] = ["cache", "depth"];

/// What the maps were made with: the model and the kit's processing. A
/// different reader reads again rather than trusting these.
const DEPTH_READER: &str = "dav2s-640-g12b14-1";

/// The text that keys a living shot: its move, and the map it is made from.
///
/// A photograph stored on its side says so (D-240). Until then its depth map
/// was read squashed and its canvas cropped for the wrong shape, and that
/// segment must not be found again.
fn living_key(shot: &LivingShot, scene: &ResolvedScene) -> String {
    let upright = if lies_on_its_side(scene) {
        ":upright"
    } else {
        ""
    };
    let mut key = format!("{}:{DEPTH_READER}{upright}", shot.living.descriptor());
    for (at, still) in shot.still.iter().enumerate() {
        let Area {
            left,
            top,
            right,
            bottom,
        } = still;
        let before = if at == 0 { ":still:" } else { "," };
        key.push_str(&format!(
            "{before}{left:.4}/{top:.4}/{right:.4}/{bottom:.4}"
        ));
    }
    key
}

fn lies_on_its_side(scene: &ResolvedScene) -> bool {
    scene.geometry.is_some_and(|g| g.is_turned())
}

/// What a picture's saved readings are named by: its bytes, and for the same
/// reason whether it was read upright (D-240). `None` when it cannot be read.
fn reading_name(scene: &ResolvedScene, image_hashes: &ImageHashes) -> Option<String> {
    let mut name = image_hashes
        .of(&scene.image, spoonstill_media::scene::hash_file)
        .ok()?;
    if lies_on_its_side(scene) {
        name.push_str("-upright");
    }
    Some(name)
}

/// What is known of a scene's picture: what is in it, and the file that says how
/// far away each part of it is. Neither, when there is nothing here to look at
/// it with.
#[derive(Debug, Clone, Default, PartialEq)]
struct Looked {
    look: Option<Look>,
    map: Option<PathBuf>,
}

/// What the kit sees in each scene's picture (D-223, D-225, D-254), from the
/// cache or by looking now, once for each picture that has not been looked at.
/// `lives` is whether the depth maps are wanted.
///
/// A scene whose picture was not looked at — no kit, no measured size — gets a
/// camera that knows nobody is there, and a flat move. A failure is logged and
/// costs that, never the render.
fn pictures_looked_at(
    project: &Project,
    lives: bool,
    image_hashes: &ImageHashes,
    tools: &Tools,
    cancel: &Cancel,
    log: &dyn Diagnostics,
    on_event: &(dyn Fn(FilmEvent) + Sync),
) -> Vec<Looked> {
    let looks = state_folder(project, LOOK_CACHE_DIR);
    let maps = state_folder(project, DEPTH_CACHE_DIR);
    let saved = |name: &str| looks.join(format!("{name}-{PICTURE_READER}.tsv"));
    let map_of = |name: &str| maps.join(format!("{name}-{DEPTH_READER}.bin"));
    let kept = |name: &str| Looked {
        look: std::fs::read_to_string(saved(name))
            .ok()
            .and_then(|line| Look::parse(&line)),
        map: Some(map_of(name)).filter(|map| lives && is_whole(map)),
    };
    let names: Vec<Option<String>> = (project.scenes.iter())
        .map(|scene| reading_name(scene, image_hashes))
        .collect();
    let mut found: HashMap<&str, Looked> = HashMap::new();
    let mut asked: Vec<&str> = Vec::new();
    let mut unseen: Vec<Unseen> = Vec::new();
    for (name, scene) in names.iter().zip(&project.scenes) {
        let Some(name) = name.as_deref().filter(|name| !found.contains_key(name)) else {
            continue;
        };
        let known = kept(name);
        if let Some(geometry) = scene.geometry
            && (known.look.is_none() || (lives && known.map.is_none()))
        {
            asked.push(name);
            unseen.push(Unseen {
                picture: scene.image.clone(),
                map: map_of(name),
                width: geometry.width(),
                height: geometry.height(),
            });
        }
        found.insert(name, known);
    }
    if !unseen.is_empty() {
        // Each is kept the moment it is seen, so a render stopped at picture
        // 900 of a thousand looks at a hundred next time (D-237).
        let keep = |at: usize, look: &Look| keep_reading(&saved(asked[at]), &look.line());
        look_at(&unseen, &maps, &keep, tools, cancel, log, on_event);
        for name in asked {
            found.insert(name, kept(name));
        }
    }
    (names.iter())
        .map(|name| {
            let known = name.as_deref().and_then(|name| found.get(name));
            known.cloned().unwrap_or_default()
        })
        .collect()
}

/// Have the kit look at these pictures now. `keep` is told of each as it is
/// seen; its map is in `maps` by then.
fn look_at(
    unseen: &[Unseen],
    maps: &Path,
    keep: &(dyn Fn(usize, &Look) + Sync),
    tools: &Tools,
    cancel: &Cancel,
    log: &dyn Diagnostics,
    on_event: &(dyn Fn(FilmEvent) + Sync),
) {
    let total = unseen.len();
    let Some(kit) = Kit::from_env().filter(Kit::sees) else {
        log.record(
            &Event::info("render", "pictures not looked at")
                .with(
                    "detail",
                    "the voices on this computer are not installed, or were installed before \
                     the models that look at pictures; installing them again adds those",
                )
                .with("pictures", total.to_string()),
        );
        return;
    };
    let started = std::time::Instant::now();
    let what = "Looking at the pictures";
    let said = |done| on_event(FilmEvent::Preparing { what, done, total });
    said(0);
    let done = std::sync::atomic::AtomicUsize::new(0);
    let seen = |at: usize, look: Option<&Look>| {
        if let Some(look) = look {
            keep(at, look);
        }
        said(done.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1);
    };
    let ready = std::fs::create_dir_all(maps).map_err(|error| error.to_string());
    let looked = ready.and_then(|()| {
        kit.look(tools.ffmpeg(), unseen, cancel, &seen)
            .map_err(|error| error.to_string())
    });
    match looked {
        Ok(()) => log.record(
            &Event::info("render", "pictures looked at")
                .with("pictures", total.to_string())
                .with("seconds", format!("{:.1}", started.elapsed().as_secs_f64())),
        ),
        // A run stopped in the middle of its pictures has nothing wrong with
        // them to report.
        Err(_) if cancel.is_requested() => {}
        Err(detail) => log.record(
            &Event::warn("render", "not every picture was looked at").with("detail", detail),
        ),
    }
}

/// Whether a depth map on disk can be used. One that is damaged is as good as
/// absent: it used to be trusted for being there, and its scene was drawn flat
/// in every render from then on (D-252).
fn is_whole(map: &Path) -> bool {
    DepthMap::read(map).is_ok()
}

impl Cuts {
    /// What scene `index` opens with and the text that keys it, or `None` for a
    /// scene that simply starts — including one whose transition needs a
    /// predecessor that was never measured, which cuts rather than guesses.
    fn for_scene(
        &self,
        index: usize,
        project: &Project,
        image_hashes: &ImageHashes,
        scene_frames: u32,
        output: OutputSpec,
    ) -> Result<Option<(TransitionIn, String)>, MediaError> {
        let Some(drawn) = self.kinds.get(index).copied().flatten() else {
            return Ok(None);
        };
        let frames = drawn.frames(output.fps(), scene_frames);
        let into = |previous| TransitionIn {
            kind: drawn.kind,
            frames,
            previous,
        };
        let key = format!("{}:{frames}", drawn.descriptor());
        if !drawn.kind.needs_previous() {
            return Ok(Some((into(None), key)));
        }
        let Some(at) = index.checked_sub(1) else {
            return Ok(None);
        };
        let (Some(before), Some(&shot)) = (project.scenes.get(at), self.shots.get(at)) else {
            return Ok(None);
        };
        let before = &*self.of(at, before);
        let Some(geometry) = before.geometry else {
            return Ok(None);
        };
        let content = image_hashes.of(&before.image, spoonstill_media::scene::hash_file)?;
        let living = self.living.get(at).cloned().flatten();
        let (num, den) = geometry.sar();
        // Everything the scene before is drawn from and nothing else: the
        // still's bytes, how it measured, its shot, its living picture when it
        // had one (D-225), its blurred background when it was a panel (D-240) or
        // the part of it that was kept, and its panels when it was a page. Not
        // where the scene was in the film, so moving the two together renders
        // neither again.
        let living_key = living
            .as_ref()
            .map_or_else(String::new, |shot| format!(":{}", living_key(shot, before)));
        let panel_key =
            place_key(project, before).map_or_else(String::new, |key| format!(":{key}"));
        let panels = self.panels.get(at).cloned().unwrap_or_default();
        let lit = lit_key(&panels).map_or_else(String::new, |key| format!(":{key}"));
        let key = format!(
            "{key}:{content}:{}x{}:{num}/{den}:{}{living_key}{panel_key}{lit}",
            geometry.width(),
            geometry.height(),
            shot.descriptor(),
        );
        let previous = PreviousShot {
            image: before.image.clone(),
            geometry,
            shot,
            living,
            panels,
        };
        Ok(Some((into(Some(previous)), key)))
    }
}

/// One scene's plan, fixed before any worker starts.
struct Plan {
    request: SceneRequest,
    frames: u32,
    /// The scene's lines for the subtitle file; see [`Segment::captions`].
    captions: Vec<Cue>,
}

/// Render one segment, or reuse the one that is already there.
///
/// A segment file only ever *gets* its content-addressed name by passing the
/// profile assertion and being renamed into place (D-042), so its presence is
/// meaningful. It is still re-probed here rather than trusted: a file can be
/// truncated by a full disk, edited by hand, or copied in from elsewhere, and
/// D-041 is explicit that the assertion is ours to make.
fn render_one(
    tools: &Tools,
    plan: &Plan,
    cancel: &Cancel,
    log: &dyn Diagnostics,
) -> Result<Segment, MediaError> {
    let expected = profile::SegmentProfile::for_output(plan.request.output);

    if plan.request.out.exists() {
        let probed = spoonstill_media::probe(
            tools,
            &plan.request.out,
            spoonstill_media::probe::DEFAULT_PROBE_TIMEOUT,
        );
        if let Ok(probed) = probed {
            let duration = timing::duration_for_frames(plan.frames, plan.request.output.fps());
            // Both, and the length one is not redundant: `SegmentProfile` pins
            // codec, geometry and colour and says nothing about how long a
            // segment is (D-110).
            if profile::assert_matches_profile(&expected, &probed).is_ok()
                && is_the_planned_length(&probed, plan)
            {
                return Ok(Segment {
                    path: plan.request.out.clone(),
                    frames: plan.frames,
                    duration,
                    reused: true,
                    captions: plan.captions.clone(),
                });
            }
        }
        // Present but not valid: it is not a segment, whatever its name says.
        let _ = std::fs::remove_file(&plan.request.out);
    }

    let rendered = with_processor_fallback(&plan.request, cancel, log, |request| {
        spoonstill_media::render_scene(tools, request, cancel, log, &mut |_| {})
    })?;
    Ok(Segment {
        path: rendered.path,
        frames: rendered.frames,
        duration: rendered.duration,
        reused: false,
        captions: plan.captions.clone(),
    })
}

/// Render a scene, and if the graphics card refuses it, render it again on the
/// processor (D-199).
///
/// A card that encoded the probe frame can still refuse a real scene — a
/// driver's session limit, memory taken by a game — and that costs the scene
/// some speed rather than costing the film. D-036's third clause, applied per
/// scene. The two join legally: D-162 measured both against `SegmentProfile`
/// and they match it field for field, and `render_scene` asserts the fallback
/// against it again. A cancellation is never retried, and a software failure
/// has nothing to fall back to.
fn with_processor_fallback<T>(
    request: &SceneRequest,
    cancel: &Cancel,
    log: &dyn Diagnostics,
    mut render: impl FnMut(&SceneRequest) -> Result<T, MediaError>,
) -> Result<T, MediaError> {
    match render(request) {
        Err(error)
            if !request.encode.encoder.is_software()
                && !cancel.is_requested()
                && !matches!(error, MediaError::Cancelled { .. }) =>
        {
            // Not that the card is at fault: most of what stops a scene is
            // not, and would stop it here too (D-250).
            log.record(
                &Event::warn(
                    "render",
                    "failed with the graphics card; trying the processor",
                )
                .with("encoder", request.encode.encoder.name())
                .with("out", request.out.display().to_string())
                .with("detail", error.to_string()),
            );
            let mut again = request.clone();
            again.encode.encoder = VideoEncoder::Software;
            render(&again)
        }
        other => other,
    }
}

/// Is the segment already on disk as long as this plan needs it to be?
///
/// The reuse check probes the file and asserts its profile, and the profile
/// pins codec, geometry and colour — **not length**. So a file with a segment's
/// name and a segment's shape was reused whatever its duration, and the frame
/// count reported for it was `plan.frames`: a number nothing had checked
/// (D-110).
///
/// Read from the container header, never counted. Counting means decoding, and
/// D-096 is explicit that the reuse check must stay as fast on six hours as on
/// four seconds — at 200 scenes a decoding probe per scene would cost more than
/// the re-encode it saves. The header is the right evidence here for the same
/// reason the film's own assertion trusts it: this file was written by our
/// muxer, and it only ever *got* this name by passing the counted assertion in
/// `scene.rs` (D-042).
fn is_the_planned_length(probed: &spoonstill_media::probe::ProbeResult, plan: &Plan) -> bool {
    let Some(video) = probed
        .streams
        .iter()
        .find(|s| s.kind == spoonstill_media::probe::StreamKind::Video)
    else {
        return false;
    };

    if let Some(frames) = video.nb_frames {
        return frames == u64::from(plan.frames);
    }

    // No declared count. Our own MP4s always carry one, so this is a file we
    // did not write; fall back to the duration, within a frame.
    if let Some(seconds) = video.duration {
        let fps = f64::from(plan.request.output.fps());
        let expected = timing::duration_for_frames(plan.frames, plan.request.output.fps());
        return (seconds - expected).abs() <= 1.0 / fps;
    }

    // Neither. Nothing here establishes the length, so it is not reusable —
    // re-rendering costs one scene, and trusting it costs a wrong film.
    false
}

/// What a stage could not do: the scenes that failed, and how many never got
/// the chance (D-174).
///
/// Two numbers rather than one list, because they are two different things to
/// the person reading them. A scene that failed is a file to go and look at; a
/// scene that was never started is a consequence, and putting five of them in
/// the list turns one broken narration into a report that says six things are
/// wrong.
#[derive(Debug)]
struct Failed {
    /// The scenes that actually failed, in render order.
    failures: Vec<SceneFailure>,
    /// How many were never started because of them.
    not_started: usize,
}

/// Why a pool did not produce every value.
#[derive(Debug)]
enum Stopped {
    /// Scenes went wrong, and these are the ones with a file to look at.
    Failed(Failed),
    /// The operator stopped the run (D-186).
    ///
    /// Its own answer rather than one `Failed` holding a row that says
    /// *"cancelled"*. That row produced **"1 scene failed to render"** over a
    /// run nobody said had failed — the same sentence a real broken scene
    /// gets, which is the thing D-181 removed from the join and D-186 removes
    /// from the importer. All three phases say one thing now.
    Cancelled,
}

/// Turn a pool's outcomes into either every value or every failure.
fn collect<T>(
    project: &Project,
    outcomes: Vec<Outcome<Result<T, impl std::fmt::Display>>>,
    cancel: &Cancel,
) -> Result<Vec<T>, Stopped> {
    let mut values = Vec::with_capacity(outcomes.len());
    let mut failures = Vec::new();
    let mut not_started = 0;

    for (index, outcome) in outcomes.into_iter().enumerate() {
        let id = project
            .scenes
            .get(index)
            .map_or_else(|| index.to_string(), |s| s.spec.id.as_str().to_owned());
        match outcome {
            Outcome::Done(Ok(value)) => values.push(value),
            Outcome::Done(Err(error)) => failures.push(SceneFailure {
                index,
                id,
                detail: error.to_string(),
            }),
            // Counted, not listed — and never described as a cancellation
            // unless one was asked for (D-174).
            Outcome::NotAdmitted(_) => not_started += 1,
        }
    }

    if failures.is_empty() && not_started == 0 {
        Ok(values)
    } else if cancel.is_requested() {
        // A cancelled run's failures are mostly "we stopped", which is not a
        // list an operator needs to read — and calling any of it a *failure*
        // is not true (D-186).
        Err(Stopped::Cancelled)
    } else {
        Err(Stopped::Failed(Failed {
            failures,
            not_started,
        }))
    }
}

/// For each scene, how many **earlier scenes use the same still** (D-153).
///
/// Zero for every scene in the ordinary film, where each photograph appears
/// once. It exists so [`MotionSeed::V2`] can keep D-035's promise that one
/// photograph shown twice does not move identically both times, while still
/// being **stable under a reorder**: moving an unrelated scene past a repeat
/// changes nobody's occurrence, and the only pair that re-renders is the two
/// scenes that actually swapped places in that photograph's own sequence.
///
/// Counted by resolved path rather than by content, because the content hash
/// is computed inside the pool (D-146) and reading every photograph again here
/// to count them would put back the serial pass D-149 took out.
fn occurrences_of(project: &Project) -> Vec<u32> {
    let mut seen: std::collections::HashMap<&Path, u32> = std::collections::HashMap::new();
    project
        .scenes
        .iter()
        .map(|scene| {
            let count = seen.entry(scene.image.as_path()).or_insert(0);
            let this = *count;
            *count += 1;
            this
        })
        .collect()
}

/// The move for one scene: the operator's, where they expressed one, and the
/// seeded choice where they did not (D-035).
fn motion_for(
    request: &MotionRequest,
    project_id: &str,
    index: u32,
    occurrence: u32,
    content: &str,
    project: &Project,
    camera: Camera,
) -> MotionSpec {
    let seeded = MotionSpec::seeded_with(
        project.settings.motion_seed,
        project_id,
        index,
        occurrence,
        content,
    );
    MotionSpec {
        kind: request.kind.unwrap_or(seeded.kind),
        anchor: request.anchor.unwrap_or(seeded.anchor),
        // A project-level `amount` is a deliberate setting; the seeded value
        // is the variety D-035 asks for when nobody chose. The seed is kept
        // either way, because it is what makes the choice reproducible.
        amount: if request.kind.is_some() || request.anchor.is_some() {
            project.settings.amount
        } else {
            seeded.amount
        },
        seed: seeded.seed,
        camera,
        shot: None,
    }
}

/// Whether this run saves the film's subtitles beside it (D-214).
fn wants_subtitle_file(project: &Project, options: &RenderProjectOptions) -> bool {
    options
        .subtitle_file
        .unwrap_or(project.settings.subtitle_file)
}

/// What this scene says, cut and timed — for the picture, for the subtitle
/// file, or for both (D-106, D-214).
///
/// Three things have to be true for a scene to carry a caption: this run wants
/// captions somewhere, the scene has words, and the scene has time. Any of
/// them missing yields `None`, and `None` renders exactly the segment a
/// project without subtitles renders — same filter graph, same cache key, same
/// bytes.
///
/// The cues are cut against the **narration** duration rather than the padded
/// segment duration, so the caption leaves the screen when the speaking stops
/// (D-022's padding stays silent in both senses).
///
/// `looks` is what there is to keep clear of, at even steps through the scene,
/// for the looks that do ([`SubtitleTheme::clear_of`]).
///
/// ## Where the timing comes from
///
/// A caption of one cue spans the narration and there is nothing to place. A
/// caption of several is timed **on the narration's own pauses**: the
/// normalized artifact is read, the quiet between the spoken parts is found,
/// and each change is moved onto the pause the voice makes there
/// ([`captions::timed`]). That works for a recording exactly as it does for
/// synthesized speech, which is the whole point — D-072 waited on a provider's
/// word boundaries, and a supplied recording never has any.
///
/// The artifact is read only when a caption has more than one cue, so a film
/// whose lines each fit one cue pays nothing, and a silent scene is never read
/// at all: there is nothing in it to hear.
///
/// # Errors
///
/// [`MediaError`] when the narration cannot be read back. It is the artifact
/// this run just resolved and is about to hand FFmpeg, so a failure here is
/// not tolerated into an untimed caption — it would be the same failure a
/// moment later, with a worse message.
#[allow(clippy::too_many_arguments)]
fn captions_for(
    project: &Project,
    options: &RenderProjectOptions,
    scene: &ResolvedScene,
    audio: &ResolvedAudio,
    looks: &[OnScreen],
    index: u32,
    cancel: &Cancel,
    log: &dyn Diagnostics,
) -> Result<Option<SubtitleSpec>, MediaError> {
    let burn = options.subtitles.unwrap_or(project.settings.subtitles);
    if !burn && !wants_subtitle_file(project, options) {
        return Ok(None);
    }
    let theme = options
        .subtitle_theme
        .unwrap_or(project.settings.subtitle_theme);
    let Some(text) = scene.spec.caption.as_deref() else {
        return Ok(None);
    };

    let narration = audio.duration;
    let output = project.settings.output_spec;
    // A speech cut over several scenes has its marks in the first and the last
    // (D-259).
    let at = usize::try_from(index)
        .unwrap_or(usize::MAX)
        .min(project.scenes.len());
    let said = |scenes: &'_ ResolvedScene| scenes.spec.caption.clone().unwrap_or_default();
    let inside = theme.highlight().is_some_and(|look| look.aloud.is_some()) && {
        let near = spoonstill_core::dialogue::SCENES_OF_ONE_SPEECH;
        let before: Vec<String> = project.scenes[..at]
            .iter()
            .rev()
            .take(near)
            .map(said)
            .collect();
        let after: Vec<String> = project.scenes[at..].iter().take(near).map(said).collect();
        spoonstill_core::dialogue::goes_on(
            before.iter().map(String::as_str),
            after.iter().map(String::as_str),
        )
    };
    let chosen = options
        .subtitle_placement
        .unwrap_or(project.settings.subtitle_placement);
    let (placement, lift) = theme.clear_of(looks, chosen, output);
    if (placement, lift) != (chosen, 0.0) {
        log.record(
            &Event::info("render", "subtitles moved clear of writing")
                .with("scene_index", index.to_string())
                .with("to", placement.as_str())
                .with("in_from_the_edge", format!("{lift:.3}")),
        );
    }

    let drawn = |cues| SubtitleSpec {
        theme,
        placement,
        lift,
        cues,
    };

    // A theme that lights the word being said is timed by the word (D-220):
    // by hearing each word where the voice kit can, by the pauses where not.
    if theme.highlight().is_some() {
        let spoken = audio.kind != SILENT_KIND;
        let speech = if spoken {
            spoonstill_core::speech::Speech::find(&spoonstill_media::audio::levels(&audio.path)?)
        } else {
            None
        };
        let heard = if spoken {
            heard_words(project, audio, text, cancel, index, log)
        } else {
            None
        };
        let timed = spoonstill_media::caption::cut_inside(
            text,
            inside,
            narration,
            theme,
            output,
            heard.as_deref(),
            speech.as_ref(),
        );
        if timed.cues.is_empty() {
            return Ok(None);
        }
        log.record(
            &Event::info("render", "subtitles timed by the word")
                .with("scene_index", index.to_string())
                .with("cues", timed.cues.len().to_string())
                .with(
                    "by",
                    if heard.is_some() {
                        "hearing"
                    } else {
                        "estimate"
                    },
                )
                .with("counted", timed.on_pauses.to_string()),
        );
        return Ok(Some(drawn(timed.cues)));
    }

    let cut = |speech| spoonstill_media::caption::cut(text, narration, theme, output, None, speech);
    let mut timed = cut(None);
    if timed.cues.is_empty() {
        return Ok(None);
    }
    if timed.cues.len() > 1 && audio.kind != SILENT_KIND {
        let levels = spoonstill_media::audio::levels(&audio.path)?;
        if let Some(speech) = spoonstill_core::speech::Speech::find(&levels) {
            timed = cut(Some(&speech));
            // What happened, not what was asked for (D-151): a film whose
            // captions feel late is either one whose narration never pauses or
            // one this got wrong, and only these numbers tell them apart.
            log.record(
                &Event::info("render", "subtitles timed")
                    .with("scene_index", index.to_string())
                    .with("cues", timed.cues.len().to_string())
                    .with("on_pauses", timed.on_pauses.to_string())
                    .with("pauses", speech.pauses.len().to_string()),
            );
        }
    }

    Ok(Some(drawn(timed.cues)))
}

/// What [`ResolvedAudio::kind`] says for a scene with no narration.
const SILENT_KIND: &str = "silent";

/// Where heard word times are kept, under [`STATE_DIR`] (D-220): one small
/// file per narration and caption, so a film rendered again is not listened
/// to again. Two components for D-188's reason.
pub const WORDS_CACHE_DIR: [&str; 2] = ["cache", "words"];

/// When each word of `text` is said in this scene's narration, heard by the
/// voice kit, or `None` when it cannot be (D-220).
///
/// Kept per narration and caption — the narration's content key and the
/// caption's hash name the file — so changing either listens again and
/// nothing else does. A kit that is not installed, or a caption with no Latin
/// letters, is `None` without a word: the render said so once, up front. A
/// kit that is installed and fails is logged, and the scene is timed by the
/// pauses: the words are still right, only less exactly placed, and a film is
/// not refused for that.
fn heard_words(
    project: &Project,
    audio: &ResolvedAudio,
    text: &str,
    cancel: &Cancel,
    index: u32,
    log: &dyn Diagnostics,
) -> Option<Vec<captions::SpokenWord>> {
    use spoonstill_tts::kokoro;
    let count = text.split_whitespace().count();
    let saved = state_folder(project, WORDS_CACHE_DIR).join(format!(
        "{:016x}-{:016x}-{}.tsv",
        audio.key,
        hash::fnv1a(text.as_bytes()),
        kokoro::ALIGNMENT
    ));
    if let Ok(tsv) = std::fs::read_to_string(&saved)
        && let Some(words) = kokoro::parse_words(&tsv)
        && words.len() == count
    {
        return Some(words);
    }
    let kit = kokoro::Kit::from_env()?;
    match kit.align(&audio.path, text, cancel) {
        Ok(Some(words)) => {
            keep_reading(&saved, &kokoro::format_words(&words));
            Some(words)
        }
        Ok(None) => None,
        Err(error) => {
            log.record(
                &Event::warn("render", "word timing failed; timed by the pauses")
                    .with("scene_index", index.to_string())
                    .with("detail", error.to_string()),
            );
            None
        }
    }
}

/// The words a scene's subtitles will need timed by hearing them: the same
/// three conditions [`captions_for`] hears them under.
fn words_to_hear<'a>(
    project: &Project,
    options: &RenderProjectOptions,
    scene: &'a ResolvedScene,
    audio: &ResolvedAudio,
) -> Option<&'a str> {
    let burn = options.subtitles.unwrap_or(project.settings.subtitles);
    let theme = options
        .subtitle_theme
        .unwrap_or(project.settings.subtitle_theme);
    let wanted = (burn || wants_subtitle_file(project, options))
        && theme.highlight().is_some()
        && audio.kind != SILENT_KIND;
    wanted.then_some(scene.spec.caption.as_deref()).flatten()
}

/// The warning a render gives once, up front, when its subtitles light each
/// word and the words cannot be heard (D-220).
fn word_timing_warning(options: &RenderProjectOptions, project: &Project) -> Option<String> {
    let theme = options
        .subtitle_theme
        .unwrap_or(project.settings.subtitle_theme);
    let burn = options.subtitles.unwrap_or(project.settings.subtitles);
    // Only a look that lights a word can be seen to light it late. One that
    // shows a phrase and lights none is right to the pause without a kit.
    let lights = theme
        .highlight()
        .is_some_and(|look| look.lights(theme.style().fill));
    if !burn || !lights {
        return None;
    }
    if spoonstill_tts::kokoro::Kit::from_env().is_some_and(|kit| kit.is_ready()) {
        return None;
    }
    Some(format!(
        "The {theme} subtitles follow each word as it is said, and hearing exactly when takes \
         the voices made on this computer, which are not installed. Each word is placed by the \
         pauses instead, usually within a tenth of a second. Install them (Voice, then On this \
         computer, or `still voices --provider kokoro --install`) and render again to time \
         every word exactly."
    ))
}

/// The film's subtitles, as lines on the film's own clock (D-214).
///
/// A scene's cues are timed from its own first frame, so each is moved by the
/// frames of every scene before it. **Frames, not seconds**: a scene is a
/// whole number of frames and the film is their sum, so the offset is exact at
/// scene 500 where a running total of rounded durations would have drifted.
///
/// **And each cue's time is taken to the millisecond first** — the time the
/// cache key holds (D-043) and the picture is drawn from
/// (`scene::first_frame_at`). Adding the offset to the unrounded time and
/// rounding the sum can come out a millisecond different, and now and then
/// that millisecond is the one a frame falls in. Found by checking every
/// frame of a 965-line film against its file: one line, a cue at 3.2335 s in
/// a scene starting a third of a millisecond off the grid, was named a frame
/// before the picture changed.
fn subtitle_lines(segments: &[Segment], fps: u32) -> Vec<captions::Line> {
    let to_the_millisecond = |seconds: f64| (seconds * 1000.0).round() / 1000.0;
    let mut lines = Vec::new();
    let mut frames_before = 0u64;
    for segment in segments {
        #[allow(clippy::cast_precision_loss)]
        let offset = frames_before as f64 / f64::from(fps);
        for cue in &segment.captions {
            lines.push(captions::Line {
                start: offset + to_the_millisecond(cue.start),
                // A cue ends with the narration, which ends inside the scene;
                // the bound is for a scene whose narration was measured a
                // sample long, so no line outlives its own picture.
                end: offset + to_the_millisecond(cue.end).min(segment.duration),
                text: cue.text.clone(),
            });
        }
        frames_before += u64::from(segment.frames);
    }
    lines
}

/// Where a film's subtitle file goes: beside it, under its own name.
fn subtitle_path(film: &Path) -> PathBuf {
    film.with_extension("srt")
}

/// Save the film's subtitles beside it (D-214).
///
/// Written to a temporary and moved into place, like the film (D-042): a
/// player that picks the file up half-written shows half a film's subtitles,
/// and a failed write must not leave a hidden temporary in the operator's own
/// folder (D-178).
///
/// Returns `None`, and writes nothing, when no scene in the film has words.
/// An empty `.srt` beside a film is a claim that it has subtitles.
fn write_subtitle_file(
    film: &Path,
    lines: &[captions::Line],
) -> Result<Option<SubtitleFile>, FilmError> {
    let text = captions::srt(lines);
    if text.is_empty() {
        return Ok(None);
    }
    let path = subtitle_path(film);
    let failed = |detail: String| FilmError::SubtitleFile {
        film: film.to_path_buf(),
        path: path.clone(),
        detail,
    };

    // A run killed between the write and the rename is the one case the guard
    // below cannot cover, so what it left is swept here, as the film's is.
    spoonstill_media::atomic::sweep_partials(&path);
    let partial = spoonstill_media::atomic::Partial::beside(&path);
    std::fs::write(partial.path(), text.as_bytes()).map_err(|e| failed(e.to_string()))?;
    partial
        .move_into_place(&path)
        .map_err(|e| failed(e.to_string()))?;
    Ok(Some(SubtitleFile {
        path,
        // One line per cue `srt` kept, which is one counter per block.
        lines: text.matches(" --> ").count(),
    }))
}

/// The segment cache key (D-043, D-107).
///
/// Everything that changes the bytes: the image content, **the narration's own
/// content key**, the resolved length, the move, the output geometry, the
/// encoder settings, and the subtitles burned into the picture. Nothing that
/// does not — not the path, not the scene id, not the machine.
///
/// `audio` is the key the audio cache stored the normalized artifact under, so
/// it is the narration's content and normalization profile and nothing else.
/// It is here because a segment *contains* the narration: without it, replacing
/// a recording with a different one of the same length reused the old segment
/// and the operator got a film of their previous voice-over (D-107).
#[allow(clippy::too_many_arguments)]
fn segment_key(
    content: &str,
    audio: u64,
    frames: u32,
    motion: MotionSpec,
    output: OutputSpec,
    encode: &EncodeSettings,
    subtitles: Option<&SubtitleSpec>,
    transition: Option<&str>,
    living: Option<&str>,
    panel: Option<&str>,
    lit: Option<&str>,
    told: Option<&str>,
) -> u64 {
    let geometry = format!("{}x{}@{}", output.width(), output.height(), output.fps());
    // D-162. A hardware encoder produces different bytes from the same inputs,
    // so it must key differently — but the *software* field stays exactly the
    // string it has always been, so every project already rendered still hits
    // its cache. D-153's rule: absent means the old behaviour, forever.
    let encoder = if encode.encoder.is_software() {
        format!("{}:{}", encode.preset, encode.crf)
    } else {
        format!("{}:{}:{}", encode.encoder.name(), encode.preset, encode.crf)
    };
    // A planned shot is the whole of the move (D-249). The move the scene would
    // have had without one, and the seed that chose it, are drawn nowhere — and
    // in an older project the seed holds the scene's place in the film, so a
    // reorder used to render every Recap scene again.
    let motion_text = motion.shot.map_or_else(
        || format!("{}:{:016x}", motion.descriptor(), motion.seed),
        |shot| {
            let drawn = match motion.camera {
                Camera::Story => STORY_DRAWN,
                Camera::Classic | Camera::Recap => DRAWN,
            };
            format!("shot:{drawn}:{}", shot.descriptor())
        },
    );

    // Each subtitle field stays its own field (D-118). They used to be joined
    // on `\u{1f}` and hashed as one, which is the byte `fnv1a_fields` uses as
    // its own separator — so a cue whose text carried one was indistinguishable
    // from a field boundary, and two genuinely different sets of cues keyed the
    // same. `0x1f` is not whitespace, so it survives `normalize` out of an
    // operator's `.txt` untouched.
    //
    // A scene with no subtitles contributes no fields at all, so turning the
    // feature on for a project whose scenes have no words is a cache hit —
    // which is the honest answer, because the bytes really are the same.
    let subtitle_fields = subtitles
        .map(|spec| spec.key_fields(output))
        .unwrap_or_default();

    let audio_bytes = audio.to_be_bytes();
    let frame_bytes = frames.to_be_bytes();
    let timescale_bytes = profile::VIDEO_TIMESCALE.to_be_bytes();

    let mut fields: Vec<&[u8]> = vec![
        content.as_bytes(),
        &audio_bytes,
        &frame_bytes,
        motion_text.as_bytes(),
        geometry.as_bytes(),
        encoder.as_bytes(),
        // The segment profile is part of what a segment *is* (D-040): a
        // change to the pinned colour or timescale must miss the cache.
        profile::PIX_FMT.as_bytes(),
        profile::COLOR_SPACE.as_bytes(),
        &timescale_bytes,
    ];
    fields.extend(subtitle_fields.iter().map(String::as_bytes));
    // D-221. Only a scene with a cut has these fields, so a film that never
    // asked for the Recap camera keys every segment exactly as it did.
    if let Some(transition) = transition {
        fields.push(b"transition");
        fields.push(transition.as_bytes());
    }
    // D-225. Likewise only a living shot: its move, and the renderer that
    // draws it. The map is named by the picture's bytes and the reader, both
    // already in the key.
    if let Some(living) = living {
        fields.push(b"living");
        fields.push(living.as_bytes());
    }
    // D-240. Likewise only a picture on a blurred background: one the film's
    // shape, and every picture of a film that crops, is drawn as it always
    // was and keys as it always did.
    if let Some(panel) = panel {
        fields.push(b"panel");
        fields.push(panel.as_bytes());
    }
    // D-255. Likewise only a page that is gone through panel by panel.
    if let Some(lit) = lit {
        fields.push(b"lit");
        fields.push(lit.as_bytes());
    }
    // D-259. Likewise only a scene of a Story film that something happens in.
    if let Some(told) = told {
        fields.push(b"told");
        fields.push(told.as_bytes());
    }

    // Length-prefixed, not separated: this list ends with an operator's own
    // words, and a separator is only unambiguous while no field can contain it.
    hash::fnv1a_prefixed(&fields)
}

/// Stable project identity for the motion seed (D-035).
///
/// The folder's own name, not its full path: copying a project to another
/// machine, or to another directory on this one, must not re-roll every move
/// and miss every cache entry. Renaming the folder does change it — that is
/// the trade, and it is the more visible of the two.
fn project_id(root: &Path) -> String {
    root.file_name().map_or_else(
        || "project".to_owned(),
        |n| n.to_string_lossy().into_owned(),
    )
}

/// One render per project at a time.
///
/// Two runs against one project would race on the same segment paths, the same
/// cache entries and the same output file. Each of those is individually safe
/// — every write is a temporary plus a rename — but the *film* is not: two
/// runs with different settings would interleave segments from both.
///
/// **The lock is the kernel's, not the file's** (D-113). `render.lock` is
/// opened and locked with `std::fs::File::try_lock`; the file's *existence*
/// carries no authority at all, and it is never deleted.
///
/// That one change answers both of the questions the previous design got
/// wrong. A lock cannot go stale, because the operating system releases it
/// when the holding process dies — crash, kill, or power loss — so the
/// "a crashed run left a lock behind" case that `--force` existed for no longer
/// happens. And releasing is closing a handle rather than unlinking a shared
/// path, so one run can no longer unlock another.
#[derive(Debug)]
struct Lock {
    /// Holding this open **is** holding the lock. Dropping it releases.
    file: std::fs::File,
}

impl Lock {
    fn take(root: &Path, force: bool) -> Result<Self, FilmError> {
        let directory = root.join(STATE_DIR);
        std::fs::create_dir_all(&directory).map_err(|source| FilmError::Io {
            doing: "creating the state directory",
            path: directory.clone(),
            source,
        })?;
        let path = directory.join(LOCK_FILE);

        // Not `create_new`: a file left by an older build, or by a run this
        // machine lost, is an ordinary file to be locked rather than evidence
        // of anything.
        let file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&path)
            .map_err(|source| FilmError::Io {
                doing: "taking the render lock at",
                path: path.clone(),
                source,
            })?;

        if file.try_lock().is_err() {
            // Held by a *live* process — that is what the kernel refusing
            // means — so there is nothing here for `--force` to rescue, and
            // overriding it is the corruption this lock exists to prevent.
            let held_by = std::fs::read_to_string(&path)
                .map(|s| s.trim().to_owned())
                .unwrap_or_else(|_| "unknown".to_owned());
            return Err(FilmError::Locked {
                path,
                held_by,
                forced: force,
            });
        }

        // Who we are, for the other run's error message. Written under the
        // lock and best-effort: failing to describe ourselves is not a reason
        // to refuse a render we are entitled to.
        use std::io::{Seek, Write};
        let _ = file.set_len(0);
        let _ = (&file).seek(std::io::SeekFrom::Start(0));
        let _ = (&file).write_all(format!("pid {}\n", std::process::id()).as_bytes());

        Ok(Lock { file })
    }
}

impl Drop for Lock {
    fn drop(&mut self) {
        // Closing the handle releases the kernel lock. The file stays: it is a
        // marker, and deleting a path another run may already have opened is
        // exactly the race this design removed.
        let _ = self.file.unlock();
    }
}

/// A `Fn` event sink that serializes calls from the pool's workers.
///
/// Provided here rather than left to each caller because getting it wrong is
/// silent: interleaved `print!` from eight threads produces a garbled line
/// nobody can read, and only sometimes.
pub struct SerialEvents<F>(Mutex<F>);

impl<F: FnMut(FilmEvent) + Send> SerialEvents<F> {
    /// Wrap a closure so the pool can call it from any worker.
    pub const fn new(sink: F) -> Self {
        SerialEvents(Mutex::new(sink))
    }

    /// Call it, from wherever.
    pub fn emit(&self, event: FilmEvent) {
        if let Ok(mut sink) = self.0.lock() {
            sink(event);
        }
    }
}

/// The speed a line is asked to be read at, however its provider has it said:
/// what [`speed_setting`] writes, read back.
fn speed_of(values: &[(String, String)]) -> f64 {
    let speed = |(name, value): &(String, String)| match name.as_str() {
        "speed" => value.trim().parse::<f64>().ok(),
        "rate" => {
            let percent = value.trim().trim_end_matches('%').parse::<f64>().ok()?;
            Some(1.0 + percent / 100.0)
        }
        _ => None,
    };
    let said = values.iter().find_map(speed);
    said.filter(|s| s.is_finite())
        .unwrap_or(1.0)
        .clamp(0.5, 2.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use spoonstill_core::shot::ShotKind;
    use spoonstill_core::transition::Transition;
    use spoonstill_core::window::Window;
    use spoonstill_core::{Anchor, Aspect, MotionKind};

    /// D-253. What a move is planned on is how long the scene will be, so a
    /// film read faster is not a film whose camera is faster.
    #[test]
    fn a_scene_is_planned_at_the_speed_it_is_read() {
        let speeds = |provider, speed| {
            let mut values = vec![("pitch".to_owned(), "+2Hz".to_owned())];
            speed_setting(&mut values, provider, speed);
            speed_of(&values)
        };
        for provider in ["edge", "kokoro", "piper"] {
            for speed in [0.5, 0.85, 1.0, 1.2, 2.0] {
                let read = speeds(provider, speed);
                assert!((read - speed).abs() < 1e-9, "{provider} {speed}: {read}");
            }
        }
        for odd in ["", "fast", "nan", "inf"] {
            let odd = [("speed".to_owned(), odd.to_owned())];
            assert!((speed_of(&odd) - 1.0).abs() < f64::EPSILON);
        }

        let words = shot::estimated_seconds(Some(PLAIN));
        let microsoft = planned_seconds(&spoken_scene("001", PLAIN, "edge"));
        assert!((microsoft - words).abs() < 1e-9);
        let mut scene = spoken_scene("001", PLAIN, "Kokoro");
        if let AudioSource::Tts { voice, .. } = &mut scene.spec.source {
            "Kai".clone_into(&mut voice.0);
        }
        let plain = planned_seconds(&scene);
        assert!((plain - 0.8 * words).abs() < 1e-9);
        let AudioSource::Tts { settings, .. } = &mut scene.spec.source else {
            panic!("a spoken scene");
        };
        speed_setting(&mut settings.values, "kokoro", 1.25);
        assert!((planned_seconds(&scene) - plain / 1.25).abs() < 1e-9);
        scene.spec.source = AudioSource::Silent { seconds: 7.5 };
        assert!((planned_seconds(&scene) - 7.5).abs() < f64::EPSILON);
        // A recording is as long as it is, whatever is written under it.
        scene.spec.source = AudioSource::File {
            original_path: PathBuf::from("001.mp3"),
        };
        assert!((planned_seconds(&scene) - words).abs() < 1e-9);
        scene.length = Some(11.5);
        assert!((planned_seconds(&scene) - 11.5).abs() < f64::EPSILON);
    }

    #[test]
    fn a_speed_is_said_in_each_providers_own_terms() {
        let mut v = vec![
            ("rate".to_owned(), "+5%".to_owned()),
            ("pitch".to_owned(), "+2Hz".to_owned()),
        ];
        speed_setting(&mut v, "kokoro", 1.2);
        assert_eq!(
            v,
            [
                ("pitch".to_owned(), "+2Hz".to_owned()),
                ("speed".to_owned(), "1.20".to_owned())
            ]
        );
        speed_setting(&mut v, "edge", 0.85);
        assert_eq!(
            v,
            [
                ("pitch".to_owned(), "+2Hz".to_owned()),
                ("rate".to_owned(), "-15%".to_owned())
            ]
        );
        // The voice's own pace is no setting at all, so it keys as it always did.
        speed_setting(&mut v, "edge", 1.0);
        assert_eq!(v, [("pitch".to_owned(), "+2Hz".to_owned())]);
        speed_setting(&mut v, "kokoro", 9.0);
        assert_eq!(v[1], ("speed".to_owned(), "2.00".to_owned()));
        // Piper takes the multiple as Kokoro does (D-232); without this arm
        // the window's speed would be dropped for it without a word.
        speed_setting(&mut v, "piper", 0.9);
        assert_eq!(v[1], ("speed".to_owned(), "0.90".to_owned()));
        // A provider is found by its name in any case, so its speed is too.
        speed_setting(&mut v, "Kokoro", 1.1);
        assert_eq!(v[1], ("speed".to_owned(), "1.10".to_owned()));
        speed_setting(&mut v, "EDGE", 1.1);
        assert_eq!(v[1], ("rate".to_owned(), "+10%".to_owned()));
    }

    /// D-205: the warning must not promise an hour in the branch that waits
    /// three minutes. Measured on 2026-10-15 against the real service: a
    /// render printed "up to an hour" and gave up after five.
    #[test]
    fn the_throttle_warning_promises_only_what_the_patience_allows() {
        let warm = throttle_warning(true);
        assert!(warm.contains("up to an hour"), "{warm}");

        let cold = throttle_warning(false);
        assert!(
            !cold.contains("hour"),
            "this branch waits `patience_cold`, not an hour: {cold}"
        );
        assert!(
            cold.contains("a few minutes"),
            "and it has to say what it does wait: {cold}"
        );
        // A machine that has spoken nothing is as likely blocked as throttled,
        // which is the reason D-199 gave it a shorter patience at all.
        assert!(cold.contains("firewall"), "{cold}");

        // D-212: a network that went partway through is named as the network,
        // not blamed on Microsoft, and is waited for as long as a throttle.
        assert!(LOST_NETWORK_WARNING.contains("lost its connection"));
        assert!(LOST_NETWORK_WARNING.contains("up to an hour"));
        assert!(!LOST_NETWORK_WARNING.contains("few hundred lines"));

        // Every sentence keeps the one promise that makes stopping safe.
        for said in [warm, cold, LOST_NETWORK_WARNING] {
            assert!(said.contains("already spoken"), "{said}");
        }
    }

    /// A stand-in for the narration's content key. Any value works; what the
    /// tests care about is that changing it changes the segment key.
    const AUDIO: u64 = 0x5150_5150_5150_5150;

    fn output() -> OutputSpec {
        OutputSpec::new(Aspect::Landscape16x9, 1080, 30).unwrap()
    }

    /// D-035, D-043: the key covers everything that changes the bytes. Each of
    /// these edits must produce a different segment file rather than silently
    /// reusing the last one.
    use spoonstill_core::project::AudioSource;

    /// A directory of this test's own, removed when it is done.
    fn scratch(name: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!(
            "spoonstill-film-{name}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).expect("a scratch directory");
        path
    }

    /// A scene that needs a line spoken by `provider`.
    fn spoken_scene(id: &str, text: &str, provider: &str) -> ResolvedScene {
        use spoonstill_core::project::{
            MotionRequest, ProviderId, SceneId, SceneSpec, TtsSettings, VoiceId,
        };
        ResolvedScene {
            spec: SceneSpec {
                id: SceneId::new(id).expect("a legal id"),
                image: PathBuf::from("001.jpg"),
                source: AudioSource::Tts {
                    text: text.to_owned(),
                    provider: ProviderId(provider.to_owned()),
                    voice: VoiceId("en-US-AvaNeural".to_owned()),
                    settings: TtsSettings::default(),
                },
                motion: MotionRequest::default(),
                caption: Some(text.to_owned()),
            },
            image: PathBuf::from("001.jpg"),
            geometry: None,
            audio: None,
            length: None,
        }
    }

    fn project_of(root: &Path, scenes: Vec<ResolvedScene>) -> Project {
        Project {
            root: root.to_path_buf(),
            settings: crate::import::settings::Settings::default(),
            mode: crate::import::Mode::Convention,
            scenes,
            problems: Vec::new(),
            awaiting: Vec::new(),
        }
    }

    // ------------------------------------------------------------- D-214

    /// A normalized narration as this program writes one — 48 kHz stereo
    /// 16-bit — made of a tone for each spoken stretch and silence for each
    /// pause. `(seconds, speaking)`.
    fn narration(path: &Path, parts: &[(f64, bool)]) -> ResolvedAudio {
        let mut samples = Vec::new();
        let mut n = 0u64;
        let mut seconds = 0.0;
        for (length, speaking) in parts {
            seconds += length;
            for _ in 0..(length * 48_000.0).round() as u64 {
                let wave = (n as f64 * 220.0 * std::f64::consts::TAU / 48_000.0).sin();
                let sample = if *speaking {
                    (wave * 8_000.0) as i16
                } else {
                    0
                };
                samples.extend_from_slice(&sample.to_le_bytes());
                samples.extend_from_slice(&sample.to_le_bytes());
                n += 1;
            }
        }
        let mut bytes = b"RIFF".to_vec();
        bytes.extend_from_slice(&(36 + samples.len() as u32).to_le_bytes());
        bytes.extend_from_slice(b"WAVEfmt ");
        bytes.extend_from_slice(&16u32.to_le_bytes());
        for field in [1u16, 2] {
            bytes.extend_from_slice(&field.to_le_bytes());
        }
        bytes.extend_from_slice(&48_000u32.to_le_bytes());
        bytes.extend_from_slice(&192_000u32.to_le_bytes());
        for field in [4u16, 16] {
            bytes.extend_from_slice(&field.to_le_bytes());
        }
        bytes.extend_from_slice(b"data");
        bytes.extend_from_slice(&(samples.len() as u32).to_le_bytes());
        bytes.extend(samples);
        std::fs::write(path, bytes).expect("write a narration");
        ResolvedAudio {
            path: path.to_path_buf(),
            key: 7,
            duration: seconds,
            reused: false,
            kind: "file",
        }
    }

    /// Everything a run records, kept so a test can read it back.
    #[derive(Default)]
    struct Recorded(Mutex<Vec<Event>>);

    impl Diagnostics for Recorded {
        fn record(&self, event: &Event) {
            self.0.lock().expect("the log").push(event.clone());
        }
    }

    const TWO_SENTENCES: &str = "Base City D Six. The infirmary of Number Five High School.";

    fn with_subtitles(root: &Path) -> RenderProjectOptions {
        RenderProjectOptions {
            subtitles: Some(true),
            ..RenderProjectOptions::for_project(root)
        }
    }

    /// D-251. A film's sound is one track, named after what is heard: which
    /// narrations, in which order, each for how long. Nothing that is only
    /// seen is in the name, so a film in another look keeps its sound.
    #[test]
    fn a_films_sound_is_named_after_what_is_heard() {
        let key = |scenes: &[(u64, u32)], fps| {
            let narrations: Vec<ResolvedAudio> = scenes
                .iter()
                .map(|(key, _)| ResolvedAudio {
                    path: PathBuf::from("n.wav"),
                    key: *key,
                    duration: 1.0,
                    reused: false,
                    kind: "file",
                })
                .collect();
            let segments: Vec<Segment> = scenes
                .iter()
                .map(|(_, frames)| Segment {
                    path: PathBuf::from("seg.mp4"),
                    frames: *frames,
                    duration: 1.0,
                    reused: false,
                    captions: Vec::new(),
                })
                .collect();
            sound_key(&narrations, &segments, fps)
        };
        let film = key(&[(1, 30), (2, 40), (3, 50)], 30);
        assert_eq!(key(&[(1, 30), (2, 40), (3, 50)], 30), film);
        for (what, other) in [
            ("another take", key(&[(1, 30), (9, 40), (3, 50)], 30)),
            ("a longer scene", key(&[(1, 30), (2, 41), (3, 50)], 30)),
            ("another order", key(&[(2, 40), (1, 30), (3, 50)], 30)),
            ("a scene fewer", key(&[(1, 30), (2, 40)], 30)),
            ("another frame rate", key(&[(1, 30), (2, 40), (3, 50)], 60)),
        ] {
            assert_ne!(other, film, "{what} is another sound");
        }

        assert!(is_our_sound("track-0123456789abcdef.aac"));
        for name in ["track-0123.aac", "track-0123456789abcdef.wav", "song.aac"] {
            assert!(!is_our_sound(name), "{name} is not ours to sweep");
        }
    }

    /// The feature, at the seam where it is wired: a caption changes on the
    /// pause in its own narration — a *recording's*, which has no word timing
    /// from anybody — and the log says that it did.
    #[test]
    fn a_caption_changes_on_the_pause_in_its_own_narration() {
        let root = scratch("on-the-pause");
        let audio = narration(
            &root.join("n.wav"),
            &[
                (0.24, false),
                (1.0, true),
                (0.5, false),
                (1.9, true),
                (0.36, false),
            ],
        );
        let project = project_of(&root, vec![spoken_scene("001", TWO_SENTENCES, "edge")]);
        let log = Recorded::default();

        let spec = captions_for(
            &project,
            &with_subtitles(&root),
            &project.scenes[0],
            &audio,
            &[],
            0,
            &Cancel::new(),
            &log,
        )
        .expect("the narration can be read")
        .expect("the scene has words");

        assert_eq!(spec.cues.len(), 2, "{:?}", spec.cues);
        // The voice starts again at 1.74 s; the line is there 0.05 s before.
        assert!((spec.cues[1].start - 1.69).abs() < 1e-6, "{:?}", spec.cues);
        // By share of the characters it would have been at 1.12 s, while the
        // first sentence was still being said.
        let by_share = captions::cues(TWO_SENTENCES, audio.duration, 88);
        assert!((by_share[1].start - 1.12).abs() < 0.01, "{by_share:?}");

        let events = log.0.lock().expect("the log");
        let timed = events
            .iter()
            .find(|event| event.message == "subtitles timed")
            .expect("what happened is written down");
        let field = |key: &str| {
            timed
                .fields
                .iter()
                .find(|(name, _)| name == key)
                .map(|(_, value)| value.as_str())
        };
        assert_eq!(field("cues"), Some("2"));
        assert_eq!(field("on_pauses"), Some("1"));
        assert_eq!(field("pauses"), Some("1"));
        let _ = std::fs::remove_dir_all(&root);
    }

    /// Listening costs a read of the narration, so it is done only where
    /// there is something to place. Each of these names a file that does not
    /// exist, and none of them may try to open it.
    #[test]
    fn a_narration_is_read_only_when_a_caption_has_a_change_to_place() {
        let root = scratch("not-read");
        let missing = |kind: &'static str| ResolvedAudio {
            path: root.join("there-is-no-such-file.wav"),
            key: 7,
            duration: 4.0,
            reused: true,
            kind,
        };
        let project = project_of(
            &root,
            vec![
                spoken_scene("001", TWO_SENTENCES, "edge"),
                spoken_scene("002", "One line.", "edge"),
            ],
        );
        let log = Recorded::default();

        // Nobody asked for captions: nothing at all.
        let none = captions_for(
            &project,
            &RenderProjectOptions::for_project(&root),
            &project.scenes[0],
            &missing("file"),
            &[],
            0,
            &Cancel::new(),
            &log,
        );
        assert!(matches!(none, Ok(None)), "{none:?}");

        // One cue: nothing to place.
        let one = captions_for(
            &project,
            &with_subtitles(&root),
            &project.scenes[1],
            &missing("file"),
            &[],
            1,
            &Cancel::new(),
            &log,
        )
        .expect("not read")
        .expect("it has words");
        assert_eq!(one.cues.len(), 1);

        // A silent scene: nothing to hear. Timed by share, as it always was.
        let silent = captions_for(
            &project,
            &with_subtitles(&root),
            &project.scenes[0],
            &missing("silent"),
            &[],
            0,
            &Cancel::new(),
            &log,
        )
        .expect("not read")
        .expect("it has words");
        assert_eq!(silent.cues, captions::cues(TWO_SENTENCES, 4.0, 88));
        assert!(log.0.lock().expect("the log").is_empty());

        // And where it *is* needed, a narration that cannot be read is an
        // error — never a caption quietly timed some other way.
        let unread = captions_for(
            &project,
            &with_subtitles(&root),
            &project.scenes[0],
            &missing("file"),
            &[],
            0,
            &Cancel::new(),
            &log,
        );
        assert!(unread.is_err(), "{unread:?}");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The file and the picture are two decisions. Asking for the file alone
    /// plans the segment a project with no subtitles plans — the same name,
    /// so the same bytes, so nothing renders again — and still carries the
    /// scene's lines out for the file.
    #[test]
    fn asking_for_the_subtitle_file_alone_re_renders_nothing() {
        let root = scratch("file-alone");
        std::fs::write(
            root.join("001.jpg"),
            b"not a photograph, and hashed all the same",
        )
        .expect("a still");
        let audio = narration(
            &root.join("n.wav"),
            &[
                (0.2, false),
                (1.0, true),
                (0.5, false),
                (1.9, true),
                (0.4, false),
            ],
        );
        let mut scene = spoken_scene("001", TWO_SENTENCES, "edge");
        scene.image = root.join("001.jpg");
        let project = project_of(&root, vec![scene]);

        let plan = |options: &RenderProjectOptions| {
            plan_scene(
                &project,
                options,
                "file-alone",
                0,
                &project.scenes[0],
                &audio,
                0,
                &root,
                output(),
                &EncodeSettings::default(),
                &ImageHashes::default(),
                None,
                &Cancel::new(),
                &spoonstill_core::diagnostics::Noop,
            )
            .expect("a plan")
        };
        let bare = plan(&RenderProjectOptions::for_project(&root));
        let file_only = plan(&RenderProjectOptions {
            subtitle_file: Some(true),
            ..RenderProjectOptions::for_project(&root)
        });
        let burned = plan(&with_subtitles(&root));
        let both = plan(&RenderProjectOptions {
            subtitle_file: Some(true),
            ..with_subtitles(&root)
        });

        assert_eq!(bare.request.out, file_only.request.out);
        assert!(file_only.request.subtitles.is_none());
        assert_ne!(bare.request.out, burned.request.out);
        assert_eq!(burned.request.out, both.request.out);

        assert!(bare.captions.is_empty() && burned.captions.is_empty());
        assert_eq!(file_only.captions.len(), 2);
        // One cut and one timing: the file's lines are the picture's cues.
        assert_eq!(
            both.captions,
            both.request.subtitles.expect("burned in").cues
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    fn segment(frames: u32, captions: Vec<Cue>) -> Segment {
        Segment {
            path: PathBuf::from("seg.mp4"),
            frames,
            duration: timing::duration_for_frames(frames, 30),
            reused: false,
            captions,
        }
    }

    fn cue(text: &str, start: f64, end: f64) -> Cue {
        Cue {
            text: text.to_owned(),
            start,
            end,
            words: Vec::new(),
            breaks: Vec::new(),
            aloud: false,
        }
    }

    /// A scene's lines are moved by the frames of every scene before it —
    /// frames, so that scene 500 starts where the film puts it.
    #[test]
    fn a_scene_s_lines_start_where_the_scene_does_in_the_film() {
        let lines = subtitle_lines(
            &[
                segment(90, vec![cue("One.", 0.0, 1.5), cue("Two.", 1.5, 2.98)]),
                // A scene with no words takes its time and says nothing.
                segment(61, Vec::new()),
                segment(30, vec![cue("Three.", 0.0, 0.98)]),
            ],
            30,
        );
        let at: Vec<(f64, f64, &str)> = lines
            .iter()
            .map(|line| (line.start, line.end, line.text.as_str()))
            .collect();
        assert_eq!(at.len(), 3);
        assert_eq!(at[0], (0.0, 1.5, "One."));
        assert_eq!(at[1], (1.5, 2.98, "Two."));
        // 151 frames at 30 fps, exactly.
        assert!((at[2].0 - 151.0 / 30.0).abs() < 1e-12, "{at:?}");
        assert!((at[2].1 - (151.0 / 30.0 + 0.98)).abs() < 1e-12, "{at:?}");

        // Five hundred scenes of 101 frames: the last starts on its frame, to
        // the bit, where a sum of rounded seconds has drifted off it.
        let many: Vec<Segment> = (0..500)
            .map(|_| segment(101, vec![cue("x", 0.0, 1.0)]))
            .collect();
        let last = subtitle_lines(&many, 30).pop().expect("a line");
        assert_eq!(last.start.to_bits(), (499.0 * 101.0 / 30.0f64).to_bits());

        // A cue never outlives its own picture.
        let long = subtitle_lines(&[segment(30, vec![cue("x", 0.0, 1.2)])], 30);
        assert!((long[0].end - 1.0).abs() < 1e-12, "{long:?}");

        // The author's scene 273, as measured: it starts on frame 39 923 —
        // 1330.766 666… s — and one of its cues at 3.2335 s. The picture puts
        // that cue at 3.234 s, which is frame 98; the unrounded sum is
        // 1334.000 17 s, which a file would print as `22:14,000` — frame 97.
        let at_scene_273 = subtitle_lines(
            &[
                segment(39_923, Vec::new()),
                segment(173, vec![cue("x", 3.2335, 4.4)]),
            ],
            30,
        );
        let written = captions::srt(&at_scene_273);
        assert!(written.contains("00:22:14,001 --> "), "{written}");
    }

    /// The file lands beside the film under the film's name, whole, replacing
    /// the one from the last render, with nothing hidden left next to it.
    #[test]
    fn the_subtitle_file_lands_beside_the_film_and_leaves_nothing_else() {
        let root = scratch("srt-beside");
        let film = root.join("My film.final.mp4");
        std::fs::write(root.join("My film.final.srt"), "from the last render").expect("old");
        // What a run killed between the write and the rename leaves behind —
        // old enough that nothing can still be writing it, which is the only
        // litter the sweep will touch (a fresh one is another render's).
        let stale = root.join(".My film.final.srt.partial-1-0.srt");
        std::fs::write(&stale, "half").expect("litter");
        filetime_set(
            &stale,
            std::time::SystemTime::now() - std::time::Duration::from_secs(600),
        )
        .expect("age the litter");

        let lines = vec![
            captions::Line {
                start: 0.0,
                end: 1.66,
                text: "Base City D Six.".to_owned(),
            },
            captions::Line {
                start: 1.66,
                end: 3.96,
                text: "The infirmary of Number Five High School.".to_owned(),
            },
        ];
        let written = write_subtitle_file(&film, &lines)
            .expect("it can be written")
            .expect("it has lines");
        assert_eq!(written.path, root.join("My film.final.srt"));
        assert_eq!(written.lines, 2);
        assert_eq!(
            std::fs::read_to_string(&written.path).expect("the file"),
            captions::srt(&lines)
        );

        let mut names: Vec<String> = std::fs::read_dir(&root)
            .expect("the folder")
            .map(|entry| {
                entry
                    .expect("an entry")
                    .file_name()
                    .to_string_lossy()
                    .into_owned()
            })
            .collect();
        names.sort();
        assert_eq!(names, vec!["My film.final.srt"]);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A film with no words gets no file — and the one already there is not
    /// touched, because nothing was written over it.
    #[test]
    fn a_film_with_no_words_writes_no_subtitle_file() {
        let root = scratch("srt-none");
        let film = root.join("film.mp4");
        std::fs::write(root.join("film.srt"), "somebody's own").expect("theirs");

        assert_eq!(
            write_subtitle_file(&film, &[]).expect("nothing to do"),
            None
        );
        assert_eq!(
            std::fs::read_to_string(root.join("film.srt")).expect("still there"),
            "somebody's own"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The film is finished and the file is not: that is a failure, and the
    /// sentence has to say both halves — or an operator renders the whole
    /// film again to get four kilobytes of text.
    #[test]
    fn a_subtitle_file_that_cannot_be_written_says_the_film_is_finished() {
        let root = scratch("srt-refused");
        let film = root.join("gone").join("film.mp4");
        let lines = vec![captions::Line {
            start: 0.0,
            end: 1.0,
            text: "One.".to_owned(),
        }];
        let error = write_subtitle_file(&film, &lines).expect_err("there is no such folder");
        assert!(matches!(error, FilmError::SubtitleFile { .. }), "{error}");
        let said = error.to_string();
        assert!(said.contains("the film is finished"), "{said}");
        assert!(
            said.contains("film.srt") && said.contains("film.mp4"),
            "{said}"
        );
        assert!(said.contains("every scene is reused"), "{said}");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// D-173, and the mechanism the read count depends on — D-108's
    /// `one_key_is_one_lock_and_two_keys_are_two`, one layer along.
    ///
    /// This is the deterministic half and it is the half that catches the
    /// defect. The memo as it arrived was check, unlock, hash, lock, insert:
    /// it had **no per-photograph cell at all**, so every worker that missed
    /// did the whole read. A cell handed out fresh per call would be the same
    /// defect wearing this shape, and nothing but pointer equality would see
    /// it.
    #[test]
    fn one_photograph_is_one_cell_and_two_photographs_are_two() {
        let hashes = ImageHashes::default();
        let a = hashes.entry_for(Path::new("001.jpg"));
        let b = hashes.entry_for(Path::new("001.jpg"));
        let c = hashes.entry_for(Path::new("002.jpg"));

        assert!(
            Arc::ptr_eq(&a, &b),
            "one photograph handed out two cells, so two workers would both \
             be inside the read"
        );
        assert!(
            !Arc::ptr_eq(&a, &c),
            "two photographs share one cell — unrelated stills would queue"
        );
    }

    /// And the cell is where `of` actually looks, which is what makes holding
    /// it across the read mean anything. The read panics: reaching it at all
    /// is the failure.
    #[test]
    fn the_cell_is_where_the_answer_lives() {
        let hashes = ImageHashes::default();
        let image = PathBuf::from("001.jpg");

        // What a worker that has finished its read leaves behind.
        *hashes.entry_for(&image).lock().expect("not poisoned") = Some("deadbeef".to_owned());

        let got = hashes
            .of(&image, |_| unreachable!("the photograph was read again"))
            .expect("answered from the cell");
        assert_eq!(got, "deadbeef");
    }

    /// The behaviour the whole thing is for: eight workers, one photograph,
    /// **one read** — and never two readers inside at once.
    ///
    /// Deliberately a bare counter rather than a real photograph, so it runs
    /// with no fixture. Both assertions are invariants of the single-flight
    /// code and so cannot flake into failure; what they *catch* is another
    /// matter, and measured honestly the check-unlock-hash-lock-insert version
    /// is caught by this test **7 times in 20**. A test that reproduces a
    /// defect one run in three is a test people learn to re-run (D-121), so
    /// the guard against that defect is the pointer-equality test above and
    /// this is the end-to-end statement of what it buys.
    #[test]
    fn eight_workers_wanting_one_photograph_read_it_once() {
        use std::sync::atomic::{AtomicU32, Ordering};
        const WORKERS: usize = 8;

        let hashes = ImageHashes::default();
        let reads = AtomicU32::new(0);
        let inside = AtomicU32::new(0);
        let most_at_once = AtomicU32::new(0);
        let gate = std::sync::Barrier::new(WORKERS);
        let image = PathBuf::from("001.jpg");

        std::thread::scope(|scope| {
            for _ in 0..WORKERS {
                scope.spawn(|| {
                    gate.wait();
                    let got = hashes
                        .of(&image, |_| {
                            reads.fetch_add(1, Ordering::SeqCst);
                            let now = inside.fetch_add(1, Ordering::SeqCst) + 1;
                            most_at_once.fetch_max(now, Ordering::SeqCst);
                            inside.fetch_sub(1, Ordering::SeqCst);
                            Ok("deadbeef".to_owned())
                        })
                        .expect("hashes");
                    assert_eq!(got, "deadbeef");
                });
            }
        });

        assert_eq!(
            reads.load(Ordering::SeqCst),
            1,
            "the photograph was read once per worker instead of once"
        );
        assert_eq!(
            most_at_once.load(Ordering::SeqCst),
            1,
            "two workers were inside the read for one photograph"
        );
    }

    /// Two photographs are two answers, and the second must not queue behind
    /// the first — a cell per path, not one lock over the whole memo.
    ///
    /// Neither read can finish until the other has started, so a version that
    /// held the map lock across the read **deadlocks** rather than passing
    /// slowly. That is the same bargain D-149 struck for the same property: a
    /// concurrency claim has no clock in it, so the failure shows up as a
    /// deadline rather than as an assertion. It is the only way to state "these
    /// two do not wait for each other" without timing the machine.
    #[test]
    fn different_photographs_do_not_wait_for_each_other() {
        let hashes = ImageHashes::default();
        let both_inside = std::sync::Barrier::new(2);

        std::thread::scope(|scope| {
            for name in ["001.jpg", "002.jpg"] {
                let hashes = &hashes;
                let both_inside = &both_inside;
                scope.spawn(move || {
                    let path = PathBuf::from(name);
                    let got = hashes
                        .of(&path, |p| {
                            both_inside.wait();
                            Ok(format!("hash-of-{}", p.display()))
                        })
                        .expect("hashes");
                    assert_eq!(got, format!("hash-of-{name}"));
                });
            }
        });
    }

    /// A read that fails is not remembered as an answer: the photograph was
    /// never hashed, so the next scene to want it must try again rather than
    /// inherit a hole.
    #[test]
    fn a_failed_read_is_retried_rather_than_cached() {
        let hashes = ImageHashes::default();
        let image = PathBuf::from("001.jpg");

        let first = hashes.of(&image, |p| {
            Err(MediaError::Io {
                doing: "reading",
                path: p.to_path_buf(),
                source: std::io::Error::other("the volume went away"),
            })
        });
        assert!(first.is_err());

        let second = hashes.of(&image, |_| Ok("deadbeef".to_owned()));
        assert_eq!(second.expect("the retry"), "deadbeef");
    }

    /// D-174. Nobody cancelled anything, so nothing may say they did.
    ///
    /// `Outcome::NotAdmitted` had exactly one cause when this message was
    /// written — D-045 cancellation — and stopping stage one after a stage-one
    /// failure gave it a second. Reproduced with eight scenes through a stub
    /// voice service, one line poisoned: the render reported **six** narrations
    /// broken when one was, and five of the six said *"not started — the run
    /// was cancelled"*. The header is the first thing read, and it sent the
    /// operator to look at five files that were fine.
    ///
    /// Both halves are asserted, because either alone would pass against a
    /// wrong fix: the count, and the word.
    #[test]
    fn a_failed_narration_is_not_reported_as_a_cancellation() {
        let root = scratch("not-cancelled");
        let scenes: Vec<ResolvedScene> = (1..=6)
            .map(|n| spoken_scene(&format!("{n:03}"), "A line.", "edge"))
            .collect();
        let project = project_of(&root, scenes);

        // One scene failed; the four after it were never admitted because of
        // it. This is exactly what `pipeline` hands back.
        let outcomes: Vec<Outcome<Result<(), String>>> = vec![
            Outcome::Done(Ok(())),
            Outcome::Done(Ok(())),
            Outcome::Done(Err("cannot speak its line".to_owned())),
            Outcome::NotAdmitted(crate::pool::NotStarted::EarlierFailure),
            Outcome::NotAdmitted(crate::pool::NotStarted::EarlierFailure),
            Outcome::NotAdmitted(crate::pool::NotStarted::EarlierFailure),
        ];

        let Stopped::Failed(failed) =
            collect(&project, outcomes, &Cancel::new()).expect_err("one scene failed")
        else {
            panic!("nobody cancelled anything, so this is a failure and not a stop");
        };
        assert_eq!(
            failed.failures.len(),
            1,
            "one narration failed, so the header must say one: {:?}",
            failed.failures
        );
        assert_eq!(failed.not_started, 3);

        let said = FilmError::Audio {
            failures: failed.failures,
            not_started: failed.not_started,
        }
        .to_string();
        assert!(
            said.starts_with("1 narration could not be resolved:"),
            "{said}"
        );
        assert!(
            !said.to_lowercase().contains("cancel"),
            "nobody cancelled anything: {said}"
        );
        assert!(
            said.contains("3 more scenes were not started"),
            "and the consequence is still stated, once: {said}"
        );
        assert!(said.contains("cannot speak its line"), "{said}");
    }

    /// D-250. **A screen is given sentences.** What stopped a run was drawn in
    /// the window as the whole FFmpeg command and everything it had printed,
    /// twice, running off the side of its card — and the reason was in it.
    #[test]
    fn a_failure_is_a_line_for_each_scene_and_the_rest_is_kept_apart() {
        let command = "/opt/homebrew/bin/ffmpeg -i '/home/ada/film/107.png'";
        let exit = MediaError::Exit {
            program: "ffmpeg".to_owned(),
            command: command.to_owned(),
            code: Some(244),
            stderr: "[Parsed_overlay_4 @ 0x75f6] Error parsing 'x'\nConversion failed!".to_owned(),
        };
        let failure = |index: usize, id: &str| SceneFailure {
            index,
            id: id.to_owned(),
            detail: exit.to_string(),
        };
        let error = FilmError::Render {
            failures: vec![failure(106, "107"), failure(110, "111")],
            not_started: 3,
        };
        assert_eq!(
            error.said(),
            "2 scenes failed to render:\n  \
             scene 107: ffmpeg exited 244: Error parsing 'x'\n  \
             scene 111: ffmpeg exited 244: Error parsing 'x'\n  \
             3 more scenes were not started, because an earlier scene failed."
        );
        // A terminal, and the log, have the whole of it.
        let whole = error.to_string();
        assert!(whole.contains(command) && whole.contains("Conversion failed!"));

        // What is a sentence throughout stays whole: this one ends in what to
        // do about it.
        let locked = FilmError::Locked {
            path: PathBuf::from("render.lock"),
            held_by: "pid 7".to_owned(),
            forced: false,
        };
        assert_eq!(locked.said(), locked.to_string());
        let joined = FilmError::from(MediaError::JoinStopped {
            segment: PathBuf::from("seg.mp4"),
            discarded: true,
            ordinal: 23,
            of: 57,
            expected: 10_522,
            actual: 4_244,
        });
        assert!(joined.said().contains("Render again"), "{}", joined.said());
        assert!(!FilmError::from(exit).said().contains('\n'));
    }

    /// And a run that *was* cancelled is a cancellation, not a failure.
    ///
    /// It used to collapse to one `Failed` row reading `cancelled`, which the
    /// caller then printed as **"1 scene failed to render"** — the same
    /// sentence a genuinely broken scene gets, over a run the operator
    /// stopped on purpose. Measured before D-186 by sending SIGINT during the
    /// segment pool of a 500-scene render. The branch above must not have
    /// been bought by breaking this one, which is why both are asserted.
    #[test]
    fn a_cancelled_run_is_not_reported_as_a_failure() {
        let root = scratch("still-cancelled");
        let scenes: Vec<ResolvedScene> = (1..=4)
            .map(|n| spoken_scene(&format!("{n:03}"), "A line.", "edge"))
            .collect();
        let project = project_of(&root, scenes);

        let cancel = Cancel::new();
        cancel.request();
        let outcomes: Vec<Outcome<Result<(), String>>> = vec![
            Outcome::Done(Ok(())),
            Outcome::NotAdmitted(crate::pool::NotStarted::Cancelled),
            Outcome::NotAdmitted(crate::pool::NotStarted::Cancelled),
            Outcome::NotAdmitted(crate::pool::NotStarted::Cancelled),
        ];

        let stopped = collect(&project, outcomes, &cancel).expect_err("cancelled");
        assert!(
            matches!(stopped, Stopped::Cancelled),
            "a cancelled run came back as {stopped:?}"
        );

        // And what the operator reads says so, without the word `failed`.
        let said = FilmError::Cancelled.to_string();
        assert!(said.starts_with("cancelled"), "{said}");
        assert!(
            !said.contains("failed"),
            "a run nobody said had failed is reported as a failure: {said}"
        );
        assert!(
            said.contains("resumes"),
            "and it says what happens next: {said}"
        );
    }

    /// The window and the command line reach the same voices (D-168).
    ///
    /// They ask differently and they must not answer differently. The window
    /// resolves first — it has to *show* which voice will speak before the
    /// render starts — and passes the answer as `voice`. The terminal passes
    /// the two raw inputs and lets `apply_voice_override` decide. Two routes,
    /// one destination, and nothing but this test would notice them parting.
    #[test]
    fn the_window_and_the_terminal_reach_the_same_voice() {
        let root = scratch("two-routes");
        let cases = [
            // run pick, project.yaml's voice, machine fallback → what speaks
            (None, "default", None, "default"),
            (None, "default", Some("fall"), "fall"),
            (None, "proj", Some("fall"), "proj"),
            (Some("run"), "default", Some("fall"), "run"),
            (Some("run"), "proj", Some("fall"), "run"),
            (Some("run"), "proj", None, "run"),
        ];

        for (chosen, project_voice, fallback, expected) in cases {
            // The terminal: both inputs handed over as they were given.
            let mut terminal = project_of(&root, vec![spoken_scene("001", "A line.", "edge")]);
            set_voice(&mut terminal, project_voice);
            apply_voice_override(
                &mut terminal,
                &RenderProjectOptions {
                    voice: chosen.map(str::to_owned),
                    fallback_voice: fallback.map(str::to_owned),
                    ..RenderProjectOptions::for_project(&root)
                },
            );

            // The window: resolved first, then handed over as one answer —
            // exactly what `voice_choice` returns to the page.
            let shown = crate::voice::resolve(chosen, project_voice, fallback, "");
            let mut window = project_of(&root, vec![spoken_scene("001", "A line.", "edge")]);
            set_voice(&mut window, project_voice);
            apply_voice_override(
                &mut window,
                &RenderProjectOptions {
                    voice: shown.override_for_render.clone(),
                    fallback_voice: None,
                    ..RenderProjectOptions::for_project(&root)
                },
            );

            assert_eq!(
                (voice_of(&terminal), voice_of(&window)),
                (expected.to_owned(), expected.to_owned()),
                "chosen={chosen:?} project={project_voice:?} fallback={fallback:?}"
            );

            // And the voice the window *displayed* is the one that speaks —
            // except where nobody chose, where there is deliberately nothing to
            // display and D-158 answers per line instead.
            if shown.origin != crate::voice::VoiceOrigin::Unchosen {
                assert_eq!(
                    shown.voice,
                    voice_of(&window),
                    "the Voice screen named a voice the render did not use"
                );
            }
        }
        std::fs::remove_dir_all(&root).ok();
    }

    /// Point a project's only scene at a voice.
    fn set_voice(project: &mut Project, voice: &str) {
        if let AudioSource::Tts { voice: v, .. } = &mut project.scenes[0].spec.source {
            *v = spoonstill_core::project::VoiceId(voice.to_owned());
        }
    }

    /// What its only scene would be spoken in.
    fn voice_of(project: &Project) -> String {
        match &project.scenes[0].spec.source {
            AudioSource::Tts { voice, .. } => voice.0.clone(),
            other => panic!("not a spoken scene: {other:?}"),
        }
    }

    /// A spoken scene with `voice: default` is the reported workflow (D-167).
    ///
    /// One line for the project, naming both fixes, and silent the moment
    /// anybody has chosen — because a warning on every render of a perfectly
    /// ordinary project is a warning people learn to scroll past, which is
    /// D-129's lesson applied before the fact.
    #[test]
    fn a_project_that_names_no_voice_says_so_once() {
        let root = scratch("unchosen-voice");
        let mut unchosen = spoken_scene("001", "Part four.", "edge");
        let mut second = spoken_scene("002", "The light had gone.", "edge");
        for scene in [&mut unchosen, &mut second] {
            if let AudioSource::Tts { voice, .. } = &mut scene.spec.source {
                *voice = spoonstill_core::project::VoiceId(
                    crate::import::settings::DEFAULT_VOICE.to_owned(),
                );
            }
        }

        let warning = unchosen_voice_warning(&project_of(&root, vec![unchosen, second]))
            .expect("two scenes name no voice");

        assert!(
            warning.starts_with("2 spoken scenes name no voice"),
            "{warning}"
        );
        assert!(
            warning.contains("still voices --use")
                && warning.contains("--voice")
                && warning.contains("tts.voice"),
            "all three ways out have to be named, and the one that answers \
             several projects at once has to be first: {warning}"
        );
        assert!(
            warning.find("still voices --use") < warning.find("tts.voice"),
            "the fix for the reported workflow is buried behind the per-run \
             ones: {warning}"
        );
        assert_eq!(
            warning.lines().count(),
            1,
            "one line for the project: {warning}"
        );
        std::fs::remove_dir_all(&root).ok();
    }

    /// Silent whenever anybody has chosen, and whenever there is nothing to
    /// speak. Four ways to be quiet, because the warning is worth having only
    /// if it means something when it appears.
    #[test]
    fn a_voice_that_somebody_chose_is_not_warned_about() {
        let root = scratch("chosen-voice");

        // `spoken_scene` names en-US-AvaNeural, which is a choice.
        assert_eq!(
            unchosen_voice_warning(&project_of(
                &root,
                vec![spoken_scene("001", "Part four.", "edge")]
            )),
            None,
            "a scene whose voice is named must not be warned about"
        );

        // A project with nothing to speak has no voice to choose.
        assert_eq!(unchosen_voice_warning(&project_of(&root, Vec::new())), None);

        // And the override is what silences it on the command line: this is
        // the same function, asked after `apply_voice_override` has run.
        let mut project = project_of(&root, vec![spoken_scene("001", "Part four.", "edge")]);
        if let AudioSource::Tts { voice, .. } = &mut project.scenes[0].spec.source {
            *voice = spoonstill_core::project::VoiceId(
                crate::import::settings::DEFAULT_VOICE.to_owned(),
            );
        }
        assert!(
            unchosen_voice_warning(&project).is_some(),
            "the defect state"
        );

        let options = RenderProjectOptions {
            voice: Some("en-GB-RyanNeural".to_owned()),
            ..RenderProjectOptions::for_project(&root)
        };
        apply_voice_override(&mut project, &options);
        assert_eq!(
            unchosen_voice_warning(&project),
            None,
            "`--voice` is exactly how an operator answers this warning, so it \
             must not still be printed afterwards"
        );
        std::fs::remove_dir_all(&root).ok();
    }

    /// D-002 in one test: the run stops before the pool, naming the provider,
    /// the fix, and how many scenes were about to fail one at a time.
    #[test]
    fn a_missing_voice_service_stops_the_run_before_any_scene_is_touched() {
        let root = scratch("no-service");
        // A provider name this build does not have stands in for a machine
        // with no `edge-tts`: both are "the service is not usable", and only
        // this one is the same on every machine the tests run on.
        let project = project_of(
            &root,
            vec![
                spoken_scene("001", "The harbour was empty.", "nonesuch"),
                spoken_scene("002", "The light had gone.", "nonesuch"),
            ],
        );

        let error = check_voice_service(
            &project,
            &AudioCache::in_project(&root),
            &spoonstill_core::diagnostics::Noop,
        )
        .expect_err("no such provider");

        match error {
            FilmError::VoiceService {
                provider,
                detail,
                scenes,
            } => {
                assert_eq!(provider, "nonesuch");
                assert_eq!(scenes, 2, "it counts what was about to fail");
                assert!(
                    detail.contains("edge"),
                    "it names what does exist: {detail}"
                );
            }
            other => panic!("wrong error: {other}"),
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The regression this check could have caused: a project whose lines are
    /// all already spoken re-renders on a machine with no voice service at
    /// all. The cache is the answer to "does this need work", here as
    /// everywhere else (D-075, D-084).
    #[test]
    fn a_project_whose_lines_are_already_spoken_needs_no_voice_service() {
        let root = scratch("warm-cache");
        let scene = spoken_scene("001", "A line already spoken.", "nonesuch");
        let cache = AudioCache::in_project(&root);

        assert_eq!(
            crate::audio::provider_needed(&cache, &scene.spec.source),
            Some("nonesuch"),
            "cold: the service is needed"
        );

        // Warm it exactly the way a real run would.
        std::fs::create_dir_all(cache.directory()).expect("the cache directory");
        let spoken = match &scene.spec.source {
            AudioSource::Tts { .. } => {
                let key = crate::audio::speech_key(&scene.spec.source).expect("a spoken source");
                cache.spoken_path(key)
            }
            _ => unreachable!(),
        };
        std::fs::write(&spoken, b"not really an mp3").expect("write");

        assert_eq!(
            crate::audio::provider_needed(&cache, &scene.spec.source),
            None,
            "warm: nothing to ask a service for"
        );
        check_voice_service(
            &project_of(&root, vec![scene]),
            &cache,
            &spoonstill_core::diagnostics::Noop,
        )
        .expect("a warm cache renders with no voice service");

        let _ = std::fs::remove_dir_all(&root);
    }

    /// A recording and a silent still never ask a service anything.
    #[test]
    fn a_recording_and_a_silence_need_no_voice_service() {
        let root = scratch("no-speech");
        let cache = AudioCache::in_project(&root);
        assert_eq!(
            crate::audio::provider_needed(
                &cache,
                &AudioSource::File {
                    original_path: PathBuf::from("001.wav")
                }
            ),
            None
        );
        assert_eq!(
            crate::audio::provider_needed(&cache, &AudioSource::Silent { seconds: 4.0 }),
            None
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_segment_key_changes_with_everything_that_changes_the_segment() {
        let motion = MotionSpec::new(MotionKind::ZoomIn, 0.1, Anchor::Center);
        let encode = EncodeSettings::default();
        let base = segment_key(
            "aaaaaaaaaaaaaaaa",
            AUDIO,
            112,
            motion,
            output(),
            &encode,
            None,
            None,
            None,
            None,
            None,
            None,
        );

        assert_ne!(
            base,
            segment_key(
                "aaaaaaaaaaaaaaaa",
                AUDIO + 1,
                112,
                motion,
                output(),
                &encode,
                None,
                None,
                None,
                None,
                None,
                None,
            ),
            "a different narration — the one input whose absence let a re-recorded \
             line reuse the old segment (D-107)"
        );

        assert_eq!(
            base,
            segment_key(
                "aaaaaaaaaaaaaaaa",
                AUDIO,
                112,
                motion,
                output(),
                &encode,
                None,
                None,
                None,
                None,
                None,
                None,
            ),
            "the same scene must key the same, or nothing is ever reused"
        );

        assert_ne!(
            base,
            segment_key(
                "bbbbbbbbbbbbbbbb",
                AUDIO,
                112,
                motion,
                output(),
                &encode,
                None,
                None,
                None,
                None,
                None,
                None,
            ),
            "different image"
        );
        assert_ne!(
            base,
            segment_key(
                "aaaaaaaaaaaaaaaa",
                AUDIO,
                113,
                motion,
                output(),
                &encode,
                None,
                None,
                None,
                None,
                None,
                None,
            ),
            "one more frame"
        );
        assert_ne!(
            base,
            segment_key(
                "aaaaaaaaaaaaaaaa",
                AUDIO,
                112,
                MotionSpec::new(MotionKind::ZoomOut, 0.1, Anchor::Center),
                output(),
                &encode,
                None,
                None,
                None,
                None,
                None,
                None,
            ),
            "a different move"
        );
        assert_ne!(
            base,
            segment_key(
                "aaaaaaaaaaaaaaaa",
                AUDIO,
                112,
                motion,
                OutputSpec::new(Aspect::Portrait9x16, 1080, 30).unwrap(),
                &encode,
                None,
                None,
                None,
                None,
                None,
                None,
            ),
            "a different aspect"
        );
        assert_ne!(
            base,
            segment_key(
                "aaaaaaaaaaaaaaaa",
                AUDIO,
                112,
                motion,
                output(),
                &EncodeSettings {
                    preset: "slow".to_owned(),
                    crf: 18,
                    encoder: VideoEncoder::Software
                },
                None,
                None,
                None,
                None,
                None,
                None,
            ),
            "a different preset"
        );
        // D-255: the same shot over the same picture, with panels to light.
        let left = vec![vec![(0.0, 0.0), (0.5, 0.0), (0.5, 1.0), (0.0, 1.0)]];
        let mut wider = left.clone();
        wider[0][1].0 = 0.6;
        let lit = |panels: &[Vec<Spot>]| {
            segment_key(
                "aaaaaaaaaaaaaaaa",
                AUDIO,
                112,
                motion,
                output(),
                &encode,
                None,
                None,
                None,
                None,
                lit_key(panels).as_deref(),
                None,
            )
        };
        assert_eq!(lit(&[]), base, "a picture without panels keeps its key");
        assert_ne!(lit(&left), base);
        assert_ne!(lit(&left), lit(&wider), "the panels are elsewhere");
    }

    /// D-162. Choosing hardware must miss the cache; choosing nothing must not.
    ///
    /// Two halves, and the second is the one that protects work that already
    /// exists. A hardware encoder produces different bytes from the same
    /// inputs, so it has to key differently or an operator who tries `--encoder
    /// auto` once gets their libx264 segments back and concludes the flag does
    /// nothing. But the *software* key must be the string it has always been,
    /// character for character — D-107 and D-118 each cost every project one
    /// full re-render, and this change is not worth a third.
    #[test]
    fn hardware_keys_apart_and_software_keys_exactly_as_before() {
        const AUDIO: u64 = 0x0123_4567_89ab_cdef;
        let motion = MotionSpec::new(MotionKind::ZoomIn, 0.1, Anchor::Center);
        let output = || OutputSpec::new(Aspect::Landscape16x9, 1080, 30).unwrap();
        let with = |encoder: VideoEncoder| {
            segment_key(
                "aaaaaaaaaaaaaaaa",
                AUDIO,
                112,
                motion,
                output(),
                &EncodeSettings {
                    preset: "medium".to_owned(),
                    crf: 18,
                    encoder,
                },
                None,
                None,
                None,
                None,
                None,
                None,
            )
        };

        let software = with(VideoEncoder::Software);
        let nvenc = with(VideoEncoder::Hardware("h264_nvenc".into()));
        let amf = with(VideoEncoder::Hardware("h264_amf".into()));

        assert_ne!(software, nvenc, "hardware must not reuse a libx264 segment");
        assert_ne!(software, amf);
        assert_ne!(nvenc, amf, "two cards are two different films");

        // The load-bearing half. This is the value the shipped build has always
        // computed for these inputs, taken from the code before D-162 existed:
        // the software arm builds `"{preset}:{crf}"` exactly as it always did,
        // and adding a field to that string — even one that is empty for
        // software — would change every key in every project on disk.
        //
        // If this number ever has to move, that is a decision with a one-time
        // cost measured in re-encoded hours, not a test to update.
        assert_eq!(
            software,
            segment_key_before_d162(
                "aaaaaaaaaaaaaaaa",
                AUDIO,
                112,
                motion,
                output(),
                "medium",
                18
            ),
            "the software key changed — every project on disk would re-render"
        );
    }

    /// D-172. The one assertion that can see a cache key move **between
    /// builds**, and the reason gate 7h no longer tries to.
    ///
    /// The gate pinned six segment *filenames* produced by rendering
    /// `fixtures/projects/renderable`. Those names track the image bytes, and
    /// `git ls-files fixtures` returns **zero** — every still is generated on
    /// the machine by `scripts/gen-fixtures.sh` with whatever FFmpeg is
    /// installed. The six were pinned in `bce4246`, a session `CLAUDE.md`
    /// records as having run on Windows, so a Gyan build's mjpeg output was
    /// what they were taken from. **They have been red on macOS since the day
    /// they were written**, under the most alarming message the suite has:
    /// *"the libx264 cache key moved, so every project on every disk would
    /// re-encode."* A false alarm, and a suite people learn to ignore protects
    /// nothing.
    ///
    /// Everything else in that gate is a real within-run assertion and stays.
    /// What could not stay is this, and it belongs here: a constant, in
    /// microseconds, that depends on no image, no FFmpeg and no platform.
    ///
    /// **The number was derived by hand rather than by running this code** — a
    /// golden vector taken from a fresh call agrees with whatever the code now
    /// does, which is D-116's trap. It is FNV-1a-64, length-prefixed, over the
    /// nine fields spelled out below, computed independently and checked
    /// against the published FNV vectors first.
    ///
    /// If it fails, the message is the one true thing to say: **the segment
    /// cache key changed, and every project on every disk re-encodes once
    /// (D-107, D-118). That is a decision, not a test to update.**
    #[test]
    fn the_segment_key_is_pinned_to_a_value_no_build_may_move() {
        let motion = MotionSpec {
            seed: 42,
            ..MotionSpec::new(MotionKind::ZoomIn, 0.1, Anchor::Center)
        };
        // Stated, not derived, so the inputs cannot drift with a helper:
        //   content   "aaaaaaaaaaaaaaaa"
        //   audio     0x5150515051505150      frames 112
        //   motion    "zoom-in@center:0.1000:000000000000002a"
        //   geometry  "1920x1080@30"          encoder "medium:18"
        //   profile   "yuv420p" "bt709" 90000
        assert_eq!(motion.descriptor(), "zoom-in@center:0.1000");
        let out = output();
        assert_eq!(
            (out.width(), out.height(), out.fps()),
            (1920, 1080, 30),
            "the geometry field is not the one the golden value was taken over"
        );
        let encode = EncodeSettings::default();
        assert_eq!((encode.preset.as_str(), encode.crf), ("medium", 18));

        assert_eq!(
            segment_key(
                "aaaaaaaaaaaaaaaa",
                AUDIO,
                112,
                motion,
                out,
                &encode,
                None,
                None,
                None,
                None,
                None,
                None,
            ),
            0x342b_94f3_2103_9a02,
            "the segment cache key changed — every project on every disk \
             re-encodes once (D-107, D-118). That is a decision, not a test \
             to update."
        );
    }

    /// `segment_key`'s software path as it stood before D-162, reconstructed.
    ///
    /// Deliberately a second implementation rather than a stored hash: a hash
    /// pinned by running the new code would agree with whatever the new code
    /// does, which is exactly the trap D-116 names. This spells the old field
    /// list out, so it disagrees the moment the real one gains or loses a
    /// field.
    fn segment_key_before_d162(
        content: &str,
        audio: u64,
        frames: u32,
        motion: MotionSpec,
        output: OutputSpec,
        preset: &str,
        crf: u32,
    ) -> u64 {
        let geometry = format!("{}x{}@{}", output.width(), output.height(), output.fps());
        let encoder = format!("{preset}:{crf}");
        let motion_text = format!("{}:{:016x}", motion.descriptor(), motion.seed);
        let audio_bytes = audio.to_be_bytes();
        let frame_bytes = frames.to_be_bytes();
        let timescale_bytes = spoonstill_media::profile::VIDEO_TIMESCALE.to_be_bytes();

        spoonstill_core::hash::fnv1a_prefixed(&[
            content.as_bytes(),
            &audio_bytes,
            &frame_bytes,
            motion_text.as_bytes(),
            geometry.as_bytes(),
            encoder.as_bytes(),
            spoonstill_media::profile::PIX_FMT.as_bytes(),
            spoonstill_media::profile::COLOR_SPACE.as_bytes(),
            &timescale_bytes,
        ])
    }

    /// D-118. The segment key holds an operator's own words, so no field
    /// content may be mistakable for a field boundary.
    ///
    /// `fnv1a_fields` separates with `0x1f` and says in its own documentation
    /// that no field may contain that byte — true of every original caller
    /// (paths, ids, hex digests) and quietly untrue once D-106 began feeding it
    /// subtitle text. `0x1f` is **not whitespace**, so it survives `normalize`
    /// out of a `.txt` intact.
    #[test]
    fn two_different_sets_of_cues_never_key_the_same() {
        use spoonstill_core::captions::{Cue, Placement, SubtitleTheme};

        let spec = |cues: Vec<Cue>| SubtitleSpec {
            theme: SubtitleTheme::Classic,
            placement: Placement::Bottom,
            lift: 0.0,
            cues,
        };
        let cue = |text: &str| Cue {
            text: text.to_owned(),
            start: 0.0,
            end: 2.0,
            words: Vec::new(),
            breaks: Vec::new(),
            aloud: false,
        };

        // Two cues, against one cue whose text carries the separator and then
        // spells out the second cue's whole field. Joined on `0x1f` these are
        // the *same string*, which is what made them the same key.
        let two = spec(vec![cue("alpha beta"), cue("gamma")]);
        let one = spec(vec![cue("alpha beta\u{1f}0.000>2.000:gamma")]);

        assert_eq!(
            two.key_fields(output()).join("\u{1f}"),
            one.key_fields(output()).join("\u{1f}"),
            "the collision this test exists for should still be constructible \
             at the string level — only the key must no longer share it"
        );

        let motion = MotionSpec::new(MotionKind::ZoomIn, 0.1, Anchor::Center);
        let encode = EncodeSettings::default();
        let key_of = |spec: &SubtitleSpec| {
            segment_key(
                "aaaaaaaaaaaaaaaa",
                AUDIO,
                112,
                motion,
                output(),
                &encode,
                Some(spec),
                None,
                None,
                None,
                None,
                None,
            )
        };
        assert_ne!(
            key_of(&two),
            key_of(&one),
            "two different films share one segment, so one of them renders the \
             other's subtitles"
        );
    }

    /// The name that reaches the concat list. D-052 says an operator's own
    /// spelling is hostile input; a content-addressed name never carries it.
    #[test]
    fn segment_names_are_safe_for_the_concat_list() {
        let key = segment_key(
            "aaaaaaaaaaaaaaaa",
            AUDIO,
            112,
            MotionSpec::new(MotionKind::ZoomIn, 0.1, Anchor::Center),
            output(),
            &EncodeSettings::default(),
            None,
            None,
            None,
            None,
            None,
            None,
        );
        let name = format!("seg-{:04}-{key:016x}.mp4", 7);
        assert!(
            concat::is_safe_list_name(&name),
            "{name} would have to be escaped into the concat list"
        );
    }

    /// D-035: copying a project must not re-roll every move. The identity is
    /// the folder name, so the same folder under a different parent keeps its
    /// moves and its cache.
    #[test]
    fn project_identity_survives_being_moved() {
        assert_eq!(project_id(Path::new("/a/b/demo")), "demo");
        assert_eq!(project_id(Path::new("/elsewhere/demo")), "demo");
        assert_eq!(project_id(Path::new("/")), "project");
    }

    /// D-054 reaches the output setting too: a manifest that writes the film
    /// outside the project is refused, and the message says how to do it
    /// deliberately.
    #[test]
    fn an_output_setting_that_escapes_the_project_is_refused() {
        let settings = crate::import::Settings {
            output: PathBuf::from("../../out.mp4"),
            ..Default::default()
        };
        let project = Project {
            root: PathBuf::from("/projects/demo"),
            settings,
            mode: crate::import::Mode::Convention,
            scenes: Vec::new(),
            problems: Vec::new(),
            awaiting: Vec::new(),
        };

        let options = RenderProjectOptions::for_project("/projects/demo");
        let error = destination(&project, &options).expect_err("escapes");
        assert!(matches!(error, FilmError::OutputOutsideProject { .. }));
        assert!(error.to_string().contains("--out"), "{error}");

        // An explicit --out is the operator's own instruction and is honoured.
        let deliberate = RenderProjectOptions {
            out: Some(PathBuf::from("/tmp/anywhere.mp4")),
            ..options
        };
        assert_eq!(
            destination(&project, &deliberate).unwrap(),
            PathBuf::from("/tmp/anywhere.mp4")
        );
    }

    /// The `output:` setting is manifest data and is held to D-054 containment
    /// by the same function every input path uses (D-112).
    ///
    /// A real folder, not an invented path: containment is decided on canonical
    /// paths, and a root that does not exist cannot contain anything — which is
    /// the honest answer, and what this test used to paper over.
    #[test]
    fn the_output_setting_resolves_inside_the_project() {
        let root = std::env::temp_dir().join(format!("spoonstill-out-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();

        let of = |output: &str| Project {
            root: root.clone(),
            settings: crate::import::Settings {
                output: PathBuf::from(output),
                ..crate::import::Settings::default()
            },
            mode: crate::import::Mode::Convention,
            scenes: Vec::new(),
            problems: Vec::new(),
            awaiting: Vec::new(),
        };
        let options = RenderProjectOptions::for_project(&root);
        // De-prefixed, because that is what `real_path` now hands back on
        // Windows and what the operator sees written (D-142); the identity
        // function elsewhere.
        let real_root = spoonstill_core::path_safety::without_verbatim_prefix(
            std::fs::canonicalize(&root).unwrap(),
        );

        // The ordinary case, and a nested one that does not exist yet: a
        // destination is normally absent, which is exactly why it cannot use
        // the input resolver.
        assert_eq!(
            destination(&of("out.mp4"), &options).unwrap(),
            real_root.join("out.mp4")
        );
        assert_eq!(
            destination(&of("renders/2026/out.mp4"), &options).unwrap(),
            real_root.join("renders/2026/out.mp4")
        );

        // The lexical escapes, which the old check did catch.
        for escape in ["../out.mp4", "/tmp/out.mp4"] {
            assert!(
                matches!(
                    destination(&of(escape), &options),
                    Err(FilmError::OutputOutsideProject { .. })
                ),
                "{escape} was allowed"
            );
        }

        let _ = std::fs::remove_dir_all(&root);
    }

    /// The escape a lexical check cannot see (D-112). `..` and an absolute
    /// path were both refused; a symlink is neither, so a project carrying
    /// `escape -> /tmp` and `output: escape/film.mp4` wrote its film outside
    /// the folder and reported success.
    #[cfg(unix)]
    #[test]
    fn an_output_that_leaves_through_a_symlink_is_refused() {
        let base = std::env::temp_dir().join(format!("spoonstill-link-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let root = base.join("project");
        let elsewhere = base.join("elsewhere");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::create_dir_all(&elsewhere).unwrap();
        std::os::unix::fs::symlink(&elsewhere, root.join("escape")).unwrap();
        // And one that stays inside, which must keep working.
        std::fs::create_dir_all(root.join("real")).unwrap();
        std::os::unix::fs::symlink(root.join("real"), root.join("here")).unwrap();

        let of = |output: &str| Project {
            root: root.clone(),
            settings: crate::import::Settings {
                output: PathBuf::from(output),
                ..crate::import::Settings::default()
            },
            mode: crate::import::Mode::Convention,
            scenes: Vec::new(),
            problems: Vec::new(),
            awaiting: Vec::new(),
        };
        let options = RenderProjectOptions::for_project(&root);

        assert!(
            matches!(
                destination(&of("escape/film.mp4"), &options),
                Err(FilmError::OutputOutsideProject { .. })
            ),
            "a symlinked output escaped the project"
        );

        // A link that stays inside resolves to where it really points — the
        // operator's spelling is a request, not an address.
        assert_eq!(
            destination(&of("here/film.mp4"), &options).unwrap(),
            std::fs::canonicalize(root.join("real"))
                .unwrap()
                .join("film.mp4"),
        );

        // An explicit --out is the operator's own instruction (D-054's note on
        // deliberate destinations) and is honoured wherever it points.
        let deliberate = RenderProjectOptions {
            out: Some(elsewhere.join("deliberate.mp4")),
            ..RenderProjectOptions::for_project(&root)
        };
        assert_eq!(
            destination(&of("escape/film.mp4"), &deliberate).unwrap(),
            elsewhere.join("deliberate.mp4")
        );

        let _ = std::fs::remove_dir_all(&base);
    }

    /// Two runs against one project would interleave segments into one film.
    ///
    /// D-113 changed what this test asserts, and the change is the fix: it
    /// used to end `Lock::take(&root, true).expect("forced")` — **`--force`
    /// taking a lock a live run was holding, asserted as correct.** Doing that
    /// for real produced two concurrent renders, and then three, because the
    /// second run's `Drop` deleted the shared file while the first still ran.
    #[test]
    fn a_second_render_of_one_project_is_refused_until_the_first_finishes() {
        let root = std::env::temp_dir().join(format!("spoonstill-lock-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();

        let first = Lock::take(&root, false).expect("the first run takes it");

        let error = Lock::take(&root, false).expect_err("the second is refused");
        assert!(matches!(error, FilmError::Locked { .. }), "{error}");

        // The fix: --force does not override a lock a running render holds,
        // and says so rather than appearing to do nothing.
        let forced = Lock::take(&root, true).expect_err("--force is refused too");
        assert!(
            matches!(forced, FilmError::Locked { forced: true, .. }),
            "{forced}"
        );
        assert!(forced.to_string().contains("--force cannot"), "{forced}");

        drop(first);

        // Released, so the next run is clean — even though the file is still
        // there. The file's existence was never the lock (D-113).
        let path = root.join(STATE_DIR).join(LOCK_FILE);
        assert!(path.exists(), "the marker file is deliberately not deleted");
        let second = Lock::take(&root, false).expect("the next run takes it");
        drop(second);

        let _ = std::fs::remove_dir_all(&root);
    }

    /// A lock file with nothing holding it is not a lock (D-113).
    ///
    /// This is the case `--force` existed for — a run the machine lost leaves
    /// its file behind — and it now needs no flag, because the operating
    /// system released the lock when that process died. Gate 5 used to write
    /// `pid 999999` into the file and require a refusal; requiring that was
    /// requiring the tool to be stuck.
    #[test]
    fn a_leftover_lock_file_does_not_stop_a_render() {
        let root = std::env::temp_dir().join(format!("spoonstill-stale-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join(STATE_DIR)).unwrap();
        std::fs::write(root.join(STATE_DIR).join(LOCK_FILE), "pid 999999\n").unwrap();

        let taken = Lock::take(&root, false).expect("a file nobody holds is not a lock");
        drop(taken);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// D-044's two pools have two defaults, and neither is zero.
    ///
    /// Since D-144 only one of them is a number at construction: the segment
    /// pool cannot be sized until the geometry is known, so it is `None` here
    /// and resolved inside `render_project`.
    #[test]
    fn the_two_pools_are_sized_independently() {
        let options = RenderProjectOptions::for_project("/projects/demo");
        assert_eq!(
            options.jobs, None,
            "the segment pool is sized against the output geometry, which this \
             constructor has not seen (D-144)"
        );
        let hd = OutputSpec::new(Aspect::Landscape16x9, 1080, 30).expect("1080p");
        let resolved = capacity::plan(hd, false, 0)
            .jobs
            .max(capacity::plan(hd, true, 0).jobs);
        assert!(resolved >= 1);
        assert!(
            options.audio_jobs >= resolved,
            "ingest is I/O-bound and should not be capped by the encoder's pool"
        );
        assert!(options.out.is_none() && !options.force);
    }

    /// D-109. The sweep deletes files we made, by the name we gave them, and
    /// nothing else. A cache is not a licence to delete a stranger's file.
    #[test]
    fn the_sweep_recognises_only_the_names_we_write() {
        assert!(is_our_segment("seg-0000-0123456789abcdef.mp4"));
        assert!(is_our_segment("seg-9999-ffffffffffffffff.mp4"));

        for foreign in [
            "holiday.mp4",                    // an operator's own file
            "notes.txt",                      // not even a film
            "seg-99-abc.mp4",                 // our prefix, not our shape
            "seg-0000-0123456789abcdef.mov",  // right name, wrong extension
            "seg-000a-0123456789abcdef.mp4",  // non-digit index
            "seg-0000-0123456789abcdeg.mp4",  // 'g' is not hex
            "seg-0000-0123456789abcde.mp4",   // fifteen hex digits
            "seg-0000-0123456789abcdef0.mp4", // seventeen
            "xseg-0000-0123456789abcdef.mp4", // prefixed
        ] {
            assert!(!is_our_segment(foreign), "would have deleted {foreign}");
        }
    }

    /// The bound, and what is inside it. Live segments always survive; the
    /// spares kept are the *newest* dead ones, because those are the
    /// generation an operator flipping between two themes goes back to.
    #[test]
    fn the_sweep_keeps_the_live_set_and_the_newest_spares() {
        let dir = std::env::temp_dir().join(format!("spoonstill-sweep-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        // Two live, and six dead written oldest to newest.
        let name = |i: usize, k: usize| format!("seg-{i:04}-{k:016x}.mp4");
        let mut live = Vec::new();
        for i in 0..2 {
            let path = dir.join(name(i, 0xffff));
            std::fs::write(&path, b"live").unwrap();
            live.push(path);
        }
        let mut dead = Vec::new();
        for k in 0..6 {
            let path = dir.join(name(0, k));
            std::fs::write(&path, b"dead-and-eight-bytes").unwrap();
            // mtime resolution is coarse enough that written-in-a-loop files
            // can share a timestamp; stamp them explicitly so "newest" means
            // something. Ordering is the whole behaviour under test.
            let when = std::time::SystemTime::UNIX_EPOCH
                + std::time::Duration::from_secs(1_700_000_000 + k as u64 * 60);
            let _ = filetime_set(&path, when);
            dead.push(path);
        }

        let freed = prune_segments(&dir, &live, &spoonstill_core::diagnostics::Noop);

        for path in &live {
            assert!(
                path.exists(),
                "a live segment was swept: {}",
                path.display()
            );
        }
        // 2 live * 2 spare generations = 4 kept, so the 2 oldest go.
        assert!(!dead[0].exists(), "the oldest spare survived");
        assert!(!dead[1].exists(), "the second oldest spare survived");
        for path in &dead[2..] {
            assert!(
                path.exists(),
                "a recent spare was swept: {}",
                path.display()
            );
        }
        assert_eq!(freed, 2 * 20, "freed bytes should be the two files removed");

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Set a file's modification time without pulling in a dependency for it.
    fn filetime_set(path: &Path, when: std::time::SystemTime) -> std::io::Result<()> {
        let file = std::fs::OpenOptions::new().write(true).open(path)?;
        file.set_modified(when)
    }

    /// D-110. The reuse check's length gate, over the four shapes a probed
    /// file can take. The profile assertion cannot do this job: it pins codec,
    /// geometry and colour and knows nothing about how long a segment is.
    #[test]
    fn a_cached_segment_is_reused_only_at_the_planned_length() {
        use spoonstill_media::probe::{ProbeResult, Stream, StreamKind};

        fn plan_of(frames: u32) -> Plan {
            let mut request = SceneRequest::new(
                PathBuf::from("001.jpg"),
                PathBuf::from("001.wav"),
                PathBuf::from("seg.mp4"),
                output(),
            );
            request.project_id = "p".to_owned();
            Plan {
                request,
                frames,
                captions: Vec::new(),
            }
        }

        fn probed(nb_frames: Option<u64>, duration: Option<f64>) -> ProbeResult {
            ProbeResult {
                path: PathBuf::from("seg.mp4"),
                format_name: "mov,mp4,m4a,3gp,3g2,mj2".to_owned(),
                format_duration: duration,
                streams: vec![Stream {
                    index: 0,
                    kind: StreamKind::Video,
                    codec_name: "h264".to_owned(),
                    profile: None,
                    level: None,
                    pix_fmt: None,
                    color_range: None,
                    color_space: None,
                    color_primaries: None,
                    color_transfer: None,
                    rotation: None,
                    width: None,
                    height: None,
                    sample_aspect_ratio: None,
                    r_frame_rate: None,
                    time_base: None,
                    sample_rate: None,
                    sample_fmt: None,
                    channels: None,
                    channel_layout: None,
                    duration,
                    nb_read_frames: None,
                    nb_frames,
                }],
            }
        }

        let plan = plan_of(240);

        assert!(
            is_the_planned_length(&probed(Some(240), Some(8.0)), &plan),
            "the segment this plan asked for must still be reused"
        );
        assert!(
            !is_the_planned_length(&probed(Some(60), Some(2.0)), &plan),
            "a segment of another scene's length was reused, which is the \
             defect: the profile matches in every field it checks"
        );
        assert!(
            !is_the_planned_length(&probed(Some(241), Some(8.0)), &plan),
            "one frame out is still out — the join asserts an exact total"
        );

        // No declared count: fall back to the duration, within one frame.
        assert!(is_the_planned_length(&probed(None, Some(8.0)), &plan));
        assert!(is_the_planned_length(&probed(None, Some(8.02)), &plan));
        assert!(!is_the_planned_length(&probed(None, Some(2.0)), &plan));

        // Neither: nothing here establishes a length, so it is not reusable.
        // Re-rendering costs one scene; trusting it costs a wrong film.
        assert!(!is_the_planned_length(&probed(None, None), &plan));
    }

    /// D-115. A render that is killed leaves `.partial-<pid>-<n>.<ext>` files
    /// beside the artifacts they were becoming, and nothing removed them — not
    /// even D-109's sweep, which matches only names a segment earned.
    ///
    /// Measured: SIGKILL on a four-worker render left four of them, and they
    /// survive every later render. Safe to remove at the sweep because the
    /// render lock is exclusive per project (D-113), so nothing else can own a
    /// temporary here and ours are renamed away by the time the film is joined.
    #[test]
    fn a_killed_render_leaves_temporaries_and_the_next_one_sweeps_them() {
        assert!(is_abandoned_partial(
            ".seg-0011-2575b4e3c0fe8fc8.mp4.partial-66085-12.mp4"
        ));
        assert!(is_abandoned_partial(".film.mp4.partial-1-0.mp4"));

        for keeper in [
            "seg-0000-0123456789abcdef.mp4", // a segment
            ".hidden-notes.txt",             // an operator's own dotfile
            ".DS_Store",
            "partial-1-0.mp4", // no leading dot: not ours
            "holiday.mp4",
        ] {
            assert!(!is_abandoned_partial(keeper), "would have deleted {keeper}");
        }

        // And through the sweep itself, beside a live segment and a stranger.
        let dir = std::env::temp_dir().join(format!("spoonstill-partial-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let live = dir.join("seg-0000-000000000000ffff.mp4");
        std::fs::write(&live, b"live").unwrap();
        let litter = dir.join(".seg-0001-000000000000aaaa.mp4.partial-999-3.mp4");
        std::fs::write(&litter, b"abandoned").unwrap();
        let stranger = dir.join(".notes.txt");
        std::fs::write(&stranger, b"mine").unwrap();

        let freed = prune_segments(
            &dir,
            std::slice::from_ref(&live),
            &spoonstill_core::diagnostics::Noop,
        );

        assert!(!litter.exists(), "the abandoned temporary was left behind");
        assert!(live.exists(), "the live segment was swept");
        assert!(stranger.exists(), "a stranger's dotfile was swept");
        assert_eq!(freed, 9, "freed bytes should be the abandoned temporary");

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// F-13. The warning names the frame, and `--resolution 4k` changes the
    /// frame — so a warning left over from `project.yaml`'s size would name a
    /// film this run is not making, at exactly the size where the enlargement
    /// is worst.
    #[test]
    fn the_undersized_warning_follows_the_geometry_override() {
        use spoonstill_core::SourceGeometry;

        let root = scratch("undersized-override");
        let mut scene = spoken_scene("001", "a line", "edge");
        scene.geometry = Some(SourceGeometry::new(1376, 768, 1, 1).expect("a real size"));
        let mut project = project_of(&root, vec![scene]);
        // `load` would have put it there; this test starts after that stage.
        if let Some(kind) = crate::import::undersized_sources(
            &project.scenes,
            &project.settings.output_spec,
            project.settings.fit,
        ) {
            project.problems.push(Problem::in_project(kind));
        }
        let at_1080 = project.warnings().next().expect("a warning").to_string();
        assert!(at_1080.contains("1920x1080"), "{at_1080}");

        let options = RenderProjectOptions {
            short_edge: Some(2160),
            ..RenderProjectOptions::for_project(&root)
        };
        apply_geometry_override(&mut project, &options).expect("4K is a legal size");

        let warnings: Vec<String> = project.warnings().map(ToString::to_string).collect();
        assert_eq!(warnings.len(), 1, "recomputed, not appended: {warnings:?}");
        assert!(warnings[0].contains("3840x2160"), "{warnings:?}");
    }

    /// The other direction: an override small enough that every still covers
    /// the frame removes the warning rather than leaving a stale one.
    #[test]
    fn an_override_the_stills_cover_clears_the_warning() {
        use spoonstill_core::SourceGeometry;

        let root = scratch("undersized-cleared");
        let mut scene = spoken_scene("001", "a line", "edge");
        scene.geometry = Some(SourceGeometry::new(1376, 768, 1, 1).expect("a real size"));
        let mut project = project_of(&root, vec![scene]);
        if let Some(kind) = crate::import::undersized_sources(
            &project.scenes,
            &project.settings.output_spec,
            project.settings.fit,
        ) {
            project.problems.push(Problem::in_project(kind));
        }
        assert_eq!(project.warnings().count(), 1);

        let options = RenderProjectOptions {
            short_edge: Some(720),
            ..RenderProjectOptions::for_project(&root)
        };
        apply_geometry_override(&mut project, &options).expect("720 is a legal size");
        assert_eq!(project.warnings().count(), 0, "{:?}", project.problems);
    }

    /// D-240. `--fit` decides which rule the warning is told by: a tall panel
    /// with pixels to spare is enlarged only when it is cropped.
    #[test]
    fn the_undersized_warning_follows_the_fit_override() {
        use spoonstill_core::SourceGeometry;

        let root = scratch("undersized-fit");
        let mut scene = spoken_scene("001", "a line", "edge");
        scene.geometry = Some(SourceGeometry::new(768, 1376, 1, 1).expect("a panel"));
        let mut project = project_of(&root, vec![scene]);
        let mut warnings = |fit| {
            let options = RenderProjectOptions {
                fit: Some(fit),
                ..RenderProjectOptions::for_project(&root)
            };
            apply_geometry_override(&mut project, &options).expect("the size is unchanged");
            assert_eq!(project.settings.fit, fit);
            project.warnings().count()
        };
        assert_eq!(warnings(Fit::Crop), 1);
        assert_eq!(warnings(Fit::Blur), 0);
    }

    /// D-240. Two pictures of the size nearly every project holds, and two
    /// panels: which segments a change of `fit` renders again.
    #[test]
    fn only_a_panels_segment_is_keyed_by_how_it_fits() {
        use spoonstill_core::SourceGeometry;

        let root = scratch("panel-keys");
        let mut scenes = Vec::new();
        for (id, w, h) in [
            ("001", 1376, 768),
            ("002", 768, 1376),
            ("003", 1376, 768),
            ("004", 1200, 896),
        ] {
            let mut scene = spoken_scene(id, "a line", "edge");
            scene.image = root.join(format!("{id}.jpg"));
            std::fs::write(&scene.image, id).expect("a picture's bytes");
            scene.geometry = Some(SourceGeometry::new(w, h, 1, 1).expect("a real size"));
            scenes.push(scene);
        }
        let mut project = project_of(&root, scenes);
        let audio = narration(&root.join("line.wav"), &[(1.0, true)]);
        // Every cut one that is drawn from the scene before it.
        let cuts = Cuts {
            kinds: vec![Some(a_transition(Transition::Dissolve)); 4],
            shots: vec![a_slide(3.0); 4],
            ..Cuts::default()
        };
        let keys = |project: &mut Project, fit, aspect, cuts: Option<&Cuts>| -> Vec<PathBuf> {
            project.settings.fit = fit;
            project.settings.output_spec = OutputSpec::new(aspect, 1080, 30).expect("1080p");
            let key = |(index, scene)| {
                let plan = plan_scene(
                    project,
                    &RenderProjectOptions::for_project(&root),
                    "p",
                    index,
                    scene,
                    &audio,
                    0,
                    &root,
                    project.settings.output_spec,
                    &EncodeSettings::default(),
                    &ImageHashes::default(),
                    cuts,
                    &Cancel::new(),
                    &spoonstill_core::diagnostics::Noop,
                )
                .expect("a plan");
                assert_eq!(plan.request.fit, fit, "drawn as it is keyed");
                plan.request.out
            };
            project.scenes.iter().enumerate().map(key).collect()
        };
        let mut changed = |aspect, cuts| -> Vec<bool> {
            let blurred = keys(&mut project, Fit::Blur, aspect, cuts);
            let cropped = keys(&mut project, Fit::Crop, aspect, cuts);
            blurred.iter().zip(&cropped).map(|(a, b)| a != b).collect()
        };
        assert_eq!(
            changed(Aspect::Landscape16x9, None),
            [false, true, false, true],
            "a picture the film's shape keeps the segment it has"
        );
        // In a Short it is the other way round.
        assert_eq!(
            changed(Aspect::Portrait9x16, None),
            [true, false, true, true]
        );
        // A dissolve is drawn from the scene before, so 003, which fills the
        // frame, still changes with the panel it dissolves out of.
        assert_eq!(
            changed(Aspect::Landscape16x9, Some(&cuts)),
            [false, true, true, true]
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    // ------------------------------------------------------------- D-254

    /// A film of these lines, a wide picture to each, and everything the
    /// readers of pictures would say kept already: no kit and no FFmpeg is
    /// asked. `look` says what the kit saw, and `lettered` where there is
    /// writing.
    fn a_film(
        root: &Path,
        lines: &[&str],
        look: impl Fn(usize) -> Look,
        lettered: &[usize],
    ) -> Project {
        let mut scenes = Vec::new();
        for (at, line) in lines.iter().enumerate() {
            let mut scene = spoken_scene(&format!("{:03}", at + 1), line, "edge");
            scene.image = root.join(format!("{:03}.jpg", at + 1));
            // Its bytes, and so its name in the caches, are its own.
            std::fs::write(&scene.image, format!("picture {at}")).expect("a picture's bytes");
            scene.geometry = Some(SourceGeometry::new(1600, 900, 1, 1).expect("a real size"));
            scenes.push(scene);
        }
        let project = project_of(root, scenes);
        for (at, scene) in project.scenes.iter().enumerate() {
            let name = reading_name(scene, &ImageHashes::default()).expect("a name");
            let folder = state_folder(&project, LOOK_CACHE_DIR);
            keep_reading(
                &folder.join(format!("{name}-{PICTURE_READER}.tsv")),
                &look(at).line(),
            );
            let seen = Seen {
                rows: lettered.contains(&at).then_some(SIGN).into_iter().collect(),
                ..Seen::default()
            };
            let folder = state_folder(&project, LETTERING_CACHE_DIR);
            keep_reading(
                &folder.join(format!("{name}-{LETTERING_READER}.tsv")),
                &format_seen(&seen),
            );
        }
        project
    }

    /// A row of writing where a caption goes.
    const SIGN: Row = Row {
        letters: 14,
        area: Area {
            left: 0.3,
            top: 0.86,
            right: 0.7,
            bottom: 0.9,
        },
    };

    const PLAIN: &str = "The baker carried twenty loaves up the hill before breakfast.";

    /// Somebody a little left of the middle, in a picture of nothing much.
    fn somebody(_: usize) -> Look {
        let area = Area {
            left: 0.32,
            top: 0.25,
            right: 0.44,
            bottom: 0.47,
        };
        Look {
            points: [(0.38, 0.4), (0.7, 0.5)],
            heads: vec![look::Spot { sure: 0.9, area }],
            ..Look::default()
        }
    }

    fn a_transition(kind: Transition) -> Drawn {
        Drawn {
            kind,
            seconds: kind.seconds(),
            because: "a test",
        }
    }

    /// From left of the middle to right of it.
    fn a_slide(seconds: f64) -> Shot {
        let at = |t, x| shot::Key {
            t,
            at: Window::close(1.2, (x, 0.5)),
        };
        Shot::new(ShotKind::Slide, &[at(0.0, 0.45), at(seconds, 0.55)], 0.0)
    }

    fn cuts_of(project: &Project, options: &RenderProjectOptions, log: &dyn Diagnostics) -> Cuts {
        plan_cuts(
            project,
            options,
            "p",
            &occurrences_of(project),
            &ImageHashes::default(),
            &Tools::at("/nonexistent/ffmpeg", "/nonexistent/ffprobe"),
            &Cancel::new(),
            log,
            &|_| {},
        )
        .expect("a Recap film is planned")
    }

    fn recap(root: &Path) -> RenderProjectOptions {
        RenderProjectOptions {
            camera: Some(Camera::Recap),
            living: Some(false),
            ..RenderProjectOptions::for_project(root)
        }
    }

    /// D-254. Forty scenes, one passage of time and one blow. The passage is
    /// given time, the blow lands with the camera and a flash, about as many
    /// other cuts are drawn as are not, and no shot follows its like. What was
    /// chosen and why is in the log.
    #[test]
    fn a_recap_film_is_directed_and_the_plan_is_written_down() {
        let root = scratch("directed");
        let mut lines = vec![PLAIN; 40];
        lines[14] = "Three weeks later, the river froze from bank to bank and nobody could fish.";
        lines[27] = "Crack! The old gate split clean in two and the dogs ran out into the lane.";
        let look = |at| Look {
            mood: if at == 27 {
                VisualMood::Impact
            } else {
                VisualMood::Normal
            },
            ..somebody(at)
        };
        let project = a_film(&root, &lines, look, &[]);
        let log = Recorded::default();
        let cuts = cuts_of(&project, &recap(&root), &log);

        let kind = |at: usize| cuts.kinds[at].map(|drawn| drawn.kind);
        assert_eq!(kind(0), Some(Transition::FadeIn));
        assert_eq!(kind(27), Some(Transition::Flash));
        assert_eq!(cuts.shots[27].kind, ShotKind::Settle);
        let passage = cuts.kinds[14].expect("time has passed");
        assert!(
            passage.because.starts_with("time has passed") && passage.seconds > 0.9,
            "{passage:?}"
        );
        let settles = cuts.shots.iter().filter(|s| s.kind == ShotKind::Settle);
        assert_eq!(settles.count(), 1);
        let drawn = cuts.kinds.iter().flatten().count();
        assert!((8..=24).contains(&drawn), "{drawn} of 40 cuts are drawn");
        let kinds: std::collections::BTreeSet<&str> =
            cuts.shots.iter().map(|shot| shot.kind.as_str()).collect();
        assert!(kinds.len() >= 6, "{kinds:?}");
        for two in cuts.shots.windows(2) {
            assert_ne!(two[0].kind, two[1].kind);
        }

        let events = log.0.lock().expect("the log");
        let said = |message: &str, field: &str| -> Vec<String> {
            let of = |event: &&Event| event.message == message;
            let value = |event: &Event| {
                let found = event.fields.iter().find(|(name, _)| name == field);
                found.map(|(_, value)| value.clone()).expect("the field")
            };
            events.iter().filter(of).map(value).collect()
        };
        let scenes = said("transition planned", "scene");
        assert_eq!(scenes.len(), drawn - 1, "the opening is not one of them");
        assert!(scenes.contains(&"015".to_owned()) && scenes.contains(&"028".to_owned()));
        assert!(said("transition planned", "because").contains(&"a blow lands".to_owned()));
        assert_eq!(said("film planned", "looked_at"), ["40"]);
        assert_eq!(said("film planned", "blows"), ["1"]);
        assert!(said("film planned", "cuts")[0].starts_with("cut "));

        // Deciding again decides the same.
        let quiet = &spoonstill_core::diagnostics::Noop;
        let again = cuts_of(&project, &recap(&root), quiet);
        assert_eq!((&again.kinds, &again.shots), (&cuts.kinds, &cuts.shots));
        // And without transitions every cut is a cut, and every shot the same.
        let options = RenderProjectOptions {
            transitions: Some(false),
            ..recap(&root)
        };
        let plain = cuts_of(&project, &options, quiet);
        assert_eq!(plain.shots, cuts.shots);
        assert_eq!(plain.kinds[0], Some(Drawn::OPENING));
        assert!(plain.kinds[1..].iter().all(Option::is_none));
        let _ = std::fs::remove_dir_all(&root);
    }

    /// D-254. What the kit saw is what is filmed: the camera ends on a thought
    /// where there is one, and a film nobody looked at is directed all the
    /// same.
    #[test]
    fn the_camera_goes_to_what_the_kit_saw() {
        let root = scratch("thoughts");
        let thought = Area {
            left: 0.62,
            top: 0.08,
            right: 0.94,
            bottom: 0.46,
        };
        let look = |at| Look {
            bubble: (at % 5 == 2).then_some(look::Spot {
                sure: 0.9,
                area: thought,
            }),
            ..somebody(at)
        };
        let lines = ["He looked at the letter for a long time, and thought of the house by the sea \
             where they had all lived."; 20];
        let project = a_film(&root, &lines, look, &[]);
        let quiet = &spoonstill_core::diagnostics::Noop;
        let cuts = cuts_of(&project, &recap(&root), quiet);
        for at in [2, 7, 12, 17] {
            let shot = cuts.shots[at];
            assert!(
                matches!(shot.kind, ShotKind::Bubble | ShotKind::Speaker),
                "scene {at}: {shot:?}"
            );
            assert!((0..=20).any(|k| {
                let now = shot.at(shot.seconds() * f64::from(k) / 20.0);
                now.shows(&thought) > 0.95 && now.zoom() > 1.15
            }));
        }

        std::fs::remove_dir_all(state_folder(&project, LOOK_CACHE_DIR)).expect("what was seen");
        let cuts = cuts_of(&project, &recap(&root), quiet);
        let kinds: std::collections::BTreeSet<&str> =
            cuts.shots.iter().map(|shot| shot.kind.as_str()).collect();
        assert!(kinds.len() >= 5, "{kinds:?}");
        assert!(!kinds.contains("bubble") && !kinds.contains("speaker"));
        let _ = std::fs::remove_dir_all(&root);
    }

    /// D-254. An edit is felt where it is made: a line changed leaves nearly
    /// every other scene's shot and cut as it was, so a second render draws a
    /// few scenes and not the film. (On six real films, 1 to 10 at the median
    /// and 37 of 751 at the most. Here every scene is the same scene, which
    /// spreads it further.)
    #[test]
    fn a_line_edited_changes_a_few_scenes_and_not_the_film() {
        let root = scratch("edited");
        let plan = |lines: &[&str]| {
            let project = a_film(&root, lines, somebody, &[]);
            cuts_of(&project, &recap(&root), &spoonstill_core::diagnostics::Noop)
        };
        let before = plan(&[PLAIN; 80]);
        let mut changed: Vec<usize> = (4..80)
            .step_by(7)
            .map(|edited| {
                let mut lines = vec![PLAIN; 80];
                lines[edited] = "She said that the mill had been empty since her grandmother's \
                                 day, and that nobody in the village would go near it after dark.";
                let after = plan(&lines);
                let other = |at: &usize| {
                    before.shots[*at] != after.shots[*at] || before.kinds[*at] != after.kinds[*at]
                };
                (0..80).filter(other).count()
            })
            .collect();
        changed.sort_unstable();
        assert!(
            changed[0] >= 1 && changed[changed.len() / 2] <= 20 && changed[changed.len() - 1] <= 40,
            "{changed:?} of 80 scenes"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    /// D-249. A blow over a page of talk does not land: the page is there to be
    /// read, held or from one balloon to the next, and what it arrives in
    /// leaves it whole. One sign in a picture does not make it a page (D-254):
    /// the blow lands as it would, and without one the camera goes to the sign.
    #[test]
    fn a_page_of_talk_is_read_and_a_sign_is_not_a_page() {
        const CRACK: &str =
            "Crack! The old gate split clean in two and the dogs ran out into the lane.";
        let root = scratch("lettered");
        let mut lines = vec![PLAIN; 20];
        (lines[4], lines[12]) = (CRACK, CRACK);
        let project = a_film(&root, &lines, somebody, &[8, 12]);
        let balloon = |left: f64, top: f64| Area {
            left,
            top,
            right: left + 0.38,
            bottom: top + 0.42,
        };
        let name = reading_name(&project.scenes[4], &ImageHashes::default()).expect("a name");
        keep_reading(
            &state_folder(&project, LETTERING_CACHE_DIR)
                .join(format!("{name}-{LETTERING_READER}.tsv")),
            &format_seen(&Seen {
                balloons: vec![balloon(0.05, 0.05), balloon(0.55, 0.5)],
                ..Seen::default()
            }),
        );
        let cuts = cuts_of(&project, &recap(&root), &spoonstill_core::diagnostics::Noop);

        use ShotKind::{Bubble, Read, Settle, Speaker, Steady};
        let page = cuts.shots[4].kind;
        assert!(matches!(page, Bubble | Read | Speaker | Steady), "{page:?}");
        assert!(cuts.kinds[4].is_none_or(|drawn| {
            use Transition::{Cover, Dip, Dissolve, Slide};
            matches!(drawn.kind, Dissolve | Dip | Cover(_) | Slide(_))
        }));
        assert_eq!(cuts.shots[12].kind, Settle);
        let sign = cuts.shots[8];
        assert!(matches!(sign.kind, Bubble | Speaker), "{sign:?}");
        assert!((0..=20).any(|k| {
            let now = sign.at(sign.seconds() * f64::from(k) / 20.0);
            now.shows(&SIGN.area) > 0.95 && now.zoom() > 1.15
        }));
        for (at, seen) in [(8, vec![SIGN.area]), (12, vec![SIGN.area]), (11, vec![])] {
            assert_eq!(cuts.writing[at], seen, "it fills the frame");
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A page: a panel on the left with its whole height, and two on the right,
    /// one over the other.
    fn two_beside_one() -> Page {
        let page = "columns/0.5/0/0.5/1|one|rows/0.5/0.5/1/0.5|one|one";
        Page::parse(page).expect("a page")
    }

    const TOLD: &str = "\"You came back.\" She put the lamp down and shut the door. The rain \
                        went on. Below, the boats knocked against each other in the dark.";

    /// `a_film` where the second and third pictures are square pages; that they
    /// are is certain of the second.
    fn with_pages(root: &Path) -> Project {
        let mut project = a_film(root, &[PLAIN, TOLD, TOLD, PLAIN], somebody, &[]);
        for (at, sure) in [(1, true), (2, false)] {
            project.scenes[at].geometry = SourceGeometry::new(1200, 1200, 1, 1).ok();
            let seen = Seen {
                page: two_beside_one(),
                sure,
                ..Seen::default()
            };
            let name = reading_name(&project.scenes[at], &ImageHashes::default()).expect("a name");
            keep_reading(
                &state_folder(&project, LETTERING_CACHE_DIR)
                    .join(format!("{name}-{LETTERING_READER}.tsv")),
                &format_seen(&seen),
            );
        }
        project
    }

    /// D-255. What the pictures are decides which are gone through and in what
    /// order, `--artwork` before `artwork:`; and only a Recap film does.
    #[test]
    fn a_page_is_read_as_the_operator_says_it_is() {
        let root = scratch("pages");
        let mut project = with_pages(&root);
        let quiet = spoonstill_core::diagnostics::Noop;
        // The middles of a scene's panels, left or right and up or down.
        let order = |cuts: &Cuts, at: usize| -> Vec<(bool, bool)> {
            let middle = |panel: &Vec<Spot>| {
                let many = f64::from(u32::try_from(panel.len()).expect("corners"));
                let sum = |of: fn(&Spot) -> f64| panel.iter().map(of).sum::<f64>() / many;
                (sum(|p| p.0) < 0.5, sum(|p| p.1) < 0.4)
            };
            cuts.panels[at].iter().map(middle).collect()
        };
        let with = |artwork| RenderProjectOptions {
            artwork,
            ..recap(&root)
        };
        let western = [(true, false), (false, true), (false, false)];
        let eastern = [(false, true), (false, false), (true, false)];
        for (artwork, sure, told) in [
            (None, &western[..], &[][..]),
            (Some(Artwork::Auto), &western, &[]),
            (Some(Artwork::Landscape), &[], &[]),
            (Some(Artwork::Manhwa), &western, &western),
            (Some(Artwork::Manga), &eastern, &eastern),
        ] {
            let cuts = cuts_of(&project, &with(artwork), &quiet);
            assert_eq!(order(&cuts, 1), sure, "{artwork:?}");
            assert_eq!(order(&cuts, 2), told, "{artwork:?}");
            for at in 0..4 {
                let parts = cuts.panels[at].len();
                assert_eq!(cuts.shots[at].parts(), parts, "{artwork:?} {at}");
                assert_eq!(cuts.shots[at].kind == ShotKind::Page, parts > 0);
            }
        }
        project.settings.artwork = Artwork::Manga;
        assert_eq!(order(&cuts_of(&project, &recap(&root), &quiet), 2), eastern);
        let cuts = cuts_of(&project, &with(Some(Artwork::Manhwa)), &quiet);
        assert_eq!(
            order(&cuts, 2),
            western,
            "the command line has the last word"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    /// D-256. The small picture laid over a drawing is gone into, unless the
    /// operator says that these are no comics, or it is in one panel of a page.
    #[test]
    fn a_picture_laid_over_another_is_gone_into_in_a_comic() {
        let root = scratch("asides");
        let project = a_film(&root, &[PLAIN, TOLD, TOLD, PLAIN], somebody, &[]);
        let inset = Area {
            left: 0.7,
            top: 0.02,
            right: 0.98,
            bottom: 0.4,
        };
        let set_in = Seen {
            insets: vec![inset],
            ..Seen::default()
        };
        let page = Seen {
            page: two_beside_one(),
            sure: true,
            ..set_in.clone()
        };
        for (at, seen) in [(1, set_in), (2, page)] {
            let name = reading_name(&project.scenes[at], &ImageHashes::default()).expect("a name");
            keep_reading(
                &state_folder(&project, LETTERING_CACHE_DIR)
                    .join(format!("{name}-{LETTERING_READER}.tsv")),
                &format_seen(&seen),
            );
        }
        for (artwork, second, third) in [
            (None, true, true),
            (Some(Artwork::Manhwa), true, true),
            (Some(Artwork::Manga), true, true),
            (Some(Artwork::Landscape), false, false),
        ] {
            let options = RenderProjectOptions {
                artwork,
                ..recap(&root)
            };
            let shots = cuts_of(&project, &options, &spoonstill_core::diagnostics::Noop).shots;
            assert_eq!(shots[1].kind == ShotKind::Inset, second, "{artwork:?}");
            assert_eq!(shots[2].kind == ShotKind::Page, third, "{artwork:?}");
            assert!([0, 3].iter().all(|at| shots[*at].kind != ShotKind::Inset));
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    /// What was made of the pages is in the log: what the operator said the
    /// pictures were, and which panel is told when — in the film, and not in the
    /// plan, which was made before anybody knew how long the line takes.
    #[test]
    fn the_plan_of_a_page_is_written_down() {
        let root = scratch("pages-logged");
        let project = with_pages(&root);
        let log = Recorded::default();
        let cuts = cuts_of(&project, &recap(&root), &log);
        let seconds = 1.5 * cuts.shots[1].seconds();
        let audio = narration(&root.join("line.wav"), &[(seconds, true)]);
        for at in 0..2 {
            planned_and(&project, &recap(&root), Some(&cuts), at, &audio, &log);
        }
        let events = log.0.lock().expect("the log");
        let of = |message: &str| -> Vec<&Event> {
            events
                .iter()
                .filter(|event| event.message == message)
                .collect()
        };
        let value = |event: &Event, name: &str| -> String {
            let field = event.fields.iter().find(|(key, _)| *key == name);
            field.map(|(_, value)| value.clone()).expect("a field")
        };
        let [page] = of("page planned")[..] else {
            panic!("{events:?}");
        };
        assert_eq!(value(page, "scene"), "002");
        assert_eq!(value(page, "panels"), "3");
        assert_eq!(value(page, "parts"), "3");
        let [page] = of("page told")[..] else {
            panic!("{events:?}");
        };
        assert_eq!(value(page, "scene"), "002");
        let long: f64 = value(page, "seconds").parse().expect("seconds");
        assert!((long - seconds).abs() < 0.05, "{long} for {seconds}");
        let told = value(page, "told");
        let looks: Vec<(&str, f64)> = (told.split(' '))
            .map(|look| look.split_once('@').expect("a panel and when"))
            .map(|(look, t)| (look, t.parse().expect("a time")))
            .filter(|(look, _)| *look != "all")
            .collect();
        let order: Vec<&str> = looks.iter().map(|(look, _)| *look).collect();
        assert_eq!(order, ["1", "2", "3"], "{told}");
        for (look, t) in looks {
            let shot = cuts.shots[1].lasting(long);
            let lit = shot.light(t + 0.02);
            assert_eq!(lit.from.to_string(), look, "{told}");
        }
        let [film] = of("film planned")[..] else {
            panic!("{events:?}");
        };
        assert_eq!(value(film, "artwork"), "auto");
        assert_eq!(value(film, "pages"), "1");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A film that crops its pictures has no panel to go to where the panel is
    /// not on the screen.
    #[test]
    fn a_page_that_lost_a_panel_to_the_crop_is_one_picture() {
        let root = scratch("pages-cropped");
        let mut project = with_pages(&root);
        let quiet = spoonstill_core::diagnostics::Noop;
        assert_eq!(cuts_of(&project, &recap(&root), &quiet).panels[1].len(), 3);
        project.settings.fit = spoonstill_core::Fit::Crop;
        project.scenes[1].geometry = SourceGeometry::new(900, 1600, 1, 1).ok();
        assert!(cuts_of(&project, &recap(&root), &quiet).panels[1].is_empty());
        let _ = std::fs::remove_dir_all(&root);
    }

    /// D-255. A film that crops keeps the people in it: everything that is
    /// planned is planned for the part that is kept, the scene is drawn and keyed
    /// as that part, and so is what the next one dissolves out of. Every other
    /// film is planned, drawn and keyed as it was.
    #[test]
    fn a_film_that_crops_keeps_the_people() {
        let root = scratch("kept-people");
        let on_top = |_| {
            let mut look = somebody(0);
            look.heads[0].area.top = 0.02;
            look.heads[0].area.bottom = 0.27;
            look
        };
        let mut project = a_film(&root, &[PLAIN; 3], on_top, &[]);
        let tall = SourceGeometry::new(1448, 1086, 1, 1).expect("a size");
        for scene in &mut project.scenes[..2] {
            scene.geometry = Some(tall);
        }
        let audio = narration(&root.join("line.wav"), &[(1.0, true)]);
        let quiet = spoonstill_core::diagnostics::Noop;
        let planned = |project: &Project, cuts: &Cuts| -> Vec<SceneRequest> {
            let plan = |(index, scene)| {
                plan_scene(
                    project,
                    &recap(&root),
                    "p",
                    index,
                    scene,
                    &audio,
                    0,
                    &root,
                    project.settings.output_spec,
                    &EncodeSettings::default(),
                    &ImageHashes::default(),
                    Some(cuts),
                    &Cancel::new(),
                    &quiet,
                )
                .expect("a plan")
                .request
            };
            project.scenes.iter().enumerate().map(plan).collect()
        };
        // The same film with the middle of every picture kept.
        let in_the_middle = |cuts: &Cuts| Cuts {
            kinds: vec![Some(a_transition(Transition::Dissolve)); 3],
            shots: cuts.shots.clone(),
            ..Cuts::default()
        };
        let as_planned = |cuts: &Cuts| Cuts {
            places: cuts.places.clone(),
            ..in_the_middle(cuts)
        };

        let whole = cuts_of(&project, &recap(&root), &quiet);
        let same = |cuts: &Cuts, project: &Project| -> Vec<bool> {
            let (one, other) = (
                planned(project, &as_planned(cuts)),
                planned(project, &in_the_middle(cuts)),
            );
            (one.iter().zip(&other))
                .map(|(a, b)| a.out == b.out)
                .collect()
        };
        assert_eq!(same(&whole, &project), [true; 3], "it does not crop");
        assert!(planned(&project, &whole)[0].source_geometry == Some(tall));

        project.settings.fit = Fit::Crop;
        let cropped = cuts_of(&project, &recap(&root), &quiet);
        for (index, face) in cropped.faces.iter().enumerate() {
            assert!(
                face.len() == 1 && face[0].top > 0.0 && face[0].bottom < 1.0,
                "scene {index} is planned without its face: {face:?}"
            );
        }
        // 003 fills the frame and is cut nowhere, but dissolves out of one that is.
        assert_eq!(same(&cropped, &project), [false; 3]);
        let drawn = planned(&project, &as_planned(&cropped));
        let kept = |geometry: Option<SourceGeometry>| {
            geometry.and_then(|geometry| geometry.off_the_middle())
        };
        let up = kept(drawn[0].source_geometry).expect("kept further up").1;
        assert!(up < 0.3, "{up}");
        assert_eq!(kept(drawn[2].source_geometry), None);
        let before = drawn[2]
            .transition
            .as_ref()
            .and_then(|cut| cut.previous.as_ref());
        assert_eq!(
            kept(before.map(|before| before.geometry)).map(|k| k.1),
            Some(up)
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A balloon where somebody's face is, is their face; what the kit knows to
    /// be a thought is not said a second time.
    #[test]
    fn a_white_face_is_not_a_balloon() {
        let look = somebody(0);
        let face = look.heads[0].area;
        let says = Area {
            left: 0.55,
            top: 0.1,
            right: 0.8,
            bottom: 0.3,
        };
        let seen = Seen {
            balloons: vec![face, says],
            ..Seen::default()
        };
        let areas = |look: &Look| -> Vec<Area> {
            (written_in(look, &seen).iter())
                .map(|words| words.area)
                .collect()
        };
        assert_eq!(areas(&look), [says]);
        assert_eq!(areas(&Look::default()), [says, face], "nobody knows it");
        // A balloon that somebody's head reaches into is a balloon.
        let large = Seen {
            balloons: vec![Area {
                left: 0.1,
                right: 0.6,
                ..face
            }],
            ..Seen::default()
        };
        assert_eq!(written_in(&look, &large).len(), 1);
        let thinking = Look {
            bubble: Some(look::Spot {
                sure: 0.9,
                area: Area { left: 0.5, ..says },
            }),
            ..look
        };
        assert!(areas(&thinking).is_empty());
    }

    fn planned(
        project: &Project,
        options: &RenderProjectOptions,
        cuts: Option<&Cuts>,
        index: usize,
        audio: &ResolvedAudio,
    ) -> SceneRequest {
        let quiet = spoonstill_core::diagnostics::Noop;
        planned_and(project, options, cuts, index, audio, &quiet)
    }

    fn planned_and(
        project: &Project,
        options: &RenderProjectOptions,
        cuts: Option<&Cuts>,
        index: usize,
        audio: &ResolvedAudio,
        log: &dyn Diagnostics,
    ) -> SceneRequest {
        plan_scene(
            project,
            options,
            "p",
            index,
            &project.scenes[index],
            audio,
            0,
            &project.root,
            output(),
            &EncodeSettings::default(),
            &ImageHashes::default(),
            cuts,
            &Cancel::new(),
            log,
        )
        .expect("a plan")
        .request
    }

    /// D-249. A plain cut asks for no transition and no frame of the scene
    /// before it, and is not rendered again when that scene changes. A dissolve
    /// is — for what it is drawn from, and for nothing else: a Recap scene is
    /// the same segment wherever it sits in the film.
    #[test]
    fn a_scene_depends_on_the_one_before_only_when_it_shows_it() {
        let root = scratch("depends");
        let project = a_film(&root, &[PLAIN; 4], somebody, &[]);
        let audio = narration(&root.join("line.wav"), &[(3.0, true)]);
        let cuts = Cuts {
            kinds: vec![
                Some(Drawn::OPENING),
                None,
                Some(a_transition(Transition::Dissolve)),
                Some(a_transition(Transition::Flash)),
            ],
            ..cuts_of(&project, &recap(&root), &spoonstill_core::diagnostics::Noop)
        };
        let options = recap(&root);
        let render = |project: &Project, cuts: &Cuts| -> Vec<SceneRequest> {
            (0..project.scenes.len())
                .map(|at| planned(project, &options, Some(cuts), at, &audio))
                .collect()
        };
        let names = |requests: &[SceneRequest]| -> Vec<PathBuf> {
            requests.iter().map(|request| request.out.clone()).collect()
        };
        let first = render(&project, &cuts);
        assert!(first[1].transition.is_none(), "{:?}", first[1].transition);
        let dissolve = first[2].transition.as_ref().expect("a dissolve");
        let old = dissolve.previous.as_ref().expect("the scene before");
        assert_eq!(old.image, project.scenes[1].image);
        assert_eq!(old.shot, cuts.shots[1]);
        // Under a flash the picture is there at once, and none of the last.
        let flash = first[3].transition.as_ref().expect("a flash");
        assert!(flash.previous.is_none());

        let changed = |cuts: &Cuts| -> Vec<bool> {
            (names(&first).iter().zip(names(&render(&project, cuts))))
                .map(|(before, after)| *before != after)
                .collect()
        };
        // Another picture in 002: it is drawn again, and so is what dissolves
        // out of it. Nothing else.
        let picture = &project.scenes[1].image;
        std::fs::write(picture, "another picture").expect("a new picture");
        assert_eq!(changed(&cuts), [false, true, true, false]);
        std::fs::write(picture, "picture 1").expect("the old picture");
        // Nor does another shot of it, which the dissolve shows the end of.
        let mut shots = cuts.shots.clone();
        shots[1] = a_slide(5.0);
        let other = Cuts {
            kinds: cuts.kinds.clone(),
            shots,
            ..Cuts::default()
        };
        assert_eq!(changed(&other), [false, true, true, false]);

        // The film with its first scene gone. A project from before D-153 seeds
        // a move with the scene's place, which a planned shot does not have.
        assert_eq!(
            project.settings.motion_seed,
            spoonstill_core::MotionSeed::V1
        );
        let mut shorter = project_of(&root, project.scenes[1..].to_vec());
        shorter.settings = project.settings.clone();
        let moved = Cuts {
            kinds: cuts.kinds[1..].to_vec(),
            shots: cuts.shots[1..].to_vec(),
            ..Cuts::default()
        };
        assert_eq!(names(&render(&shorter, &moved)), names(&first)[1..]);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// D-253. A scene whose living picture could not be drawn goes under a name
    /// the sweep knows and no scene looks for.
    #[test]
    fn a_stand_in_is_swept_as_a_segment_and_never_found_as_one() {
        let root = scratch("stand-in");
        let project = a_film(&root, &[PLAIN; 4], somebody, &[]);
        let audio = narration(&root.join("line.wav"), &[(3.0, true)]);
        let mut names = Vec::new();
        for at in 0..4 {
            let request = planned(&project, &recap(&root), None, at, &audio);
            names.push(request.stand_in.expect("a name for the stand-in"));
            names.push(request.out);
        }
        for name in &names {
            let name = name.file_name().expect("a name").to_string_lossy();
            assert!(is_our_segment(&name), "{name}");
        }
        names.sort();
        names.dedup();
        assert_eq!(names.len(), 8, "{names:?}");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// D-253. A panic in the work comes out of it, soon: the voice was watched
    /// until a flag was set that a panic never set, so the render never ended.
    #[test]
    fn a_panic_ends_the_watch_on_the_voice() {
        let (done, told) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let outcome = std::panic::catch_unwind(|| {
                with_the_voice_watched(&spoonstill_core::diagnostics::Noop, &|_| {}, || {
                    panic!("a bug");
                })
            });
            let _ = done.send(outcome.is_err());
        });
        let panicked = told.recv_timeout(std::time::Duration::from_secs(20));
        assert_eq!(panicked, Ok(true), "the watch outlived the work");
    }

    /// D-248. The captions of a look for a whole episode are planned clear of a
    /// sign in the picture, with either camera; every other look's stay put.
    ///
    /// And clear of it for the whole of a move (D-253): the second sign is above
    /// where the captions go, until a pan brings it down to them.
    #[test]
    fn a_caption_is_burned_in_clear_of_the_writing() {
        let root = scratch("clear-of");
        let mut project = a_film(&root, &[PLAIN; 3], somebody, &[1]);
        let above = Row {
            area: Area {
                top: 0.74,
                bottom: 0.78,
                ..SIGN.area
            },
            ..SIGN
        };
        let name = reading_name(&project.scenes[2], &ImageHashes::default()).expect("a name");
        keep_reading(
            &state_folder(&project, LETTERING_CACHE_DIR)
                .join(format!("{name}-{LETTERING_READER}.tsv")),
            &format_seen(&Seen {
                rows: vec![above],
                ..Seen::default()
            }),
        );
        for (scene, kind) in project.scenes[1..]
            .iter_mut()
            .zip([MotionKind::PanRight, MotionKind::PanUp])
        {
            scene.spec.motion.kind = Some(kind);
        }
        let audio = ResolvedAudio {
            kind: SILENT_KIND,
            ..narration(&root.join("line.wav"), &[(4.0, true)])
        };
        let burned_in = |theme, camera, index| {
            let options = RenderProjectOptions {
                subtitles: Some(true),
                subtitle_theme: Some(theme),
                camera: Some(camera),
                ..recap(&root)
            };
            let cuts = plan_cuts(
                &project,
                &options,
                "p",
                &[0; 3],
                &ImageHashes::default(),
                &Tools::at("/nonexistent/ffmpeg", "/nonexistent/ffprobe"),
                &Cancel::new(),
                &spoonstill_core::diagnostics::Noop,
                &|_| {},
            );
            let drawn = planned(&project, &options, cuts.as_ref(), index, &audio);
            let subtitles = drawn.subtitles.expect("a caption");
            assert_eq!(subtitles.placement, Placement::Bottom);
            (subtitles.lift, drawn.motion.expect("a move"))
        };
        let size = SourceGeometry::new(1600, 900, 1, 1).expect("a real size");
        for camera in [Camera::Classic, Camera::Recap] {
            for look in [SubtitleTheme::Episode, SubtitleTheme::Follow] {
                assert!(burned_in(look, camera, 0).0.abs() < f64::EPSILON);
                for (scene, sign) in [(1, SIGN.area), (2, above.area)] {
                    let (lift, motion) = burned_in(look, camera, scene);
                    let own = look.area(Placement::Bottom, output());
                    let captions = Area {
                        top: own.top - lift,
                        bottom: own.bottom - lift,
                        ..own
                    };
                    for percent in 0..=100 {
                        let p = f64::from(percent) / 100.0;
                        let now = seen_at(size, output(), Fit::Crop, motion, sign, p);
                        assert!(!captions.touches(&now), "{camera} {scene}: {lift} at {p}");
                    }
                    // Above the sign, and no further than that takes. One that
                    // the camera never brings down to them is left alone.
                    let still = (camera, scene) == (Camera::Recap, 2) && lift.abs() < f64::EPSILON;
                    let far = still || (0.05..0.30).contains(&lift);
                    assert!(far, "{camera} {scene}: {lift}");
                }
            }
            for scene in [1, 2] {
                let (lift, _) = burned_in(SubtitleTheme::Classic, camera, scene);
                assert!(lift.abs() < f64::EPSILON);
            }
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    /// D-252. A depth map that was cut short, or came back as zeros, is measured
    /// again: being there is not being whole.
    #[test]
    fn a_damaged_depth_map_is_as_good_as_none() {
        let root = scratch("damaged-map");
        let file = root.join("map.bin");
        let mut whole = b"SSDEPTH1".to_vec();
        for side in [160u32, 90] {
            whole.extend(side.to_le_bytes());
        }
        whole.extend(vec![0xffu8; 2 * 160 * 90 + 2 * 64 * 64]);
        std::fs::write(&file, &whole).expect("write a map");
        assert!(is_whole(&file));

        let third = whole.len() / 3;
        let mut zeros = whole.clone();
        zeros[third..2 * third].fill(0);
        for damaged in [&whole[..2 * third], &zeros, b"not a map", b""] {
            std::fs::write(&file, damaged).expect("write a damaged map");
            assert!(!is_whole(&file));
        }
        assert!(!is_whole(&root.join("absent.bin")));
        let _ = std::fs::remove_dir_all(&root);
    }

    /// D-255. A living picture is held still where it is written on and where a
    /// drawing is set into it, and a page of panels does not live at all: near
    /// and far are not apart across a gutter.
    #[test]
    fn a_drawing_set_into_a_picture_is_held_still_and_a_page_does_not_live() {
        let root = scratch("insets");
        let project = a_film(&root, &[PLAIN; 3], somebody, &[]);
        let name =
            |at: usize| reading_name(&project.scenes[at], &ImageHashes::default()).expect("a name");
        let maps = state_folder(&project, DEPTH_CACHE_DIR);
        std::fs::create_dir_all(&maps).expect("a folder of maps");
        let mut map = b"SSDEPTH1".to_vec();
        for side in [16u32, 9] {
            map.extend(side.to_le_bytes());
        }
        map.extend(vec![0xffu8; 2 * 16 * 9 + 2 * 64 * 64]);
        for at in 0..3 {
            std::fs::write(maps.join(format!("{}-{DEPTH_READER}.bin", name(at))), &map)
                .expect("write a map");
        }
        let inset = Area {
            left: 0.7,
            top: 0.1,
            right: 0.95,
            bottom: 0.4,
        };
        let set_in = Seen {
            rows: vec![SIGN],
            insets: vec![inset],
            ..Seen::default()
        };
        let page = Seen {
            page: two_beside_one(),
            sure: true,
            ..Seen::default()
        };
        for (at, seen) in [(1, set_in), (2, page)] {
            let kept = format!("{}-{LETTERING_READER}.tsv", name(at));
            keep_reading(
                &state_folder(&project, LETTERING_CACHE_DIR).join(kept),
                &format_seen(&seen),
            );
        }
        let cuts = plan_cuts(
            &project,
            &RenderProjectOptions {
                living: Some(true),
                ..recap(&root)
            },
            "p",
            &[0; 3],
            &ImageHashes::default(),
            &Tools::at("/nonexistent/ffmpeg", "/nonexistent/ffprobe"),
            &Cancel::new(),
            &spoonstill_core::diagnostics::Noop,
            &|_| {},
        )
        .expect("a planned film");
        let still = |at: usize| cuts.living[at].as_ref().map(|living| living.still.clone());
        assert_eq!(still(0), Some(vec![]));
        let held = still(1).expect("a picture that lives");
        assert!(held.contains(&inset) && held.len() == 2, "{held:?}");
        assert_eq!(still(2), None, "a page");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// D-254. What was kept about a picture is used while it is whole, for
    /// every scene that shows it; a map that is damaged is not. What is not
    /// kept and cannot be looked at now is said once, and is nothing.
    #[test]
    fn a_picture_is_looked_at_once_and_what_is_missing_is_nothing() {
        let root = scratch("looked");
        let mut project = a_film(&root, &[PLAIN; 4], somebody, &[]);
        // 004 shows what 001 shows, and nothing was kept about 003.
        std::fs::write(&project.scenes[3].image, "picture 0").expect("the same picture");
        let name =
            |at: usize| reading_name(&project.scenes[at], &ImageHashes::default()).expect("a name");
        let maps = state_folder(&project, DEPTH_CACHE_DIR);
        std::fs::create_dir_all(&maps).expect("a folder of maps");
        let map = |at: usize| maps.join(format!("{}-{DEPTH_READER}.bin", name(at)));
        let mut whole = b"SSDEPTH1".to_vec();
        for side in [16u32, 9] {
            whole.extend(side.to_le_bytes());
        }
        whole.extend(vec![0xffu8; 2 * 16 * 9 + 2 * 64 * 64]);
        std::fs::write(map(0), &whole).expect("a map");
        std::fs::write(map(1), &whole[..100]).expect("a damaged map");
        let missing = state_folder(&project, LOOK_CACHE_DIR)
            .join(format!("{}-{PICTURE_READER}.tsv", name(2)));
        std::fs::remove_file(missing).expect("what was seen in 003");
        let (first, last) = (map(0), map(3));
        assert_eq!(first, last);

        // Nothing here can look at a picture: no size to look at it by.
        for scene in &mut project.scenes[1..3] {
            scene.geometry = None;
        }
        let look = |lives| {
            pictures_looked_at(
                &project,
                lives,
                &ImageHashes::default(),
                &Tools::at("/nonexistent/ffmpeg", "/nonexistent/ffprobe"),
                &Cancel::new(),
                &spoonstill_core::diagnostics::Noop,
                &|_| {},
            )
        };
        let seen = Some(somebody(0));
        let with = |look: &Option<Look>, map: Option<&PathBuf>| Looked {
            look: look.clone(),
            map: map.cloned(),
        };
        assert_eq!(
            look(true),
            [
                with(&seen, Some(&first)),
                with(&seen, None),
                Looked::default(),
                with(&seen, Some(&first)),
            ]
        );
        assert!(look(false).iter().all(|looked| looked.map.is_none()));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn scenes_drawn_again_are_named_while_they_are_few() {
        assert_eq!(
            drawn_again(&["014"]),
            "the saved video of scene 014 is damaged, so it is being drawn again"
        );
        assert_eq!(
            drawn_again(&["003", "014"]),
            "the saved video of scenes 003, 014 is damaged, so they are being drawn again"
        );
        assert!(drawn_again(&["001"; 40]).contains(" 40 scenes "));
    }

    /// A film with the plain camera and a look that stays put asks nothing of
    /// its pictures, and is planned as it always was.
    #[test]
    fn a_classic_film_reads_no_picture() {
        let root = scratch("classic");
        let project = a_film(&root, &[PLAIN], somebody, &[]);
        std::fs::remove_dir_all(root.join(STATE_DIR)).expect("nothing kept");
        for options in [
            RenderProjectOptions::for_project(&root),
            with_subtitles(&root),
            RenderProjectOptions {
                subtitle_theme: Some(SubtitleTheme::Episode),
                subtitle_file: Some(true),
                ..RenderProjectOptions::for_project(&root)
            },
        ] {
            let log = Recorded::default();
            let planned = plan_cuts(
                &project,
                &options,
                "p",
                &[0],
                &ImageHashes::default(),
                &Tools::at("/nonexistent/ffmpeg", "/nonexistent/ffprobe"),
                &Cancel::new(),
                &log,
                &|_| {},
            );
            assert!(planned.is_none());
            assert!(log.0.lock().expect("the log").is_empty());
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    /// What was seen survives the cache, nothing is an answer, and a file that
    /// was cut short is not one. A picture that cannot be read is logged and is
    /// one drawing with no writing: it costs the reading, never the film.
    #[test]
    fn a_reading_is_whole_or_it_is_read_again() {
        let two = Seen {
            rows: vec![SIGN, SIGN],
            balloons: vec![Area {
                top: 0.1,
                bottom: 0.3,
                ..SIGN.area
            }],
            stacked: true,
            page: two_beside_one(),
            sure: true,
            insets: vec![SIGN.area],
        };
        let kept = format_seen(&two);
        assert_eq!(parse_seen(&kept), Some(two));
        let nothing = Seen::default();
        assert_eq!(parse_seen(&format_seen(&nothing)), Some(nothing));
        for damaged in [
            "",
            "\n",
            "0\t1\t0\tone\tone\tsure\n",
            "1\t0\t0\tone\tone\tsure\n",
            "0\t0\t1\tone\tone\tsure\n",
            "x\t0\t0\tone\tone\tsure\n",
            "0\t0\t0\ton\tone\tsure\n",
            "0\t0\t0\tone\ton\tsure\n",
            "0\t0\t0\tone\tone\tsur\n",
            "0\t0\t0\tone\tone\tsure\tone\n",
            "0\t0\t0\tone\tone\n",
            // What was kept before a picture had panels.
            "0\t0\tone\n",
            "0\n",
        ] {
            assert_eq!(parse_seen(damaged), None, "{damaged:?}");
        }
        for long in 0..kept.len() {
            assert_eq!(parse_seen(&kept[..long]), None, "{:?}", &kept[..long]);
        }

        let root = scratch("unread");
        let project = a_film(&root, &[PLAIN; 2], somebody, &[0, 1]);
        let name = reading_name(&project.scenes[0], &ImageHashes::default()).expect("a name");
        let path = state_folder(&project, LETTERING_CACHE_DIR)
            .join(format!("{name}-{LETTERING_READER}.tsv"));
        std::fs::write(path, "1\tone\n").expect("cut short");
        let log = Recorded::default();
        let seen = pictures_seen(
            &project,
            &ImageHashes::default(),
            &Tools::at("/nonexistent/ffmpeg", "/nonexistent/ffprobe"),
            &Cancel::new(),
            &log,
            &|_| {},
        );
        let sign = Seen {
            rows: vec![SIGN],
            ..Seen::default()
        };
        assert_eq!(seen, [Seen::default(), sign]);
        let events = log.0.lock().expect("the log");
        let warned = |event: &&Event| event.message == "picture not read for writing";
        assert_eq!(events.iter().filter(warned).count(), 1);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// D-240. What 0.1.36 saved about a photograph stored on its side was made
    /// with its width and height swapped. None of it may be found again, and
    /// everything saved about any other picture must be.
    #[test]
    fn a_photograph_on_its_side_is_not_drawn_from_what_was_saved_squashed() {
        use spoonstill_core::SourceGeometry;

        let root = scratch("turned-keys");
        let mut scene = spoken_scene("001", "a line", "edge");
        scene.image = root.join("001.jpg");
        std::fs::write(&scene.image, "a picture").expect("a picture's bytes");
        let hash = spoonstill_media::scene::hash_file(&scene.image).expect("its hash");
        let living = LivingShot {
            depth: root.join("depth.bin"),
            living: Living {
                amp: 0.0085,
                dx: 1.0,
                focus: 0.4,
                ..Living::FLAT
            },
            still: Vec::new(),
        };
        let upright = SourceGeometry::new(900, 1600, 1, 1).expect("a real size");
        let stored = SourceGeometry::new(1600, 900, 1, 1).expect("a real size");
        // The size alone cannot tell them apart: this is why it is marked.
        assert_eq!(stored.turned().width(), upright.width());

        let mut said = |geometry| {
            scene.geometry = Some(geometry);
            let name = reading_name(&scene, &ImageHashes::default());
            (living_key(&living, &scene), name)
        };
        let as_ever = format!("{}:dav2s-640-g12b14-1", living.living.descriptor());
        assert_eq!(said(upright), (as_ever.clone(), Some(hash.clone())));
        assert_eq!(
            said(stored.turned()),
            (
                format!("{as_ever}:upright"),
                Some(format!("{hash}-upright"))
            )
        );
        // Writing that stays still is in the key, wherever it is (D-254).
        scene.geometry = Some(upright);
        let mut lettered = living.clone();
        let places = [SIGN.area, somebody(0).heads[0].area];
        let keys: Vec<String> = (0..=2)
            .map(|some| {
                lettered.still = places[..some].to_vec();
                living_key(&lettered, &scene)
            })
            .collect();
        assert!(keys[0] == as_ever && keys[1] != keys[0] && keys[2] != keys[1]);
        let _ = std::fs::remove_dir_all(&root);
    }

    fn a_request(encoder: VideoEncoder) -> SceneRequest {
        let mut request = SceneRequest::new(
            PathBuf::from("still.jpg"),
            PathBuf::from("line.wav"),
            PathBuf::from("seg.mp4"),
            output(),
        );
        request.encode.encoder = encoder;
        request
    }

    fn refused() -> MediaError {
        MediaError::Exit {
            program: "ffmpeg".to_owned(),
            command: "ffmpeg -c:v h264_nvenc".to_owned(),
            code: Some(1),
            stderr: "OpenEncodeSessionEx failed: incompatible client key (21)".to_owned(),
        }
    }

    /// D-199: a scene the graphics card refuses is encoded on the processor,
    /// and the film keeps going.
    #[test]
    fn a_scene_the_graphics_card_refuses_is_encoded_on_the_processor() {
        let mut asked = Vec::new();
        let outcome = with_processor_fallback(
            &a_request(VideoEncoder::Hardware("h264_nvenc".to_owned())),
            &Cancel::new(),
            &spoonstill_core::diagnostics::Noop,
            |request| {
                asked.push(request.encode.encoder.clone());
                if request.encode.encoder.is_software() {
                    Ok("encoded")
                } else {
                    Err(refused())
                }
            },
        );
        assert_eq!(outcome.expect("the processor encoded it"), "encoded");
        assert_eq!(
            asked,
            vec![
                VideoEncoder::Hardware("h264_nvenc".to_owned()),
                VideoEncoder::Software
            ]
        );
    }

    /// Nothing to fall back to from libx264, and a stopped run is not retried.
    #[test]
    fn a_software_failure_or_a_cancellation_is_not_tried_again() {
        let mut calls = 0;
        let outcome: Result<(), _> = with_processor_fallback(
            &a_request(VideoEncoder::Software),
            &Cancel::new(),
            &spoonstill_core::diagnostics::Noop,
            |_| {
                calls += 1;
                Err(refused())
            },
        );
        assert!(outcome.is_err());
        assert_eq!(calls, 1);

        let cancel = Cancel::new();
        cancel.request();
        let mut calls = 0;
        let outcome: Result<(), _> = with_processor_fallback(
            &a_request(VideoEncoder::Hardware("h264_nvenc".to_owned())),
            &cancel,
            &spoonstill_core::diagnostics::Noop,
            |_| {
                calls += 1;
                Err(refused())
            },
        );
        assert!(outcome.is_err());
        assert_eq!(calls, 1, "Stop means stop, not encode it again on the CPU");
    }

    /// D-254. What failed in a way that may pass is drawn once more and not
    /// twice; what is wrong with a file, or was stopped, is not; and a fault
    /// that stops every scene is not waited out scene by scene.
    #[test]
    fn a_scene_that_was_not_drawn_is_drawn_once_more() {
        let unusable = || MediaError::UnusableInput {
            path: PathBuf::from("a.jpg"),
            detail: "it is not a picture".to_owned(),
        };
        let film = |failed: &[usize], scenes: usize| -> Vec<Outcome<Result<usize, MediaError>>> {
            (0..scenes)
                .map(|i| {
                    Outcome::Done(if failed.contains(&i) {
                        Err(refused())
                    } else {
                        Ok(i)
                    })
                })
                .collect()
        };
        let good = |outcomes: &[Outcome<Result<usize, MediaError>>]| -> Vec<usize> {
            (0..outcomes.len())
                .filter(|&i| matches!(outcomes[i], Outcome::Done(Ok(_))))
                .collect()
        };

        // Two failed for the moment, one for good and one twice.
        let mut outcomes = film(&[1, 4, 5], 7);
        outcomes[3] = Outcome::Done(Err(unusable()));
        let (mut asked, mut given_up) = (Vec::new(), Vec::new());
        draw_again(
            &mut outcomes,
            &|| false,
            |i| {
                asked.push(i);
                Some(if i == 4 { Err(refused()) } else { Ok(i) })
            },
            |i, _| given_up.push(i),
        );
        assert_eq!(asked, [1, 4, 5]);
        assert_eq!(good(&outcomes), [0, 1, 2, 5, 6]);
        assert!(given_up.is_empty(), "it was said where it was drawn");

        // A full disk: three are tried, and the rest are told of.
        let mut outcomes = film(&[0, 1, 2, 3, 4, 5], 6);
        let (mut asked, mut given_up) = (Vec::new(), Vec::new());
        let again = |i| {
            asked.push(i);
            Some(Err(refused()))
        };
        draw_again(&mut outcomes, &|| false, again, |i, _| given_up.push(i));
        assert_eq!((asked, given_up), (vec![0, 1, 2], vec![3, 4, 5]));

        // No use in it: a line was never spoken. And a stopped run ends.
        let mut given_up = Vec::new();
        let none = |_| None::<Result<usize, MediaError>>;
        draw_again(&mut film(&[2], 3), &|| false, none, |i, _| given_up.push(i));
        assert_eq!(given_up, [2]);
        draw_again(
            &mut film(&[2], 3),
            &|| true,
            |_| panic!("a stopped run drew a scene"),
            |_, _| panic!("a stopped run is not a list of failures"),
        );
    }

    /// D-254. While the pictures are read every scene worker waits and holds
    /// nothing, so what is free then is no reason to take another.
    #[test]
    fn no_worker_joins_before_the_scenes_are_being_drawn() {
        let more = || pool::Room::More;
        assert_eq!(room_once_drawing(None, more), pool::Room::Enough);
        let soon = WORKERS_SETTLE / 2;
        assert_eq!(room_once_drawing(Some(soon), more), pool::Room::Enough);
        assert_eq!(
            room_once_drawing(Some(WORKERS_SETTLE), more),
            pool::Room::More
        );
    }

    /// D-199: a trickling service begins a new streak per line; the warning
    /// is said once, and again only after ten minutes.
    #[test]
    fn a_trickling_throttle_is_announced_once_per_ten_minutes() {
        let t0 = std::time::Instant::now();
        assert!(worth_announcing(None, 1, t0), "the first streak is said");
        let told = Some((1, t0));
        assert!(
            !worth_announcing(told, 1, t0 + ANNOUNCE_AT_MOST_EVERY),
            "the same streak never twice"
        );
        assert!(
            !worth_announcing(told, 2, t0 + std::time::Duration::from_secs(90)),
            "a line let through and the next refused is not news"
        );
        assert!(worth_announcing(told, 2, t0 + ANNOUNCE_AT_MOST_EVERY));
    }

    // ------------------------------------------------------------- D-259

    fn story(root: &Path) -> RenderProjectOptions {
        RenderProjectOptions {
            camera: Some(Camera::Story),
            ..RenderProjectOptions::for_project(root)
        }
    }

    /// A film under the Story camera: slow pushes, and an effect where the line
    /// has a reason, which is in the log. `--transitions off` leaves every
    /// picture as it was and takes the effects out; and it is never graded or
    /// given depth, whatever the kit can do.
    #[test]
    fn a_story_film_is_told_and_the_plan_is_written_down() {
        let root = scratch("told");
        let mut lines = vec![PLAIN; 40];
        lines[14] = "Three weeks later, the river froze from bank to bank and nobody could fish.";
        lines[27] = "The powder store exploded, and the roof came down in the lane.";
        lines[34] = "Meanwhile, the ferry had reached the island and tied up.";
        let project = a_film(&root, &lines, somebody, &[]);
        let log = Recorded::default();
        let cuts = cuts_of(&project, &story(&root), &log);

        assert_eq!(cuts.told.len(), 40);
        let opens: Vec<(usize, Transition)> = (cuts.kinds.iter().enumerate())
            .filter_map(|(at, drawn)| Some((at, drawn.as_ref()?.kind)))
            .collect();
        assert_eq!(opens, [(14, Transition::Dawn), (34, Transition::Glide)]);
        let beats: Vec<usize> = (0..40).filter(|k| cuts.told[*k].beat.is_some()).collect();
        assert_eq!(beats, [0, 27]);
        let closes: Vec<usize> = (0..40).filter(|k| cuts.told[*k].closes).collect();
        assert_eq!(closes, [13]);
        assert!(cuts.shots.iter().all(|shot| shot.kind == ShotKind::Creep));
        assert!(cuts.living.iter().all(Option::is_none));

        let events = log.0.lock().expect("the log");
        let field = |message: &str, scene: Option<&str>, name: &str| -> String {
            let value = |event: &Event, name: &str| {
                let found = event.fields.iter().find(|(key, _)| key == name);
                found.map(|(_, value)| value.clone())
            };
            let of = events.iter().find(|event| {
                let own = value(event, "scene");
                event.message == message && scene.is_none_or(|id| own.as_deref() == Some(id))
            });
            value(of.expect(message), name).expect(name)
        };
        assert!(field("beat planned", Some("028"), "kind").starts_with("flash@"));
        assert_eq!(
            field("beat planned", Some("028"), "because"),
            "something goes off"
        );
        assert_eq!(
            field("transition planned", Some("015"), "because"),
            "time has passed"
        );
        assert_eq!(field("film planned", None, "beats"), "bounce 1, flash 1");

        let quiet = &spoonstill_core::diagnostics::Noop;
        let options = RenderProjectOptions {
            transitions: Some(false),
            ..story(&root)
        };
        let plain = cuts_of(&project, &options, quiet);
        assert_eq!(plain.shots, cuts.shots);
        assert!(plain.kinds.iter().all(Option::is_none));
        assert!(
            plain
                .told
                .iter()
                .all(|told| told.beat.is_none() && !told.closes)
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    /// Where a scene is in the film decides none of its segment's name but for
    /// what happens on its cuts, so a film told again draws only what changed.
    #[test]
    fn a_story_segment_is_named_for_what_is_drawn_in_it() {
        let root = scratch("told-keys");
        let quiet = &spoonstill_core::diagnostics::Noop;
        let audio = ResolvedAudio {
            path: root.join("n.wav"),
            key: 7,
            duration: 4.0,
            reused: true,
            kind: "silent",
        };
        let names = |lines: &[&str], options: &RenderProjectOptions| -> Vec<PathBuf> {
            let project = a_film(&root, lines, somebody, &[]);
            let cuts = cuts_of(&project, options, quiet);
            let name = |(index, scene)| {
                let plan = plan_scene(
                    &project,
                    options,
                    "p",
                    index,
                    scene,
                    &audio,
                    0,
                    &root,
                    project.settings.output_spec,
                    &EncodeSettings::default(),
                    &ImageHashes::default(),
                    Some(&cuts),
                    &Cancel::new(),
                    quiet,
                );
                plan.expect("a plan").request.out
            };
            project.scenes.iter().enumerate().map(name).collect()
        };
        let mut lines = vec![PLAIN; 20];
        let before = names(&lines, &story(&root));
        assert_eq!(names(&lines, &story(&root)), before);
        let all: std::collections::BTreeSet<&PathBuf> = before.iter().collect();
        assert_eq!(all.len(), 20);
        // An explosion in one scene is drawn in that scene and no other.
        lines[15] = "The powder store exploded and fell.";
        let after = names(&lines, &story(&root));
        let changed: Vec<usize> = (0..20).filter(|k| before[*k] != after[*k]).collect();
        assert_eq!(changed, [15]);
        // Going through black is drawn in both.
        lines[15] = "Three weeks later, the river froze from bank to bank.";
        let after = names(&lines, &story(&root));
        let changed: Vec<usize> = (0..20).filter(|k| before[*k] != after[*k]).collect();
        assert_eq!(changed, [14, 15]);
        // And no other camera draws what this one does.
        let other = names(&vec![PLAIN; 20], &recap(&root));
        assert!(before.iter().zip(&other).all(|(a, b)| a != b));
        let _ = std::fs::remove_dir_all(&root);
    }

    /// One shot under two cameras is two segments: one is graded and carries its
    /// own background with it, the other is not and does not. And the Recap one
    /// keeps the key it had before there was a Story camera, a number taken from
    /// the code of v0.1.42.
    #[test]
    fn one_shot_is_not_one_segment_under_two_cameras() {
        let key = |camera| {
            let shot = a_slide(3.0);
            let motion = MotionSpec {
                shot: Some(shot),
                ..MotionSpec::new(MotionKind::ZoomIn, 0.1, Anchor::Center).with_camera(camera)
            };
            segment_key(
                "aaaaaaaaaaaaaaaa",
                7,
                90,
                motion,
                OutputSpec::new(Aspect::Landscape16x9, 1080, 30).expect("1080p"),
                &EncodeSettings::default(),
                None,
                None,
                None,
                None,
                None,
                None,
            )
        };
        assert_ne!(key(Camera::Story), key(Camera::Recap));
        assert_eq!(key(Camera::Recap), 0xc750_cd1e_2bb5_a691);
    }

    /// Somebody who speaks for three scenes is white in all of them, and the
    /// scene after is told.
    #[test]
    fn a_speech_over_several_scenes_stays_the_speakers() {
        let root = scratch("one-speech");
        let lines = [
            "He opened the letter. \"We are well,\" it said. \"The boat is sold.",
            "We have taken a house by the mill.",
            "Come before the ice does.\"",
            "He put the kettle on.",
        ];
        let scenes = (lines.iter().enumerate())
            .map(|(at, line)| spoken_scene(&format!("{:03}", at + 1), line, "edge"))
            .collect();
        let project = project_of(&root, scenes);
        let options = RenderProjectOptions {
            subtitles: Some(true),
            subtitle_theme: Some(SubtitleTheme::Dialogue),
            ..RenderProjectOptions::for_project(&root)
        };
        // Silent: there is no sound to listen to, and none is looked for.
        let audio = ResolvedAudio {
            path: root.join("there-is-no-such-file.wav"),
            key: 7,
            duration: 4.0,
            reused: true,
            kind: "silent",
        };
        let whose = |at: u32| -> Vec<bool> {
            let spec = captions_for(
                &project,
                &options,
                &project.scenes[at as usize],
                &audio,
                &[],
                at,
                &Cancel::new(),
                &spoonstill_core::diagnostics::Noop,
            );
            let spec = spec.expect("timed").expect("it has words");
            spec.cues.iter().map(|cue| cue.aloud).collect()
        };
        let first = whose(0);
        assert!(!first[0] && first[first.len() - 1], "{first:?}");
        assert!(whose(1).iter().all(|aloud| *aloud));
        assert!(whose(2).iter().all(|aloud| *aloud));
        assert!(whose(3).iter().all(|aloud| !aloud));
        let _ = std::fs::remove_dir_all(&root);
    }
}
