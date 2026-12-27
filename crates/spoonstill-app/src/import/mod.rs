//! Turning a folder into a project (D-013, D-050, D-056).
//!
//! Nothing here renders. This is the stage that reads what an operator wrote —
//! a `project.yaml`, a CSV manifest, or nothing but a folder of images — and
//! produces either scenes the renderer will accept or a list of everything
//! wrong, each item carrying the scene it belongs to.
//!
//! ```text
//! settings::load   project.yaml, or the defaults if there is none
//! rows::collect    the CSV manifest, or stem-keyed pairing (D-050)
//! core::validate   exactly one audio source, motion parses, ids are usable
//! resolve          every path contained in the project root (D-054)
//! MediaCheck       and every file really is the media it claims to be
//! ```
//!
//! **Every stage contributes to one problem list.** That is the whole design:
//! plan.md §M2 asks `still validate` to report every problem at once, and a
//! pipeline that fails at the first stage reports its own stage's problems and
//! hides the rest. Only two things abort — a `project.yaml` that will not
//! parse and a manifest that will not parse — because after either of those
//! there is nothing left to check.
//!
//! ## The probe is not optional, and it is not an extension check
//!
//! plan.md §M2: *extensions are a hint, not evidence*. A `.jpg` that is really
//! a PDF, a zero-byte `.mp3`, and `truncated.jpg` all pass any name-based test
//! and all fail a render (D-052). So the last stage asks `ffprobe`. It is
//! behind [`MediaCheck`] so the tests here need no FFmpeg and no fixtures —
//! and so that M3's queue can swap in a cached implementation when it probes
//! 500 files rather than 3.

pub mod rows;
pub mod settings;

use std::path::{Path, PathBuf};
use std::time::Duration;

use spoonstill_core::path_safety::{PathError, RealPath, resolve_within, without_verbatim_prefix};
use spoonstill_core::project::{
    AudioSource, Problem, ProblemKind, SceneSpec, Validation, validate_drafts,
};
use spoonstill_core::remedy::Remedy;
use spoonstill_core::{Fit, OutputSpec, SourceGeometry};
use spoonstill_media::scene::Cancel;

use crate::pool;
use spoonstill_media::{Tools, probe};

pub use rows::{Awaiting, Mode, Rows, RowsError};
pub use settings::{Settings, SettingsError};

/// How long a single validation probe may take.
///
/// Shorter than the render-time probe budget on purpose: `still validate` is
/// meant to be quick, and a file that takes ten seconds to identify is a file
/// worth reporting rather than waiting for.
pub const VALIDATE_PROBE_TIMEOUT: Duration = Duration::from_secs(10);

/// What a file is supposed to be.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    /// The still.
    Image,
    /// The narration.
    Audio,
}

impl Role {
    /// The manifest column this role comes from, for the problem message.
    #[must_use]
    pub const fn field(self) -> &'static str {
        match self {
            Role::Image => "image",
            Role::Audio => "audio_file",
        }
    }
}

/// What a look at a file measured, on its way to finding it usable.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Measured {
    /// How big a still is.
    Still(SourceGeometry),
    /// About how many seconds a narration lasts, as its own header has it: to
    /// plan by (D-254). What a scene lasts is measured on the normalized
    /// artifact (D-021).
    Narration(f64),
}

/// Deciding whether a file really is the media it claims to be.
///
/// A trait because the answer needs a subprocess, and because the tests for
/// everything *around* it should not.
///
/// **`Sync`, because it is asked concurrently** (D-149). One probe per file on
/// one thread made `still validate` take 15 seconds over 200 scenes on a
/// ten-core machine; the same 400 `ffprobe` calls through `xargs -P 8` take
/// 0.80. The bound is on the trait rather than on the one call site so that
/// "a check may be asked from several threads at once" is a promise every
/// implementation makes, including the stand-ins in tests.
pub trait MediaCheck: Sync {
    /// What was measured of the file if it is usable in that role, or a human
    /// cause (D-052).
    ///
    /// `None` for any check that does not measure — a stand-in in a test, or
    /// `--no-probe`, which believes every extension and looks at nothing.
    ///
    /// It is **returned rather than discarded** because the probe that decides
    /// whether a still is usable is the same probe that knows how big it is,
    /// and asking twice would double the cost of `still validate` to learn
    /// something already in hand (F-13). A narration's length likewise.
    ///
    /// # Errors
    ///
    /// A sentence an operator can act on — already mapped from FFmpeg's
    /// stderr, never raw.
    fn check(&self, path: &Path, role: Role) -> Result<Option<Measured>, String>;

    /// Whether this check can run at all on this machine (D-103).
    ///
    /// Asked **once, before any file is looked at**. A check whose subprocess
    /// is not installed fails identically for every file, and answering that
    /// per file states one installable fact five hundred times while burying
    /// it under the operator's own filenames. Answered here, it is one
    /// project-level problem that names the missing tool.
    ///
    /// The default is "it can", so a check that needs nothing — every
    /// in-memory one in the tests below — implements only [`MediaCheck::check`].
    ///
    /// # Errors
    ///
    /// A [`Remedy`]: the plain sentence an operator reads, the tool id the
    /// window turns into an Install button, and the technical detail kept
    /// apart from both (D-105).
    fn ready(&self) -> Result<(), Remedy> {
        Ok(())
    }
}

/// The real check: ask `ffprobe`.
#[derive(Debug, Clone)]
pub struct ProbeCheck {
    tools: Tools,
    timeout: Duration,
}

impl ProbeCheck {
    /// Use the `ffmpeg` and `ffprobe` on this machine.
    #[must_use]
    pub fn from_env() -> Self {
        ProbeCheck {
            tools: Tools::from_env(),
            timeout: VALIDATE_PROBE_TIMEOUT,
        }
    }
}

impl Default for ProbeCheck {
    fn default() -> Self {
        Self::from_env()
    }
}

impl MediaCheck for ProbeCheck {
    fn ready(&self) -> Result<(), Remedy> {
        self.tools.ready()
    }

    fn check(&self, path: &Path, role: Role) -> Result<Option<Measured>, String> {
        // A sentence first, then the evidence (D-150). A probe that exits
        // non-zero used to reach the operator as `ffprobe exited 1` over an
        // argv and a `[mp3 @ 0x…]` line — a traceback, in a list where the
        // photograph beside it got *"the image is unreadable or truncated"*.
        // One problem list, one standard.
        let looked = match role {
            Role::Image => probe::probe_still(&self.tools, path, self.timeout),
            Role::Audio => probe(&self.tools, path, self.timeout),
        };
        let probed = looked.map_err(|e| {
            let mut message = unreadable(role, &e);
            // Indented, so the evidence reads as a continuation of the sentence
            // rather than as a second problem starting at the margin.
            for line in e.to_string().lines() {
                message.push_str("\n  ");
                message.push_str(line);
            }
            message
        })?;
        match role {
            // `source_geometry` already refuses a file with no video stream
            // and one that probes as 0x0 — `truncated.jpg` is the fixture for
            // exactly that, and it must be named rather than divided by.
            Role::Image => probed
                .source_geometry()
                .map(|geometry| Some(Measured::Still(geometry)))
                .map_err(|e| e.to_string()),
            Role::Audio => {
                if probed.audio().is_none() {
                    return Err("carries no audio stream".to_owned());
                }
                // This refuses the file that has no usable audio at all,
                // `zero_byte.mp3` being the fixture. The duration is something
                // to plan by and no more: D-021 measures it on the normalized
                // artifact, later.
                match probed.audio_duration() {
                    Some(seconds) => Ok(Some(Measured::Narration(seconds))),
                    None => Err("has an audio stream but no usable duration".to_owned()),
                }
            }
        }
    }
}

/// The other check: believe every extension and look at nothing.
///
/// Behind `still validate --no-probe`, and behind the window's narration save
/// (D-182), which needs a project's *shape* and nothing about its media.
/// Measured at 500 scenes: **0.01 s against 1.32 s**, because the probe pool
/// is essentially the whole cost of reading a project and everything before it
/// is free.
///
/// It lives here rather than in the CLI because it now has two callers, and
/// this codebase has already paid for one convention implemented twice
/// (D-111). **What it gives up is stated where it is defined**: nothing is
/// measured, so a truncated photograph is believed and no D-145 undersized
/// warning can be produced. A caller that reports problems to an operator
/// wants [`ProbeCheck`]; a caller that wants to know which scenes exist wants
/// this.
#[derive(Debug, Clone, Copy, Default)]
pub struct SkipProbe;

impl MediaCheck for SkipProbe {
    fn check(&self, _path: &Path, _role: Role) -> Result<Option<Measured>, String> {
        Ok(None)
    }
}

/// A file size an operator can read (D-150).
///
/// Integer megabytes truncate, and every size between D-126's 256 KiB ceiling
/// and one megabyte truncated to **`0 MB`** — so a 400 KB script was refused
/// with *"is 0 MB of text — no scene can hold more than 256 KB of narration"*,
/// which is a sentence arguing against itself. Below a megabyte this reports
/// KB; above it, one decimal place.
#[must_use]
pub fn human_size(bytes: u64) -> String {
    if bytes < 1024 {
        return format!("{bytes} bytes");
    }
    if bytes < 1024 * 1024 {
        return format!("{} KB", bytes / 1024);
    }
    #[allow(clippy::cast_precision_loss)]
    let megabytes = bytes as f64 / (1024.0 * 1024.0);
    format!("{megabytes:.1} MB")
}

/// What to say about a file the probe could not read (D-150).
///
/// One sentence, in the operator's terms, put **in front of** the technical
/// half rather than instead of it: D-105's rule is that a terminal loses
/// nothing, so the argv and the stderr still follow — they are what a report
/// is checked against, and D-016 wants them in the bundle. What changed is
/// which of the two the operator reads first.
fn unreadable(role: Role, error: &spoonstill_media::MediaError) -> String {
    let what = match role {
        Role::Image => "an image",
        Role::Audio => "a recording",
    };
    match error {
        spoonstill_media::MediaError::Timeout { .. } => {
            format!("took too long to read — it may not be {what} at all")
        }
        // Everything else is the ordinary case: the file is there, and the
        // probe would not have it. Naming a cause we have not established
        // would be a guess, so this names the two that are worth checking.
        _ => format!(
            "is not {what} this can read — it is truncated, or in a format FFmpeg does not know"
        ),
    }
}

/// A scene whose paths have been resolved and whose files have been seen.
#[derive(Debug, Clone, PartialEq)]
pub struct ResolvedScene {
    /// The row as validated, still carrying the operator's own spelling.
    pub spec: SceneSpec,
    /// Canonical path to the still, inside the project (D-054).
    pub image: PathBuf,
    /// What the probe measured the still to be, when it ran (F-13).
    ///
    /// `None` under `--no-probe` and in any check that does not measure — the
    /// absence means "not measured", never "measured as nothing", and no
    /// warning is derived from it.
    pub geometry: Option<SourceGeometry>,
    /// Canonical path to the supplied narration, for
    /// [`AudioSource::File`] scenes only.
    pub audio: Option<PathBuf>,
    /// About how many seconds that narration lasts, when the probe ran.
    pub length: Option<f64>,
}

/// A project, as far as it can be known without rendering anything.
#[derive(Debug)]
pub struct Project {
    /// Canonical project root.
    pub root: PathBuf,
    /// Project-level settings, defaulted where the file was silent.
    pub settings: Settings,
    /// Which mode the rows came from (D-050).
    pub mode: Mode,
    /// Scenes that resolved, in render order.
    pub scenes: Vec<ResolvedScene>,
    /// Everything wrong, from every stage, in one list.
    pub problems: Vec<Problem>,
    /// Numbered scenes waiting for a picture (D-193), in render order. Not in
    /// `scenes`, because nothing here can render them yet.
    pub awaiting: Vec<rows::Awaiting>,
}

impl Project {
    /// Whether anything found stops a render.
    ///
    /// The render gate. Warnings — an unpaired take, an image no manifest row
    /// mentions — are reported and do not block (D-050).
    #[must_use]
    pub fn has_errors(&self) -> bool {
        self.problems
            .iter()
            .any(|p| p.severity() >= spoonstill_core::Severity::Error)
    }

    /// Problems that stop the render.
    pub fn errors(&self) -> impl Iterator<Item = &Problem> {
        self.problems
            .iter()
            .filter(|p| p.severity() >= spoonstill_core::Severity::Error)
    }

    /// Problems that do not.
    pub fn warnings(&self) -> impl Iterator<Item = &Problem> {
        self.problems
            .iter()
            .filter(|p| p.severity() < spoonstill_core::Severity::Error)
    }
}

/// The project could not be read at all.
#[derive(Debug)]
pub enum ImportError {
    /// The root does not exist, or is not a directory.
    NoProject {
        /// What was asked for.
        path: PathBuf,
    },
    /// `project.yaml` will not load.
    Settings(SettingsError),
    /// The rows will not load.
    Rows(RowsError),
    /// The operator stopped the run while the project was being read (D-186).
    ///
    /// An error rather than a partly-filled [`Project`], and that is the
    /// whole reason this variant exists. A cancelled probe pool hands back
    /// `NotAdmitted` for every row it never started, and the resolution loop
    /// below turns a row with no resolved image into **no scene at all** —
    /// so without this, stopping a render at n=500 would have returned a
    /// project of however many scenes happened to finish, and every caller
    /// would have believed it.
    Cancelled,
}

impl std::fmt::Display for ImportError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ImportError::NoProject { path } => {
                write!(f, "{} is not a project folder", path.display())
            }
            ImportError::Settings(e) => write!(f, "{e}"),
            ImportError::Rows(e) => write!(f, "{e}"),
            ImportError::Cancelled => f.write_str("cancelled — the project was still being read"),
        }
    }
}

impl std::error::Error for ImportError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            ImportError::NoProject { .. } => None,
            ImportError::Settings(e) => Some(e),
            ImportError::Rows(e) => Some(e),
            ImportError::Cancelled => None,
        }
    }
}

/// `std::fs::canonicalize`, which is the one thing `spoonstill-core` cannot do
/// for itself (D-010, D-054).
///
/// Visible to the crate because the render destination is held to the same
/// containment rule as every input path, by the same code (D-112).
pub(crate) struct StdFs;

impl RealPath for StdFs {
    fn real_path(&self, path: &Path) -> Option<PathBuf> {
        // Spelled the way FFmpeg and the operator both read it, never in the
        // `\\?\` extended-length form `canonicalize` returns on Windows (D-142).
        std::fs::canonicalize(path)
            .ok()
            .map(without_verbatim_prefix)
    }
}

/// How many files are probed at once (D-149).
///
/// Twice the render pool's default, and for the same reason `--audio-jobs` is:
/// a probe is a short subprocess that spends its life waiting, not a worker
/// holding a prescale canvas, so D-144's memory rule does not apply to it and
/// the core count is not the binding constraint. Measured on this machine, 400
/// `ffprobe` calls: 9.39 s in sequence, 0.80 s at eight at a time.
fn probe_jobs() -> usize {
    pool::default_jobs().saturating_mul(2).max(1)
}

/// Read a project folder and say everything that is true about it.
///
/// `cancel` stops the probe pool, which is the only expensive stage here
/// (D-186). Everything before it — the folder scan, the YAML, the pairing,
/// every pure rule — is measured at **0.01 s** against the probes' 1.32 s at
/// n=500, so there is nothing else worth interrupting.
///
/// # Errors
///
/// [`ImportError`] only for the cases where there is nothing left to check:
/// no folder, an unparseable `project.yaml`, an unparseable manifest, or a
/// cancellation. Everything else is a [`Problem`] in the returned project.
pub fn load(root: &Path, media: &dyn MediaCheck, cancel: &Cancel) -> Result<Project, ImportError> {
    let root = std::fs::canonicalize(root)
        .map(without_verbatim_prefix)
        .map_err(|_| ImportError::NoProject {
            path: root.to_path_buf(),
        })?;
    if !root.is_dir() {
        return Err(ImportError::NoProject { path: root });
    }

    let (settings, mut problems) = settings::load(&root).map_err(ImportError::Settings)?;
    let rows = rows::collect(&root, &settings).map_err(ImportError::Rows)?;
    problems.extend(rows.problems);

    // Whether the probe can run at all is asked once, here, and not once per
    // file (D-103). When it cannot, the rows still resolve — the operator sees
    // their scenes, and one problem tells them what to install — rather than
    // every image being reported as unusable media, which is both untrue and
    // unactionable.
    let probes = media.ready();
    if let Err(remedy) = &probes {
        problems.push(Problem::in_project(ProblemKind::ToolingMissing {
            remedy: remedy.clone(),
        }));
    }
    let probes = probes.is_ok();

    let Validation {
        scenes,
        problems: validation_problems,
    } = validate_drafts(&rows.drafts, &settings.provider, &settings.voice);
    problems.extend(validation_problems);

    // Resolution runs over the **drafts**, not over the rows that validated.
    // A row with a missing `duration` and a mistyped image path has two
    // mistakes, and reporting only the first means two runs to find two
    // problems — which is the thing plan.md §M2 asks us not to do.
    //
    // Several at a time (D-149). Every row here is two `ffprobe` spawns and no
    // shared state, so this was a ten-core machine watching one subprocess at a
    // time: 200 scenes took 15 seconds. Each row collects **its own** problem
    // list and they are merged in input order afterwards, because "print every
    // problem at once" (plan.md §M2) is worth nothing if the order changes
    // between two runs over one folder.
    let resolved_rows = pool::run(&rows.drafts, probe_jobs(), cancel, |_, draft| {
        let mut mine = Vec::new();
        let files = resolve_files(&root, draft, media, probes, &mut mine);
        (files, mine)
    });

    let mut files: Vec<ResolvedFiles> = Vec::with_capacity(rows.drafts.len());
    for outcome in resolved_rows {
        // A row the pool never started means the run was stopped — `pool::run`
        // produces `NotAdmitted` for no other reason. It used to fall through
        // to `unwrap_or_default()`, which is right when nothing can cancel and
        // silently wrong the moment something can: a default has no image, a
        // row with no image becomes no scene, and the caller would have been
        // handed a project missing however many scenes were still in flight
        // (D-186).
        let Some((row, mine)) = outcome.done() else {
            return Err(ImportError::Cancelled);
        };
        files.push(row);
        problems.extend(mine);
    }

    // And a cancellation that arrived after the last row was admitted stopped
    // this run just as much. Without this, a signal landing in the final
    // moments of validation leaves every row `Done` and reports **the probes
    // the signal itself killed** as unreadable photographs — measured before
    // the fix at *"7 problems stop this render"*, then 7, then 6, then 6,
    // because the count is however many `ffprobe` children were in flight.
    // A false problem list is worse than a slow one (D-186).
    if cancel.is_requested() {
        return Err(ImportError::Cancelled);
    }

    let mut resolved = Vec::with_capacity(scenes.len());
    for spec in scenes {
        // The first draft with this id is the one that validated: duplicates
        // are dropped by `validate_drafts`, first occurrence kept.
        let Some(index) = rows
            .drafts
            .iter()
            .position(|d| d.id.trim() == spec.id.as_str())
        else {
            continue;
        };
        let Some(image) = files[index].image.clone() else {
            continue;
        };
        let audio = match &spec.source {
            AudioSource::File { .. } => match files[index].audio.clone() {
                Some(path) => Some(path),
                // The file is named and unusable; its problem is already
                // recorded, and a scene with no narration is not renderable.
                None => continue,
            },
            // TTS and silence have no file to find yet — the artifact they
            // resolve to is produced at render time and probed then (D-021).
            AudioSource::Tts { .. } | AudioSource::Silent { .. } => None,
        };
        resolved.push(ResolvedScene {
            spec,
            image,
            geometry: files[index].geometry,
            length: files[index].length.filter(|_| audio.is_some()),
            audio,
        });
    }

    if let Mode::Manifest(_) = rows.mode {
        problems.extend(unlisted_images(&root, &rows.drafts, &files));
    }

    if let Some(kind) = undersized_sources(&resolved, &settings.output_spec, settings.fit) {
        problems.push(Problem::in_project(kind));
    }

    if let Some(kind) = undrawable_captions(&resolved, settings.subtitles) {
        problems.push(Problem::in_project(kind));
    }

    // Scenes waiting for a picture (D-193). One line for the project, not one
    // per scene — a chapter is a hundred and fifty of them, and one fact said
    // a hundred and fifty times is how warnings stop being read (D-145). With
    // no picture anywhere, `NoScenes` would say "no image/narration pairs
    // found" over a grid full of the operator's lines; this says what is true.
    if let Some(first) = rows.awaiting.first() {
        let none_pictured = resolved.is_empty();
        if none_pictured {
            problems.retain(|p| !matches!(p.kind, ProblemKind::NoScenes));
        }
        problems.push(Problem::in_project(ProblemKind::NeedsPicture {
            scenes: rows.awaiting.len(),
            first: first.id.clone(),
            none_pictured,
        }));
    }

    order_by_scene(&mut problems, &rows.drafts);

    Ok(Project {
        root,
        settings,
        mode: rows.mode,
        scenes: resolved,
        problems,
        awaiting: rows.awaiting,
    })
}

/// Group the problem list by scene, in render order.
///
/// The stages produce problems stage by stage, which puts a scene's validation
/// problem and its missing-file problem pages apart in a 500-row report. An
/// operator fixes a project row by row, so the report is ordered row by row —
/// project-level problems first, because a bad `aspect` is often why the rest
/// of the list looks the way it does.
///
/// A **stable** sort, so the order stages ran in is still the order within one
/// scene: what the row says, then whether its files are there, then whether
/// they are what they claim.
fn order_by_scene(problems: &mut [Problem], drafts: &[spoonstill_core::SceneDraft]) {
    let position = |problem: &Problem| -> (u8, usize) {
        match &problem.scene {
            None => (0, 0),
            Some(id) => (
                1,
                drafts
                    .iter()
                    .position(|d| d.id.trim() == id.as_str())
                    // A scene the drafts do not name cannot happen today; if
                    // it ever does, it sorts last rather than vanishing.
                    .unwrap_or(usize::MAX),
            ),
        }
    };
    problems.sort_by_key(position);
}

/// What one row's paths resolved to.
#[derive(Debug, Default)]
struct ResolvedFiles {
    image: Option<PathBuf>,
    /// The still's measured geometry, when the probe ran (F-13). `None` under
    /// `--no-probe`, which measures nothing.
    geometry: Option<SourceGeometry>,
    audio: Option<PathBuf>,
    /// The narration's length, under the same condition.
    length: Option<f64>,
}

/// Resolve one row's files, recording a problem for each that will not do.
///
/// Both cells are attempted even when the first fails, so an operator who
/// mistyped both paths is told about both.
fn resolve_files(
    root: &Path,
    draft: &spoonstill_core::SceneDraft,
    media: &dyn MediaCheck,
    probes: bool,
    problems: &mut Vec<Problem>,
) -> ResolvedFiles {
    // A row whose id is unusable has already been reported as such; its path
    // problems have nothing to attach to, and repeating them under a made-up
    // id would be worse than leaving them for the re-run.
    let Ok(id) = spoonstill_core::SceneId::new(&draft.id) else {
        return ResolvedFiles::default();
    };

    let cell = |value: &Option<String>| -> Option<PathBuf> {
        value
            .as_deref()
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
    };

    let image = cell(&draft.image)
        .and_then(|path| resolve_file(root, &id, &path, Role::Image, media, probes, problems));
    let audio = cell(&draft.audio)
        .and_then(|path| resolve_file(root, &id, &path, Role::Audio, media, probes, problems));

    let measured = |file: &Option<(PathBuf, Option<Measured>)>| file.as_ref()?.1;
    ResolvedFiles {
        geometry: match measured(&image) {
            Some(Measured::Still(geometry)) => Some(geometry),
            _ => None,
        },
        length: match measured(&audio) {
            Some(Measured::Narration(seconds)) => Some(seconds),
            _ => None,
        },
        image: image.map(|(path, _)| path),
        audio: audio.map(|(path, _)| path),
    }
}

/// Resolve one path, and carry back what the probe measured while it was
/// there (F-13) — `None` for a check that does not measure.
fn resolve_file(
    root: &Path,
    id: &spoonstill_core::SceneId,
    requested: &Path,
    role: Role,
    media: &dyn MediaCheck,
    probes: bool,
    problems: &mut Vec<Problem>,
) -> Option<(PathBuf, Option<Measured>)> {
    let value = requested.display().to_string();

    let resolved = match resolve_within(root, requested, &StdFs) {
        Ok(path) => path,
        Err(error) => {
            problems.push(Problem::in_scene(
                id.clone(),
                ProblemKind::Path {
                    field: role.field(),
                    value,
                    error,
                },
            ));
            return None;
        }
    };

    // A directory resolves and contains fine; it is still not an image.
    // Caught here rather than in path_safety, because "is this a file" is a
    // question about media, not about safety (D-054).
    if !resolved.is_file() {
        problems.push(Problem::in_scene(
            id.clone(),
            ProblemKind::Path {
                field: role.field(),
                value,
                error: PathError::Missing,
            },
        ));
        return None;
    }

    // `probes` is false only when the tooling itself is missing, which is
    // already one problem on this project. The file is taken at its extension
    // for now — the render cannot start regardless, and the operator gets to
    // see the film they have been building instead of an empty window.
    if !probes {
        return Some((resolved, None));
    }

    match media.check(&resolved, role) {
        Ok(measured) => Some((resolved, measured)),
        Err(detail) => {
            problems.push(Problem::in_scene(
                id.clone(),
                ProblemKind::NotUsableMedia {
                    field: role.field(),
                    value,
                    detail,
                },
            ));
            None
        }
    }
}

/// Whether the photographs are smaller than the frame they render into (F-13).
///
/// Cover-fit (D-034) scales a still until it fills the frame, so a still that
/// is smaller in either axis is enlarged — and then the Ken Burns zoom samples
/// a sub-region and enlarges it further. One shown whole on a blurred
/// background (D-240) is enlarged only when it is smaller in both. That is a legitimate trade and not a
/// mistake, so it is a warning; what was wrong before this was the silence.
/// 699 of the author's 741 real scenes are 1376x768 into a 1920x1080 frame and
/// `still validate` reported "no problems" for every one of them.
///
/// **One problem for the whole project**, not one per scene: 699 identical
/// lines state one fact 699 times and the fix is one setting. The smallest is
/// named so the operator can go and look at it.
///
/// The suggested short edge is the largest at which **every** measured still
/// renders at its own detail, so taking it is one change rather than a search.
/// Scenes with no measured geometry — `--no-probe` — are not counted, because
/// nothing was looked at.
#[must_use]
pub fn undersized_sources(
    scenes: &[ResolvedScene],
    out: &OutputSpec,
    fit: Fit,
) -> Option<ProblemKind> {
    let measured: Vec<(&ResolvedScene, SourceGeometry)> = scenes
        .iter()
        .filter_map(|scene| scene.geometry.map(|g| (scene, g)))
        .collect();
    if measured.is_empty() {
        return None;
    }

    let undersized: Vec<(&ResolvedScene, SourceGeometry)> = measured
        .iter()
        .filter(|(_, g)| !g.fills(out, fit))
        .copied()
        .collect();
    if undersized.is_empty() {
        return None;
    }

    // Furthest from covering the frame, and the **first** of any that tie, so
    // the message does not change between two runs over the same folder.
    let (worst, geometry) = undersized
        .iter()
        .min_by_key(|(_, g)| g.native_short_edge(out, fit))
        .copied()?;

    // The largest size that fits **every** still, not just the worst one: a
    // suggestion that still enlarges some other scene is a second run.
    let native = measured
        .iter()
        .map(|(_, g)| g.native_short_edge(out, fit))
        .min()
        .unwrap_or(0);

    Some(ProblemKind::UndersizedSources {
        scenes: undersized.len(),
        total: measured.len(),
        smallest: worst.spec.id.as_str().to_owned(),
        width: geometry.display_width(),
        height: geometry.display_height(),
        out_width: out.width(),
        out_height: out.height(),
        native_short_edge: (native > 0).then_some(native),
    })
}

/// Whether any caption says something the bundled fonts cannot draw (D-157).
///
/// Inter covers Latin, Greek and Cyrillic; Noto Sans Devanagari was added for
/// Hindi. Everything else — Bengali, Tamil, Arabic, Chinese, an emoji — still
/// comes out as one empty box per character, because bundling a Noto face per
/// script is tens of megabytes in a batch renderer. That is a defensible place
/// to stop; being silent about it is not, since the boxes are burned into the
/// picture and the operator meets them in the finished film.
///
/// **Only when subtitles are on**, because a caption that is never drawn cannot
/// be drawn wrongly. The run's own `--subtitles` / `--no-subtitles` answer is
/// applied later, in `film::apply_subtitle_override`, on exactly D-145's
/// reasoning: a warning about the wrong run is worse than none.
///
/// **One problem for the project**, counted, with the first scene named — the
/// same rule as [`undersized_sources`], and for the same reason: a script is
/// unbundled for every scene that uses it.
#[must_use]
pub fn undrawable_captions(scenes: &[ResolvedScene], subtitles: bool) -> Option<ProblemKind> {
    if !subtitles {
        return None;
    }
    let mut affected = 0usize;
    let mut first: Option<String> = None;
    let mut characters: Vec<char> = Vec::new();
    for scene in scenes {
        let Some(caption) = scene.spec.caption.as_deref() else {
            continue;
        };
        let missing = spoonstill_media::caption::undrawable(caption);
        if missing.is_empty() {
            continue;
        }
        affected += 1;
        first.get_or_insert_with(|| scene.spec.id.as_str().to_owned());
        for ch in missing {
            // Capped, because a whole unbundled script is dozens of letters and
            // a message that lists them all is a message nobody finishes.
            if !characters.contains(&ch) && characters.len() < MAX_NAMED_CHARACTERS {
                characters.push(ch);
            }
        }
    }
    Some(ProblemKind::UndrawableCaption {
        scenes: affected,
        first: first?,
        characters: characters
            .iter()
            .map(|c| c.to_string())
            .collect::<Vec<_>>()
            .join(" "),
        drawn: DRAWN_SCRIPTS.to_owned(),
    })
}

/// How many undrawable characters the message names before it stops.
const MAX_NAMED_CHARACTERS: usize = 8;

/// The scripts the bundled faces cover, named in the operator's terms.
///
/// A list rather than a font name: "Inter and Noto Sans Devanagari" answers a
/// question about typography, and the question being asked is *why is my
/// caption a row of boxes*.
const DRAWN_SCRIPTS: &str = "Latin, Greek, Cyrillic and Devanagari";

/// Images sitting in the project root that no manifest row mentions (D-056).
///
/// A warning, not an error, and only in manifest mode: the manifest is the
/// complete list of scenes when it exists, so an image not in it will not be
/// rendered. That is correct for a source asset and wrong for a row somebody
/// forgot to add, and only the operator can tell those apart.
///
/// Compared against every row's **image cell**, not against the scenes that
/// resolved — an image whose row failed validation is still listed, and
/// warning that it is unlisted would be simply untrue.
///
/// Top level only. Recursing would turn every `originals/` folder into a wall
/// of warnings, which is how warnings stop being read.
fn unlisted_images(
    root: &Path,
    drafts: &[spoonstill_core::SceneDraft],
    files: &[ResolvedFiles],
) -> Vec<Problem> {
    let Ok(entries) = std::fs::read_dir(root) else {
        return Vec::new();
    };

    // Canonical where the path resolved, and the raw cell otherwise, so a row
    // pointing at a file that does not exist still counts as listing it.
    let mut used: Vec<PathBuf> = files.iter().filter_map(|f| f.image.clone()).collect();
    used.extend(drafts.iter().filter_map(|d| {
        let cell = d.image.as_deref()?.trim();
        (!cell.is_empty()).then(|| root.join(cell))
    }));

    let mut names: Vec<String> = entries
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
        .filter_map(|entry| {
            let name = entry.file_name().to_str()?.to_owned();
            if name.starts_with('.') {
                return None;
            }
            let extension = Path::new(&name).extension()?.to_str()?.to_ascii_lowercase();
            if !rows::IMAGE_EXTENSIONS.contains(&extension.as_str()) {
                return None;
            }
            // Compare canonically: the row may spell it `./001.PNG` on a
            // case-insensitive volume and mean this very file (D-054).
            let path = entry.path();
            let canonical = std::fs::canonicalize(&path)
                .map(without_verbatim_prefix)
                .unwrap_or(path);
            (!used.contains(&canonical)).then_some(name)
        })
        .collect();
    names.sort();

    names
        .into_iter()
        .map(|value| Problem::in_project(ProblemKind::UnlistedImage { value }))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};

    /// Every file is whatever it says it is. Lets these tests exercise the
    /// stages around the probe without needing FFmpeg or real media.
    struct Accepting;

    impl MediaCheck for Accepting {
        fn check(&self, _path: &Path, _role: Role) -> Result<Option<Measured>, String> {
            Ok(None)
        }
    }

    /// A machine with no FFmpeg on it: the probe cannot start at all.
    struct Uninstalled;

    impl MediaCheck for Uninstalled {
        fn ready(&self) -> Result<(), Remedy> {
            Err(Remedy::installable(
                "Spoonstill needs FFmpeg to turn your photos into video, and it is not \
                 installed yet.",
                "ffmpeg",
                "tried /nonexistent/ffprobe",
            ))
        }

        fn check(&self, _path: &Path, _role: Role) -> Result<Option<Measured>, String> {
            unreachable!("no file is probed when the probe cannot run")
        }
    }

    /// The opposite: a stand-in for `truncated.jpg` and `zero_byte.mp3`.
    struct Refusing(&'static str);

    impl MediaCheck for Refusing {
        fn check(&self, path: &Path, _role: Role) -> Result<Option<Measured>, String> {
            if path.to_string_lossy().contains(self.0) {
                Err("probes as 0x0 — the file is truncated".to_owned())
            } else {
                Ok(None)
            }
        }
    }

    struct Scratch(PathBuf);

    impl Scratch {
        fn new(files: &[(&str, &str)]) -> Self {
            static COUNTER: AtomicU32 = AtomicU32::new(0);
            let dir = std::env::temp_dir().join(format!(
                "spoonstill-import-{}-{}",
                std::process::id(),
                COUNTER.fetch_add(1, Ordering::Relaxed)
            ));
            std::fs::create_dir_all(&dir).expect("scratch dir");
            for (name, contents) in files {
                let path = dir.join(name);
                if let Some(parent) = path.parent() {
                    std::fs::create_dir_all(parent).expect("scratch subdir");
                }
                std::fs::write(&path, contents).expect("scratch file");
            }
            Scratch(dir)
        }

        fn load(&self) -> Project {
            super::load(&self.0, &Accepting, &Cancel::new()).expect("loads")
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn messages(problems: impl Iterator<Item = impl ToString>) -> Vec<String> {
        problems.map(|p| p.to_string()).collect()
    }

    /// The M2 shape, in miniature: one TTS scene, one supplied-audio scene,
    /// one silent scene, no problems.
    #[test]
    fn a_mixed_project_resolves_all_three_sources() {
        let scratch = Scratch::new(&[
            ("001.png", ""),
            ("001.txt", "the first line"),
            ("002.png", ""),
            ("002.mp3", ""),
            ("003.png", ""),
        ]);
        let project = scratch.load();

        assert_eq!(project.mode, Mode::Convention);
        assert_eq!(project.scenes.len(), 3);
        assert!(project.problems.is_empty(), "{:?}", project.problems);
        assert!(!project.has_errors());

        let kinds: Vec<&str> = project
            .scenes
            .iter()
            .map(|s| s.spec.source.kind())
            .collect();
        assert_eq!(kinds, vec!["tts", "file", "silent"]);

        assert!(project.scenes[0].image.is_absolute(), "paths are canonical");
        assert_eq!(project.scenes[0].audio, None, "TTS has no file yet");
        assert!(project.scenes[1].audio.is_some(), "supplied audio resolved");
        assert_eq!(project.scenes[2].audio, None);
    }

    /// D-054 through the whole pipeline: a row pointing outside the project is
    /// refused, and the message is the generic one.
    #[test]
    fn a_row_pointing_outside_the_project_is_refused() {
        let scratch = Scratch::new(&[(
            rows::DEFAULT_MANIFEST,
            "image,duration\n../../../etc/passwd,3\n",
        )]);
        let project = scratch.load();

        assert!(project.scenes.is_empty());
        let found = messages(project.errors());
        assert_eq!(found.len(), 1, "{found:?}");
        assert!(found[0].contains("outside the project folder"), "{found:?}");
    }

    #[test]
    fn a_missing_file_inside_the_project_is_named_precisely() {
        let scratch = Scratch::new(&[(rows::DEFAULT_MANIFEST, "image,duration\n001.png,3\n")]);
        let project = scratch.load();

        let found = messages(project.errors());
        assert_eq!(found.len(), 1, "{found:?}");
        assert!(found[0].contains("no such file"), "{found:?}");
        assert!(found[0].contains("001"), "with the scene id: {found:?}");
    }

    /// plan.md §M2: extensions are a hint, not evidence.
    #[test]
    fn a_file_that_is_not_what_it_claims_is_refused_by_the_probe() {
        let scratch = Scratch::new(&[("001.png", "this is not a png"), ("001.txt", "hello")]);
        let project = super::load(&scratch.0, &Refusing("001.png"), &Cancel::new()).expect("loads");

        assert!(project.scenes.is_empty());
        let found = messages(project.errors());
        assert_eq!(found.len(), 1, "{found:?}");
        assert!(found[0].contains("truncated"), "{found:?}");
    }

    /// The headline of this whole stage. One folder, four different mistakes,
    /// one run (plan.md §M2).
    #[test]
    fn problems_from_every_stage_arrive_in_one_list() {
        let scratch = Scratch::new(&[
            ("project.yaml", "aspect: 4:3\n"),
            ("001.png", ""),
            (
                rows::DEFAULT_MANIFEST,
                "image,text,duration\n\
                 001.png,hello,3\n\
                 002.png,,4\n\
                 003.png,,\n",
            ),
        ]);
        let project = scratch.load();

        let found = messages(project.errors());
        assert_eq!(found.len(), 5, "every stage, every row: {found:?}");
        // Project first, then scene by scene in render order — not stage by
        // stage, which would scatter one row's problems across the report.
        assert!(found[0].contains("aspect"), "settings: {found:?}");
        assert!(
            found[1].contains("001") && found[1].contains("exactly one"),
            "{found:?}"
        );
        assert!(
            found[2].contains("002") && found[2].contains("no such file"),
            "{found:?}"
        );
        // Row 003 has two mistakes — no source *and* no such image — and both
        // are reported. Resolution runs over every row, not only the rows that
        // passed validation, so one run finds both.
        assert!(
            found[3].contains("003") && found[3].contains("no audio source"),
            "{found:?}"
        );
        assert!(
            found[4].contains("003") && found[4].contains("no such file"),
            "{found:?}"
        );
    }

    /// D-056. The manifest is the complete list of scenes, so an image that is
    /// not in it will not be rendered — and the operator is told, because only
    /// they know whether it is a source asset or a forgotten row.
    #[test]
    fn an_image_no_manifest_row_mentions_is_a_warning() {
        let scratch = Scratch::new(&[
            ("001.png", ""),
            ("002.png", ""),
            (rows::DEFAULT_MANIFEST, "image,duration\n001.png,3\n"),
        ]);
        let project = scratch.load();

        assert_eq!(project.scenes.len(), 1);
        assert!(!project.has_errors(), "a warning does not stop the render");

        let found = messages(project.warnings());
        assert_eq!(found.len(), 1, "{found:?}");
        assert!(found[0].contains("002.png"), "{found:?}");
        assert!(found[0].contains("will not be rendered"), "{found:?}");
    }

    /// An image whose row failed validation is still *listed* — warning that
    /// it is not would be false, and would send the operator looking for a
    /// missing row that is right there.
    #[test]
    fn an_image_whose_row_failed_validation_is_not_called_unlisted() {
        let scratch = Scratch::new(&[
            ("001.png", ""),
            (
                rows::DEFAULT_MANIFEST,
                "image,text,duration\n001.png,hi,3\n",
            ),
        ]);
        let project = scratch.load();

        let warnings = messages(project.warnings());
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(project.errors().count(), 1, "only the two-source error");
    }

    /// Convention mode has no such thing as an unlisted image — every image is
    /// a scene — so the warning must not appear there.
    #[test]
    fn convention_mode_never_warns_about_unlisted_images() {
        let scratch = Scratch::new(&[("001.png", ""), ("002.png", "")]);
        let project = scratch.load();

        assert_eq!(project.scenes.len(), 2);
        assert!(project.problems.is_empty(), "{:?}", project.problems);
    }

    /// D-103. The bug this test exists for opened a folder of six good
    /// photographs as **zero scenes and six errors**, one per photograph, each
    /// saying `\`image\` "001.jpeg": ffprobe could not be executed` — while the
    /// operator's real problem was that the window, launched from Finder,
    /// never had Homebrew on its `PATH`.
    ///
    /// Two things have to be true afterwards. The scenes are still there, so
    /// the window has something to show. And the missing tool is said **once**,
    /// about the project, naming what to install.
    #[test]
    fn a_machine_with_no_ffmpeg_says_so_once_and_still_shows_the_scenes() {
        let scratch = Scratch::new(&[("001.jpeg", ""), ("002.jpeg", ""), ("003.jpeg", "")]);
        let project =
            super::load(&scratch.0, &Uninstalled, &Cancel::new()).expect("the folder still loads");

        assert_eq!(
            project.scenes.len(),
            3,
            "the photographs are not the problem"
        );

        let found = messages(project.errors());
        assert_eq!(found.len(), 1, "once, not once per photograph: {found:?}");
        assert!(found[0].contains("FFmpeg"), "{found:?}");

        // D-105: and it arrives as something the window can press, not as a
        // command line the operator is left to run. A control surface that
        // could only read `found[0]` would be back where the Voice screen was.
        let tooling = project
            .problems
            .iter()
            .find_map(|problem| match &problem.kind {
                ProblemKind::ToolingMissing { remedy } => Some(remedy),
                _ => None,
            })
            .expect("the missing tool is a ToolingMissing problem");
        assert_eq!(tooling.install.as_deref(), Some("ffmpeg"), "{tooling:?}");
        assert!(
            !tooling.need.contains("brew "),
            "a command line is not an instruction an operator can follow: {}",
            tooling.need
        );
        assert!(
            project.problems.iter().all(|p| p.scene.is_none()),
            "it is a fact about the machine, so it belongs to no scene"
        );

        // And it still stops the render: a film cannot be made without FFmpeg,
        // and D-002 says so now rather than forty minutes in.
        assert!(project.has_errors());
    }

    #[test]
    fn a_folder_that_is_not_there_is_an_error_not_an_empty_project() {
        let error = super::load(Path::new("/no/such/project"), &Accepting, &Cancel::new())
            .expect_err("no folder");
        assert!(matches!(error, ImportError::NoProject { .. }), "{error}");
    }

    #[test]
    fn an_empty_folder_reports_that_it_has_no_scenes() {
        let scratch = Scratch::new(&[]);
        let project = scratch.load();

        assert!(project.scenes.is_empty());
        let found = messages(project.errors());
        assert_eq!(found.len(), 1, "{found:?}");
        assert!(found[0].contains("no scenes"), "{found:?}");
    }

    /// An unparseable settings file is one of the only two aborts, because
    /// after it there is nothing to validate against.
    #[test]
    fn an_unparseable_settings_file_aborts_rather_than_defaulting() {
        let scratch = Scratch::new(&[("project.yaml", "apsect: 9:16\n"), ("001.png", "")]);
        let error = super::load(&scratch.0, &Accepting, &Cancel::new()).expect_err("unknown key");
        assert!(matches!(error, ImportError::Settings(_)), "{error}");
    }

    /// D-052's normal case, end to end.
    #[test]
    fn spaces_and_unicode_in_filenames_resolve() {
        let scratch = Scratch::new(&[
            ("ünïcode spaced 名前.png", ""),
            ("ünïcode spaced 名前.txt", "hello"),
        ]);
        let project = scratch.load();

        assert_eq!(project.scenes.len(), 1);
        assert_eq!(project.scenes[0].spec.id.as_str(), "ünïcode spaced 名前");
        assert!(project.problems.is_empty(), "{:?}", project.problems);
    }

    /// A row may point into a subfolder; containment allows it, and the scene
    /// id still comes from the stem.
    #[test]
    fn a_row_may_point_into_a_subfolder() {
        let scratch = Scratch::new(&[
            ("img/001.png", ""),
            ("audio/001.mp3", ""),
            (
                rows::DEFAULT_MANIFEST,
                "image,audio_file\nimg/001.png,audio/001.mp3\n",
            ),
        ]);
        let project = scratch.load();

        assert!(project.problems.is_empty(), "{:?}", project.problems);
        assert_eq!(project.scenes.len(), 1);
        assert_eq!(project.scenes[0].spec.id.as_str(), "001");
        assert!(project.scenes[0].audio.is_some());
    }

    /// Both of a scene's paths are checked, so one run reports both mistakes.
    #[test]
    fn both_of_a_scenes_files_are_reported_not_just_the_first() {
        let scratch = Scratch::new(&[(
            rows::DEFAULT_MANIFEST,
            "image,audio_file\ngone.png,gone.mp3\n",
        )]);
        let project = scratch.load();

        let found = messages(project.errors());
        assert_eq!(found.len(), 2, "{found:?}");
        assert!(found[0].contains("image"), "{found:?}");
        assert!(found[1].contains("audio_file"), "{found:?}");
    }

    /// F-04, the exact sentence that argued against itself: every size between
    /// D-126's 256 KiB ceiling and one megabyte truncated to `0 MB`.
    #[test]
    fn a_size_below_a_megabyte_is_not_reported_as_zero() {
        assert_eq!(human_size(0), "0 bytes");
        assert_eq!(human_size(999), "999 bytes");
        assert_eq!(human_size(1024), "1 KB");
        // The reported case: a 400 KB script refused for being too big.
        assert_eq!(human_size(400_000), "390 KB");
        // Just under a megabyte, which is where the old arithmetic said zero.
        assert_eq!(human_size(1024 * 1024 - 1), "1023 KB");
        assert_eq!(human_size(1024 * 1024), "1.0 MB");
        assert_eq!(human_size(191 * 1024 * 1024), "191.0 MB");
        // Nothing in the whole range below a megabyte may say "0".
        for bytes in (1..1024 * 1024).step_by(997) {
            let said = human_size(bytes);
            assert!(
                !said.starts_with("0 MB"),
                "{bytes} bytes reported as {said}"
            );
        }
    }

    /// F-03. A probe that will not read a file says so in the operator's terms
    /// first; the argv and the stderr are still there, behind it.
    #[test]
    fn an_unreadable_file_leads_with_a_sentence_not_a_traceback() {
        let exit = spoonstill_media::MediaError::Exit {
            program: "ffprobe".to_owned(),
            command: "/opt/homebrew/bin/ffprobe -i 001.mp3".to_owned(),
            code: Some(1),
            stderr: "[mp3 @ 0x0] Failed to find two consecutive MPEG audio frames.".to_owned(),
        };
        let audio = unreadable(Role::Audio, &exit);
        assert!(
            audio.starts_with("is not a recording this can read"),
            "{audio}"
        );
        assert!(
            !audio.contains("ffprobe"),
            "the sentence carries jargon: {audio}"
        );

        let image = unreadable(Role::Image, &exit);
        assert!(
            image.starts_with("is not an image this can read"),
            "{image}"
        );

        let slow = spoonstill_media::MediaError::Timeout {
            command: "ffprobe".to_owned(),
            waited: std::time::Duration::from_secs(30),
        };
        assert!(
            unreadable(Role::Audio, &slow).starts_with("took too long"),
            "a timeout is a different thing and says so"
        );
    }

    /// D-149's headline, asserted **without reading a clock**.
    ///
    /// A stand-in that refuses to answer until a second check has arrived: if
    /// the rows are probed one at a time, the first one waits for a partner
    /// that cannot come until it has finished, and the deadline expires. A
    /// wall-clock assertion would fail on a shared runner for reasons that are
    /// not defects; this one can only fail by actually being sequential.
    ///
    /// Two, not eight: `probe_jobs()` is derived from the core count and is
    /// **two on a single-core runner**, which is the smallest machine this has
    /// to hold on.
    struct NeedsCompany {
        arrived: std::sync::atomic::AtomicUsize,
        gave_up: std::sync::atomic::AtomicBool,
    }

    impl MediaCheck for NeedsCompany {
        fn check(&self, _path: &Path, _role: Role) -> Result<Option<Measured>, String> {
            self.arrived.fetch_add(1, Ordering::SeqCst);
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
            while self.arrived.load(Ordering::SeqCst) < 2 {
                if std::time::Instant::now() >= deadline {
                    self.gave_up.store(true, Ordering::SeqCst);
                    return Ok(None);
                }
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
            Ok(None)
        }
    }

    #[test]
    fn rows_are_probed_at_the_same_time_as_each_other() {
        let scratch = Scratch::new(&[
            ("001.png", ""),
            ("002.png", ""),
            ("003.png", ""),
            ("004.png", ""),
        ]);
        let media = NeedsCompany {
            arrived: std::sync::atomic::AtomicUsize::new(0),
            gave_up: std::sync::atomic::AtomicBool::new(false),
        };

        let project = super::load(&scratch.0, &media, &Cancel::new()).expect("loads");
        assert_eq!(project.scenes.len(), 4);
        assert!(
            !media.gave_up.load(Ordering::SeqCst),
            "no second probe ever started — the rows are still being checked one at a time"
        );
    }

    /// D-149's blocker, and it is **not** the one the finding named.
    ///
    /// The obvious worry about probing rows in parallel is the *problem list*
    /// coming back shuffled — but `order_by_scene` re-sorts it by draft index
    /// afterwards, and every problem this stage produces is attributed to a
    /// scene, so a shuffled merge would still print in the right order. A test
    /// asserting that would pass against the broken code, which is D-116's
    /// trap.
    ///
    /// What the merge really carries is `files`, which is **indexed by row**:
    /// `load` looks up `files[index]` to attach an image to a scene. Get that
    /// out of order and scene 3 renders scene 7's photograph, silently, with
    /// no problem reported at all. So that is what is asserted — forty rows
    /// with forty distinguishable images, ten times over.
    #[test]
    fn every_scene_keeps_its_own_photograph_when_the_rows_are_probed_at_once() {
        let mut files: Vec<(String, String)> = Vec::new();
        let mut rows = String::from("image,duration\n");
        for i in 0..40 {
            files.push((format!("{i:03}.png"), format!("image number {i}")));
            rows.push_str(&format!("{i:03}.png,3\n"));
        }
        files.push((rows::DEFAULT_MANIFEST.to_owned(), rows));

        let borrowed: Vec<(&str, &str)> = files
            .iter()
            .map(|(a, b)| (a.as_str(), b.as_str()))
            .collect();
        let scratch = Scratch::new(&borrowed);

        for run in 0..10 {
            let project = super::load(&scratch.0, &Accepting, &Cancel::new()).expect("loads");
            assert!(project.problems.is_empty(), "{:?}", project.problems);
            assert_eq!(project.scenes.len(), 40);
            for (index, scene) in project.scenes.iter().enumerate() {
                let want = format!("{index:03}");
                assert_eq!(scene.spec.id.as_str(), want, "run {run}");
                assert!(
                    scene.image.ends_with(format!("{want}.png")),
                    "run {run}: scene {want} got {}",
                    scene.image.display()
                );
            }
        }
    }

    /// A stand-in for a real probe: every image measures the size it is named
    /// for, so the F-13 arithmetic can be exercised without FFmpeg or media.
    struct Measuring(&'static [(&'static str, u32, u32)]);

    impl MediaCheck for Measuring {
        fn check(&self, path: &Path, role: Role) -> Result<Option<Measured>, String> {
            if role == Role::Audio {
                return Ok(Some(Measured::Narration(7.25)));
            }
            let name = path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            let (_, w, h) = self
                .0
                .iter()
                .find(|(n, _, _)| *n == name)
                .ok_or_else(|| format!("no size recorded for {name}"))?;
            let geometry = SourceGeometry::new(*w, *h, 1, 1).expect("a real size");
            Ok(Some(Measured::Still(geometry)))
        }
    }

    /// D-254. A shot is planned before anything is measured, and a recording
    /// has been looked at by then: a long one is not planned as a short one.
    #[test]
    fn a_recording_is_known_to_be_as_long_as_it_says() {
        let scratch = Scratch::new(&[
            ("001.png", ""),
            ("001.mp3", ""),
            ("002.png", ""),
            ("002.txt", "A line to be spoken."),
        ]);
        let sizes = [("001.png", 1920, 1080), ("002.png", 1920, 1080)];
        let sizes: &'static [(&str, u32, u32)] = Box::leak(Box::new(sizes));
        let read = |media: &dyn MediaCheck| {
            let project = super::load(&scratch.0, media, &Cancel::new()).expect("it reads");
            let of = |scene: &ResolvedScene| (scene.geometry.is_some(), scene.length);
            project.scenes.iter().map(of).collect::<Vec<_>>()
        };
        assert_eq!(read(&Measuring(sizes)), [(true, Some(7.25)), (true, None)]);
        assert_eq!(read(&SkipProbe), [(false, None), (false, None)]);
    }

    /// F-13, the headline case: the author's real corpus is 1376x768 into a
    /// 1920x1080 frame, 699 scenes of it, and this reported "no problems".
    #[test]
    fn stills_smaller_than_the_frame_are_warned_about_once_for_the_project() {
        let scratch = Scratch::new(&[("001.png", ""), ("002.png", ""), ("003.png", "")]);
        let project = super::load(
            &scratch.0,
            &Measuring(&[
                ("001.png", 1376, 768),
                ("002.png", 1376, 768),
                ("003.png", 4000, 3000),
            ]),
            &Cancel::new(),
        )
        .expect("loads");

        assert_eq!(project.scenes.len(), 3);
        assert!(!project.has_errors(), "{:?}", project.problems);
        let warnings = messages(project.warnings());
        assert_eq!(
            warnings.len(),
            1,
            "one project-level line, not one per still"
        );
        let line = &warnings[0];
        assert!(line.contains("2 of 3 stills"), "{line}");
        assert!(line.contains("1920x1080 frame"), "{line}");
        assert!(line.contains("scene 001 at 1376x768"), "{line}");
        assert!(line.contains("--short-edge 756"), "{line}");
    }

    /// The suggestion has to fit **every** still, not only the worst one, or
    /// taking it leaves a second scene enlarged and a second run to find out.
    #[test]
    fn the_suggested_size_is_decided_by_the_smallest_still() {
        let scratch = Scratch::new(&[("001.png", ""), ("002.png", "")]);
        let project = super::load(
            &scratch.0,
            &Measuring(&[("001.png", 1600, 900), ("002.png", 1376, 768)]),
            &Cancel::new(),
        )
        .expect("loads");

        let line = messages(project.warnings()).remove(0);
        // 900 would fit 001 and enlarge 002; 756 fits both.
        assert!(line.contains("--short-edge 756"), "{line}");
        assert!(line.contains("scene 002 at 1376x768"), "{line}");
    }

    /// Every still covering the frame is the ordinary case, and it says
    /// nothing at all.
    #[test]
    fn stills_bigger_than_the_frame_produce_no_warning() {
        let scratch = Scratch::new(&[("001.png", ""), ("002.png", "")]);
        let project = super::load(
            &scratch.0,
            &Measuring(&[("001.png", 1920, 1080), ("002.png", 4000, 3000)]),
            &Cancel::new(),
        )
        .expect("loads");

        assert!(project.problems.is_empty(), "{:?}", project.problems);
    }

    /// `--no-probe` measures nothing, so it may not claim anything. The
    /// absence of a measurement is not a small photograph.
    #[test]
    fn a_project_that_was_never_measured_is_never_warned_about() {
        let scratch = Scratch::new(&[("001.png", ""), ("002.png", "")]);
        let project = scratch.load();

        assert!(
            !messages(project.warnings())
                .iter()
                .any(|m| m.contains("frame")),
            "{:?}",
            project.problems
        );
    }

    /// A still too small for any legal frame says so rather than offering a
    /// size `OutputSpec` would refuse.
    #[test]
    fn a_still_no_legal_frame_fits_offers_no_size() {
        let scratch = Scratch::new(&[("001.png", "")]);
        let project = super::load(
            &scratch.0,
            &Measuring(&[("001.png", 16, 9)]),
            &Cancel::new(),
        )
        .expect("loads");

        let line = messages(project.warnings()).remove(0);
        assert!(line.contains("no output size"), "{line}");
        assert!(!line.contains("--short-edge"), "{line}");
    }

    /// A check that asks the run to stop the first time it is used.
    ///
    /// The flag is set from *inside* the pool rather than before it, which is
    /// the case that matters: a cancellation that arrives before `load` is
    /// called never reaches the probe pool at all.
    struct StopsOnFirstLook(Cancel, std::sync::atomic::AtomicUsize);

    impl MediaCheck for StopsOnFirstLook {
        fn check(&self, _path: &Path, _role: Role) -> Result<Option<Measured>, String> {
            self.1.fetch_add(1, Ordering::Relaxed);
            self.0.request();
            Ok(None)
        }
    }

    /// D-186. A project that was still being read is an error, not a short
    /// project.
    ///
    /// This is the half that would have been silent. A cancelled probe pool
    /// hands back `NotAdmitted` for every row it never started, the old code
    /// turned each of those into a default with no resolved image, and the
    /// resolution loop drops a row with no image — so `load` returned
    /// `Ok(project)` holding however many scenes happened to finish, and
    /// every caller believed it. Against that code this test fails by getting
    /// an `Ok` with fewer than 200 scenes.
    #[test]
    fn a_project_that_was_still_being_read_is_not_returned_half_done() {
        let files: Vec<(String, String)> = (1..=200)
            .map(|n| (format!("{n:03}.jpg"), "a photograph".to_owned()))
            .collect();
        let borrowed: Vec<(&str, &str)> = files
            .iter()
            .map(|(a, b)| (a.as_str(), b.as_str()))
            .collect();
        let scratch = Scratch::new(&borrowed);

        let cancel = Cancel::new();
        let check = StopsOnFirstLook(cancel.clone(), std::sync::atomic::AtomicUsize::new(0));
        let error = super::load(&scratch.0, &check, &cancel)
            .expect_err("a run stopped while the project was being read");

        assert!(
            matches!(error, ImportError::Cancelled),
            "expected a cancellation, got: {error}"
        );
        // Non-vacuous: the pool really ran, so the refusal is not coming from
        // some earlier stage finding nothing to do.
        let looked = check.1.load(Ordering::Relaxed);
        assert!(looked > 0, "the probe pool never looked at anything");
        assert!(
            looked < 200,
            "every one of the 200 rows was probed, so nothing was actually \
             stopped and this proves nothing"
        );
    }

    /// And a cancellation that lands after the last row was admitted still
    /// stops the run.
    ///
    /// Measured before this: a SIGINT in the final moments of validating 500
    /// scenes left every row `Done` and reported **the probes the signal
    /// itself had killed** as unreadable photographs — *"7 problems stop this
    /// render"*, then 7, then 6, then 6, the count being however many
    /// `ffprobe` children were in flight. A false problem list is worse than
    /// a slow one.
    #[test]
    fn a_cancellation_after_the_last_row_still_stops_the_run() {
        let scratch = Scratch::new(&[("001.jpg", "a photograph")]);
        let cancel = Cancel::new();
        // One row, so it is admitted and finished before the flag is set:
        // nothing comes back `NotAdmitted` and only the second check can
        // catch this.
        let check = StopsOnFirstLook(cancel.clone(), std::sync::atomic::AtomicUsize::new(0));
        let error = super::load(&scratch.0, &check, &cancel).expect_err("stopped");
        assert!(matches!(error, ImportError::Cancelled), "{error}");
    }

    /// The ordinary path is untouched: nobody stopped anything, so the
    /// project comes back whole.
    #[test]
    fn a_run_nobody_stopped_reads_the_whole_project() {
        let scratch = Scratch::new(&[
            ("001.jpg", "a photograph"),
            ("002.jpg", "a photograph"),
            ("003.jpg", "a photograph"),
        ]);
        let project = super::load(&scratch.0, &Accepting, &Cancel::new()).expect("loads");
        assert_eq!(project.scenes.len(), 3);
    }
}
