//! The spoonstill desktop shell — the review grid of D-051, and nothing more.
//!
//! **This window owns no business logic** (D-010). Every command below is a
//! translation: arguments in, a call into `spoonstill-app`, a serializable view
//! out. There is no filter string here, no FFmpeg argument, no duration
//! arithmetic and no cache key — if a question can be answered here rather than
//! in `spoonstill-app`, it is being answered in the wrong place, and the CLI
//! would then be able to do something the shell cannot (or the reverse, which
//! is worse).
//!
//! One stated exception: the `update_*` commands and `open_releases` act on
//! this shell's own bundle rather than on a film (D-218), and `update.rs` says
//! why that is not a question the command line could answer differently.
//!
//! ## What the frontend is allowed to do
//!
//! It passes **folders and files the operator picked** into a Rust command and
//! receives rows of already-resolved facts. It never constructs a path from
//! parts, never names a binary, and never sees an FFmpeg invocation. The
//! capability file grants three things — a file and folder dialog, opening a
//! finished file in the system player, and the core defaults — which is the
//! audit plan.md §M4 asks for, kept short enough to actually read.
//!
//! Dropped files are the one path that does not come from a dialog. They
//! arrive as an OS-level drag-drop event carrying real paths, are copied by
//! `spoonstill_app::ingest` — which refuses to overwrite anything and never
//! moves an original (D-080) — and are then read back through the same
//! `validate_project` call as any other folder.
//!
//! ## Ordering, and why the render runs where it does
//!
//! `render_project` blocks for as long as the film takes, so it runs on a
//! blocking thread and reports through an ordered [`Channel`]. The cancel flag
//! lives in managed Rust state, never in frontend state (plan.md §M4) — a
//! webview that reloads must not be able to lose track of a running render.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
#![warn(missing_docs)]

mod probe_store;
mod update;

use std::path::PathBuf;
use std::sync::Mutex;

use serde::{Deserialize, Serialize};
use spoonstill_app::film::{FilmEvent, RenderProjectOptions};
use spoonstill_app::surface::Cancel;
use spoonstill_core::diagnostics::{Diagnostics, Event};
use tauri::ipc::Channel;
use tauri::{Manager, State};
use tauri_plugin_opener::OpenerExt;

/// One scene, as the review grid shows it.
#[derive(Debug, Clone, Serialize)]
struct SceneView {
    index: usize,
    /// Where this row sits in the film counting scenes that are still waiting
    /// for a picture (D-193), from one — the number `move_scene` means.
    position: usize,
    /// The scene's own name — in convention mode, the shared file stem.
    id: String,
    /// `tts`, `file` or `silent` — D-051's source badge.
    source: String,
    /// The still, relative to the project root.
    image: String,
    /// The still's real path, for the thumbnail. The window turns this into an
    /// `asset:` URL; the directory is granted to the asset protocol when the
    /// project opens, and never before.
    image_path: String,
    /// Which picture is at that path now ([`file_version`]). A picture that is
    /// moved, swapped or replaced leaves another under the same name, and the
    /// webview goes on showing the one it already has for an address (D-257).
    image_version: String,
    /// The words to be spoken, for a `tts` scene. Empty otherwise.
    narration: String,
    /// The supplied recording's filename, for a `file` scene. Empty otherwise.
    audio: String,
    /// The declared length of a `silent` scene. `None` for everything else,
    /// because a real duration is *measured* and is not known until the render
    /// resolves the narration (D-021) — a number here would be a guess.
    seconds: Option<f64>,
    /// The voice this scene would be spoken in, for a `tts` scene.
    voice: String,
    /// What this scene would put on screen if subtitles are on (D-106).
    ///
    /// Empty for a scene with no words — a supplied recording with no `.txt`
    /// beside it and no `caption` column. The Subtitles screen counts these,
    /// because "subtitles are on and four of my nine scenes have none" is a
    /// fact an operator should meet before the render rather than after it.
    caption: String,
    /// Whether this scene can render. Kept as a field rather than assumed,
    /// because a provider that is not installed is still a row the grid must
    /// be able to mark.
    renderable: bool,
}

/// Something that is different when the file at a path is a different one.
///
/// Its length and the moment it was written, which a rename takes with it; and
/// on a Mac the file's own number, for two of one size made in one instant.
fn file_version(path: &std::path::Path) -> String {
    let Ok(about) = std::fs::metadata(path) else {
        return String::new();
    };
    let written = about
        .modified()
        .ok()
        .and_then(|at| at.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |since| since.as_nanos());
    #[cfg(unix)]
    let number = std::os::unix::fs::MetadataExt::ino(&about);
    #[cfg(not(unix))]
    let number = 0;
    format!("{:x}-{written:x}-{number:x}", about.len())
}

/// A scene that has words but no picture yet (D-193).
///
/// Its own type rather than a [`SceneView`] with an empty image, because
/// `SceneView::index` is the render's own index — the live progress panel
/// finds its row by it — and a scene that cannot render has no such index.
#[derive(Debug, Clone, Serialize)]
struct WaitingView {
    id: String,
    /// Where it sits in the film, from one, counting every scene.
    position: usize,
    /// Its words, when it has a `.txt`.
    narration: String,
    /// Its recording's file name, when it has one.
    audio: String,
}

/// What writing one `.txt` can change about the row that holds it (D-182).
///
/// Deliberately **not** a whole [`SceneView`]. `index`, `image`, `image_path`
/// and `audio` cannot move when a text file is written, and returning them
/// from a probe-free read would be returning fields that can disagree with
/// the grid: a scene whose photograph is broken is dropped by a probing read
/// and kept by a probe-free one, so the two disagree about `index` — while
/// agreeing about every field here, all of which come from the scene's own
/// spec.
///
/// The fields that *can* move are all five of them. A `.txt` written beside a
/// supplied recording is that scene's **caption**, not its narration (D-106),
/// so the badge stays `file` and `caption` changes; a `.txt` written beside a
/// photograph with neither makes a silent scene spoken, which moves `source`,
/// `narration`, `voice` and takes away the declared `seconds`; and emptying
/// one puts all of that back.
#[derive(Debug, Clone, Serialize)]
struct EditedScene {
    source: String,
    narration: String,
    voice: String,
    seconds: Option<f64>,
    caption: String,
}

/// One problem, exactly as `still validate` would print it — plus, when the
/// window can do something about it, the thing to press (D-105).
#[derive(Debug, Clone, Serialize)]
struct ProblemView {
    severity: String,
    scene: Option<String>,
    /// What an operator reads. For an installable problem this is the plain
    /// sentence alone: the paths and exit codes are in `detail`, which is
    /// behind a disclosure and in the bundle.
    message: String,
    /// The tool id to hand to `install_tool`, when this is a problem the
    /// window can fix by pressing something. `None` for every problem that is
    /// about the operator's own files, which is nearly all of them.
    install: Option<String>,
    /// The technical half, when there is one. Empty otherwise.
    detail: String,
}

/// A project, as far as it can be known without rendering anything.
#[derive(Debug, Clone, Serialize)]
struct ProjectView {
    root: String,
    name: String,
    mode: String,
    /// True when scenes come from the folder itself rather than a CSV. Only
    /// then can the window write a scene's narration: in manifest mode the
    /// operator's CSV is the source of truth and we do not edit it for them.
    convention: bool,
    output: String,
    /// The folder the film will actually be written into, absolute. The window
    /// shows this rather than making the operator work it out from `output`
    /// and the project root — and it never joins the two itself (D-052).
    output_dir: String,
    /// The film's own file name.
    output_name: String,
    /// The two of them, joined by Rust.
    output_path: String,
    geometry: String,
    /// The project's own aspect, as `16:9` — the shape chooser opens on it,
    /// and the scenes grid draws its thumbnails in it.
    ///
    /// Sent rather than derived from `geometry`: the grid used to decide
    /// "portrait" by testing whether that string started with `1080x1920`,
    /// which is one size of one aspect, so a 4K Short showed landscape
    /// thumbnails (D-143).
    aspect: String,
    /// The project's own short edge, which the size chooser opens on.
    short_edge: u32,
    /// The largest short edge at which every still shows at its own detail,
    /// when the stills are smaller than the frame (D-188) — offered in the size
    /// chooser, because the warning that names it is read here too (D-220).
    native_short_edge: Option<u32>,
    /// Whether `project.yaml` asks for burned-in subtitles (D-106).
    subtitles: bool,
    /// Which theme it names, resolved to a real one.
    subtitle_theme: String,
    /// Which edge they sit against.
    subtitle_placement: String,
    /// Whether `project.yaml` asks for a `.srt` beside the film (D-214).
    subtitle_file: bool,
    /// Which camera it names (D-220, D-259): `classic`, `recap` or `story`.
    camera: String,
    /// What it says its pictures are (D-255): `auto`, `landscape`, `manhwa` or
    /// `manga`.
    artwork: String,
    /// What it makes of a picture that is not its shape (D-240): `blur` or
    /// `crop`.
    fit: String,
    scenes: Vec<SceneView>,
    /// Scenes waiting for a picture, in film order (D-193).
    waiting: Vec<WaitingView>,
    problems: Vec<ProblemView>,
    has_errors: bool,
    /// Whether this folder is genuinely empty — no scenes, and nothing wrong
    /// with it beyond having none yet.
    ///
    /// The window's "Choose photos…" screen is for exactly that folder, and
    /// **only** that folder. Deciding it from `scenes.is_empty()` alone was
    /// D-103's second half: a project whose every image failed its probe also
    /// has no scenes, so the window offered to add photos to a folder that was
    /// already full of them and threw away the problem list that said why. The
    /// answer is computed here rather than in the webview because "is this
    /// project empty" is a fact about the project (D-010).
    empty: bool,
    /// The default voice a spoken scene gets, from `project.yaml`.
    voice: String,
    /// The default provider.
    provider: String,
    /// Numbered lines or recordings in the project's own folders that would
    /// fill scenes that have none (D-226): offered, never added unasked.
    found: Vec<FoundView>,
}

/// One folder of [`ProjectView::found`].
#[derive(Debug, Clone, Serialize)]
struct FoundView {
    /// The folder's own name, for the sentence.
    folder: String,
    /// `text` or `audio`.
    kind: &'static str,
    /// The files, for `add_media`.
    files: Vec<String>,
    /// How many scenes have nothing of this kind and could take one.
    open: usize,
}

/// One project the operator has opened before, as the home screen lists it.
#[derive(Debug, Clone, Serialize)]
struct RecentView {
    path: String,
    /// The same path with the home directory written `~`, which is how a
    /// person reads it. Shortened **here**: it is a path operation, and the
    /// window is not allowed to take one apart (D-052).
    pretty: String,
    name: String,
    /// Seconds since the epoch. Formatted in the window, because "2 minutes
    /// ago" is a presentation decision and this is a translation layer.
    at: u64,
    /// Whether the folder is still there. A project that has been moved or
    /// deleted is **shown and marked**, not silently dropped — vanishing from
    /// the list is how an operator concludes the program lost their work.
    exists: bool,
}

/// The stored form. Kept in the OS's config directory rather than in a project,
/// because "which projects has this person opened" is not a fact about any one
/// of them (D-013 puts *machine state for a project* under `.spoonstill/`; this
/// is machine state for the operator).
#[derive(Debug, Clone, Serialize, Deserialize)]
struct RecentProject {
    path: String,
    name: String,
    at: u64,
}

/// Where the window remembers the operator's projects.
const RECENT_FILE: &str = "recent-projects.json";

/// The file the window used to keep its machine settings in, under Tauri's
/// `app_config_dir()` — `com.spoonstill.desktop/`, which the CLI has never
/// been able to see. Kept only to read a setting made by a build before D-168
/// and carry it across; nothing writes it any more.
const LEGACY_SETTINGS_FILE: &str = "app-settings.json";

/// The machine's answers, and anything wrong with the file they came from.
///
/// Two fields because they go to two places: the settings fill the Voice
/// chooser, and the problem is drawn by `drawFix` — the same component every
/// other screen already uses for a `Remedy` (D-105, D-171).
#[derive(serde::Serialize)]
struct AppSettingsView {
    settings: spoonstill_app::machine::Machine,
    /// [`None`] when the file read cleanly or does not exist yet. A first run
    /// has no settings and that is not a problem to show anybody.
    problem: Option<SettingsProblem>,
}

/// A damaged settings file, in the shape `drawFix` draws.
///
/// `ready: false` always — this is only ever constructed when something is
/// wrong — and `install: None`, because there is no package manager answer to
/// a file the operator hand-edited.
#[derive(serde::Serialize)]
struct SettingsProblem {
    ready: bool,
    need: String,
    install: Option<String>,
    detail: String,
}

/// Read the machine's answers, adopting a pre-D-168 file once if there is one.
///
/// The migration is a **read**, not a copy-and-delete: the old file is left
/// where it is, so a machine that runs an older build again still finds its
/// setting. It costs one stat on a path that normally does not exist.
#[tauri::command]
fn app_settings(app: tauri::AppHandle) -> AppSettingsView {
    let loaded = spoonstill_app::machine::read();
    let problem = loaded.problem.map(|remedy| SettingsProblem {
        ready: false,
        need: remedy.need,
        install: None,
        detail: remedy.detail,
    });
    let view = |settings| AppSettingsView {
        settings,
        problem: None,
    };

    let current = loaded.settings;
    if current != spoonstill_app::machine::Machine::default() || problem.is_some() {
        // A damaged file is never quietly replaced by the pre-D-168 migration
        // below: that would adopt an old setting over one the operator may
        // still be able to repair by hand.
        return AppSettingsView {
            settings: current,
            problem,
        };
    }
    let Some(legacy) = app
        .path()
        .app_config_dir()
        .ok()
        .map(|dir| dir.join(LEGACY_SETTINGS_FILE))
    else {
        return view(current);
    };
    let Some(adopted) = std::fs::read_to_string(legacy)
        .ok()
        .and_then(|text| serde_json::from_str::<spoonstill_app::machine::Machine>(&text).ok())
    else {
        return view(current);
    };
    if adopted == spoonstill_app::machine::Machine::default() {
        return view(current);
    }
    // Best effort: a machine whose config directory cannot be written still
    // gets the setting for this session, which is better than losing it.
    let _ = spoonstill_app::machine::save(&adopted);
    view(adopted)
}

/// Set how Import chapter cuts by default (D-194).
#[tauri::command]
fn set_chapter_cut(by: Option<String>) -> Result<spoonstill_app::machine::Machine, String> {
    journalled(
        "set_chapter_cut",
        None,
        spoonstill_app::machine::set_chapter_cut(by.as_deref()),
    )
}

/// The graphics card, as Settings shows it (D-199).
#[derive(Debug, Clone, Serialize)]
struct GraphicsView {
    /// Whether renders are set to use the card when there is one.
    on: bool,
    /// What the next render will actually encode with, worded for a person.
    using: String,
    /// Every card this machine proved it can encode with, by vendor.
    usable: Vec<String>,
}

/// Which graphics card this machine can encode with, and whether renders use it.
///
/// Detection encodes a test frame per candidate (D-159), so it runs off the
/// window's thread and once per process.
#[tauri::command]
async fn graphics_status() -> Result<GraphicsView, String> {
    journalled(
        "graphics_status",
        None,
        tauri::async_runtime::spawn_blocking(graphics_view)
            .await
            .map_err(|e| format!("the check failed: {e}")),
    )
}

fn graphics_view() -> GraphicsView {
    let using = spoonstill_app::tooling::default_encoder();
    GraphicsView {
        on: spoonstill_app::machine::load().uses_graphics(),
        using: spoonstill_app::tooling::encoder_label(&using),
        usable: spoonstill_app::tooling::best_graphics()
            .iter()
            .map(spoonstill_app::tooling::encoder_label)
            .collect(),
    }
}

/// Use the graphics card for renders, or stop using it (D-199).
#[tauri::command]
async fn set_use_graphics(on: bool) -> Result<GraphicsView, String> {
    journalled(
        "set_use_graphics",
        None,
        match spoonstill_app::machine::set_use_graphics(on) {
            Ok(_) => tauri::async_runtime::spawn_blocking(graphics_view)
                .await
                .map_err(|e| format!("the check failed: {e}")),
            Err(e) => Err(e),
        },
    )
}

/// Set the fallback voice, or clear it by passing nothing.
#[tauri::command]
fn set_default_voice(voice: Option<String>) -> Result<spoonstill_app::machine::Machine, String> {
    journalled(
        "set_default_voice",
        None,
        spoonstill_app::machine::set_default_voice(voice.as_deref()),
    )
}

/// The voice the next render will use, and who chose it (D-166).
///
/// The rule itself is `spoonstill_app::voice`, shared with the command line
/// (D-168) — the window used to own it, which is how the machine's fallback
/// came to be a thing only the window could honour.
#[tauri::command]
fn voice_choice(
    chosen: Option<String>,
    project_voice: String,
    provider_default: String,
) -> spoonstill_app::voice::VoiceChoice {
    spoonstill_app::voice::for_run(chosen.as_deref(), &project_voice, &provider_default)
}

/// Write down what a window command did (D-148).
///
/// **The window recorded nothing at all** — this file held no `record` call,
/// so `runs.csv` covered renders started from the terminal and nothing an
/// operator did in the app. The failure the author actually reported (D-141: a
/// Voice screen full of Python, from a Mac that had lost its route to the
/// service) left no trace in the one file D-093 says to open when the question
/// is "what went wrong just now".
///
/// One row per command, carrying its outcome. Not the CLI's invoked/finished
/// **pair**: a terminal command can run for an hour and be killed, and the
/// `invoked` row is what says so afterwards, whereas a window command that
/// never returns leaves an operator looking at a spinner they will describe in
/// words. The row that was missing here is the failure.
///
/// Silent on failure, by design (D-093): a window command must never fail
/// because a log could not be written.
fn journalled<T, E: std::fmt::Display>(
    scope: &'static str,
    root: Option<&std::path::Path>,
    outcome: Result<T, E>,
) -> Result<T, E> {
    let journal = spoonstill_app::Journal::for_surface(root);
    match &outcome {
        Ok(_) => journal.record(&Event::info(scope, "window command finished")),
        Err(detail) => journal.record(
            &Event::error(scope, "window command failed").with("detail", detail.to_string()),
        ),
    }
    outcome
}

/// [`journalled`], with what the command did written down too (D-194).
///
/// For the commands an operator repeats hundreds of times in a session —
/// putting pictures on scenes, moving them, importing a chapter — "command
/// finished" says that something happened and not what. The sentence the
/// window shows is recorded as the row's `detail`, so the log can answer how
/// the window is actually used: how many pictures at a time, how often one is
/// replaced or undone, how long between drops. It holds scene numbers and
/// counts; it never holds the words of a narration.
fn journalled_said(
    scope: &'static str,
    root: Option<&std::path::Path>,
    outcome: Result<String, String>,
) -> Result<String, String> {
    let journal = spoonstill_app::Journal::for_surface(root);
    match &outcome {
        Ok(said) => journal
            .record(&Event::info(scope, "window command finished").with("detail", said.clone())),
        Err(detail) => journal
            .record(&Event::error(scope, "window command failed").with("detail", detail.clone())),
    }
    outcome
}

/// What the operator did on a screen that never reaches Rust otherwise
/// (D-194): splitting or joining a cut, a drop that was refused, a drag let go
/// on nothing, a Cmd+Z. One row each, in the same `runs.csv`, under the scope
/// `usage` — so how the window is used can be read back alongside what it did.
///
/// The page sends counts and scene numbers only; anything longer than a short
/// line is cut here as well, so a narration can never be written to the log by
/// a careless caller.
#[tauri::command]
fn usage(event: String, detail: Option<String>) {
    let clip = |text: String| text.chars().take(160).collect::<String>();
    let journal = spoonstill_app::Journal::for_surface(None);
    let mut row = Event::info("usage", clip(event));
    if let Some(detail) = detail {
        row = row.with("detail", clip(detail));
    }
    journal.record(&row);
}

/// Install whichever tool the window was asked about, and say what was run.
///
/// The window used to print `pip install edge-tts` and leave the operator to
/// find a terminal, which is the program declining to do the thing it just
/// asked for (D-092). D-105 finished that thought: **every** tool a
/// [`spoonstill_core::Remedy`] marks installable is installable from wherever
/// the problem was shown, and that now includes FFmpeg, which every render
/// needs and which until now offered a string and no button.
///
/// One entry point rather than one per tool, because the caller is a webview
/// echoing back a `install` field it was handed — it should not have to know
/// which subsystem owns which program, and adding a third tool should not add
/// a third command.
#[tauri::command]
async fn install_tool(tool: String) -> Result<String, String> {
    journalled("install_tool", None, install_tool_inner(tool).await)
}

async fn install_tool_inner(tool: String) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || {
        // D-010: the shell asks spoonstill-app and stops there. Which
        // subsystem owns which binary is `tooling`'s business, not a
        // webview's.
        spoonstill_app::tooling::install(&tool).map_err(|remedy| remedy.to_string())
    })
    .await
    .map_err(|e| format!("the install thread failed: {e}"))?
}

/// Whether FFmpeg is on this machine, asked the same way the voice service is.
///
/// This exists so the Render screen can refuse *before* the operator presses
/// Render, rather than after — D-089's rule that a disabled control explains
/// itself where it is, applied to the one dependency that every single render
/// needs. Without it, a machine with no FFmpeg answers "Render" with a wall of
/// per-file probe failures, which is D-103's original report.
#[tauri::command]
async fn ffmpeg_status() -> Result<ProviderStatus, String> {
    journalled("ffmpeg_status", None, ffmpeg_status_inner().await)
}

async fn ffmpeg_status_inner() -> Result<ProviderStatus, String> {
    tauri::async_runtime::spawn_blocking(|| status_of(spoonstill_app::tooling::ffmpeg()))
        .await
        .map_err(|e| format!("the check failed: {e}"))
}

/// How many to keep. Long enough to cover a working period, short enough that
/// the home screen stays a list rather than an archive.
const RECENT_LIMIT: usize = 30;

fn recent_file(app: &tauri::AppHandle) -> Option<PathBuf> {
    let dir = app.path().app_config_dir().ok()?;
    std::fs::create_dir_all(&dir).ok()?;
    Some(dir.join(RECENT_FILE))
}

fn read_recent(app: &tauri::AppHandle) -> Vec<RecentProject> {
    // Every failure here is "there is no list yet", which is a normal state on
    // a first run and never worth an error in front of the operator.
    recent_file(app)
        .and_then(|path| std::fs::read_to_string(path).ok())
        .and_then(|text| serde_json::from_str::<Vec<RecentProject>>(&text).ok())
        .unwrap_or_default()
}

fn write_recent(app: &tauri::AppHandle, list: &[RecentProject]) {
    // Written beside and renamed over, never truncated in place (D-171).
    // Losing this list costs no data — the folders are all still on disk — so
    // a failure here stays silent, as `read_recent` says. What it must not do
    // is leave a half-written file where a whole one was: the home screen is
    // the operator's list of projects, and an empty one reads as "spoonstill
    // forgot everything I have ever opened".
    //
    // `spoonstill_app` owns the writer because D-010 stops the window reaching
    // `spoonstill-media`, where the rename lives. One implementation, and the
    // file stays where D-086 put it.
    if let (Some(path), Ok(text)) = (recent_file(app), serde_json::to_string_pretty(list)) {
        let _ = spoonstill_app::machine::replace_file(&path, &text);
    }
}

fn seconds_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// Record that a project was opened. Called from `validate_project` rather than
/// exposed as its own command: there is then no way to open a project without
/// it appearing on the home screen, which is the whole promise of that screen.
fn remember(app: &tauri::AppHandle, root: &std::path::Path) {
    let path = root.display().to_string();
    let mut list = read_recent(app);
    list.retain(|entry| entry.path != path);
    list.insert(
        0,
        RecentProject {
            name: root
                .file_name()
                .map_or_else(|| path.clone(), |n| n.to_string_lossy().into_owned()),
            path,
            at: seconds_now(),
        },
    );
    list.truncate(RECENT_LIMIT);
    write_recent(app, &list);
}

fn views_of(app: &tauri::AppHandle, list: Vec<RecentProject>) -> Vec<RecentView> {
    let home = app
        .path()
        .home_dir()
        .ok()
        .map(|home| home.display().to_string())
        .filter(|home| !home.is_empty());

    list.into_iter()
        .map(|entry| RecentView {
            exists: std::path::Path::new(&entry.path).is_dir(),
            pretty: match &home {
                Some(home) if entry.path.starts_with(home.as_str()) => {
                    format!("~{}", &entry.path[home.len()..])
                }
                _ => entry.path.clone(),
            },
            path: entry.path,
            name: entry.name,
            at: entry.at,
        })
        .collect()
}

/// Every project this operator has opened, newest first — the home screen.
#[tauri::command]
fn recent_projects(app: tauri::AppHandle) -> Vec<RecentView> {
    let list = read_recent(&app);
    views_of(&app, list)
}

/// Take one off the home screen. The folder is untouched; this is the list
/// forgetting a project, never the program deleting one.
#[tauri::command]
fn forget_project(app: tauri::AppHandle, path: String) -> Vec<RecentView> {
    let mut list = read_recent(&app);
    list.retain(|entry| entry.path != path);
    write_recent(&app, &list);
    views_of(&app, list)
}

/// One tool report, as the window receives it.
///
/// The same shape for FFmpeg and for a voice service, because the window draws
/// them identically: a sentence, a button when there is one, and the technical
/// half folded away (D-105).
fn status_of(tool: spoonstill_app::tooling::ToolReport) -> ProviderStatus {
    let remedy = tool
        .remedy
        .unwrap_or_else(|| spoonstill_core::Remedy::manual("", ""));
    ProviderStatus {
        id: tool.id,
        ready: tool.ready,
        need: remedy.need,
        install: remedy.install,
        detail: remedy.detail,
        default_voice: String::new(),
    }
}

/// Whether a voice service can be reached, and what to do if not.
///
/// Three fields rather than one sentence, because the window has a button and
/// a terminal does not (D-105). The screenshot that prompted this showed
/// `need`, `install` and `detail` mashed into one line of grey text above an
/// empty list — the operator was told to open a terminal by a program that
/// could have done it for them.
#[derive(Debug, Clone, Serialize)]
struct ProviderStatus {
    id: String,
    ready: bool,
    /// The plain sentence. Empty when ready.
    need: String,
    /// The tool id for `install_tool`, when the window can fetch it. `None`
    /// means there is genuinely nothing to press and `need` carries the whole
    /// answer.
    install: Option<String>,
    /// The technical half — the path tried, the exit status. Behind a
    /// disclosure, and in the diagnostics bundle.
    detail: String,
    /// What this provider speaks when a project names no voice. `project.yaml`
    /// says the word `default`; the window has to be able to say whose voice
    /// that actually is.
    default_voice: String,
}

/// What a drop of files did, in the shape the window reports it.
#[derive(Debug, Clone, Serialize)]
struct IngestView {
    /// `001.jpg  <-  IMG_2931.jpg  +  Voice 014.m4a`, one row per scene.
    rows: Vec<IngestRow>,
    /// Files that were not media.
    skipped: Vec<String>,
    /// The one-line summary.
    summary: String,
    /// Recordings and scripts with no photo to pair with, in the drop or
    /// among the scenes already in the project (D-217).
    orphans: usize,
    /// Scenes this drop left waiting for a picture (D-236).
    waiting: usize,
    /// Pictures whose own scene has another one, so they were not added
    /// (D-257). What the window offers to replace.
    held: Vec<HeldPicture>,
    /// Whether it put anything in the project, which is whether there is
    /// something to undo.
    changed: bool,
}

/// A picture, and the scene its number names. Goes to the page and comes back.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct HeldPicture {
    path: String,
    scene: String,
}

/// One photo, and what came in with it.
#[derive(Debug, Clone, Serialize)]
struct IngestRow {
    name: String,
    from: String,
    with: String,
}

/// One voice the operator can choose.
#[derive(Debug, Clone, Serialize)]
struct VoiceView {
    id: String,
    locale: String,
    gender: String,
    note: String,
}

/// A provider's catalogue as the Voice screen draws it (D-213).
#[derive(Debug, Clone, Serialize)]
struct CatalogueView {
    voices: Vec<VoiceView>,
    /// Why this is the list saved last time rather than a fresh one; absent
    /// when the provider answered just now.
    remembered: Option<String>,
}

/// The finished film.
#[derive(Debug, Clone, Serialize)]
struct FilmView {
    path: String,
    duration: f64,
    scenes: usize,
    frames: u64,
    reused_audio: usize,
    reused_segments: usize,
    /// The subtitle file saved beside the film, and how many lines it holds —
    /// `None` when none was asked for, or the film has no words (D-214).
    subtitle_file: Option<String>,
    subtitle_lines: usize,
}

/// Progress, in the shape the grid consumes.
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
enum ProgressView {
    Planned {
        scenes: usize,
        jobs: usize,
        audio_jobs: usize,
        /// Estimated memory for one worker at this geometry, already worded
        /// for a person (D-144).
        per_worker: String,
        /// Whether memory rather than the core count chose `jobs`.
        limited_by_memory: bool,
        /// What encodes the video, worded for a person (D-199).
        encoder: String,
    },
    /// The number of scenes drawn at once changed (D-243).
    Workers {
        jobs: usize,
    },
    /// This run plans to use more memory than the machine should give it.
    MemoryPressure {
        jobs: usize,
        needed: String,
        budget: String,
        fits: usize,
    },
    /// Something validation found that does not stop the render (F-13).
    Warned {
        detail: String,
    },
    /// Uncached pictures are being read for camera or 3D depth before encoding.
    Preparing {
        what: String,
        done: usize,
        total: usize,
    },
    /// Waiting on the voice service for this many seconds, or no longer
    /// waiting (D-213).
    VoiceWaiting {
        seconds: Option<u64>,
    },
    Audio {
        index: usize,
        id: String,
        source: String,
        duration: f64,
        reused: bool,
    },
    Segment {
        index: usize,
        id: String,
        frames: u32,
        duration: f64,
        reused: bool,
    },
    /// A line the voice service faltered on, asked for again after the
    /// other scenes (D-231), or a picture that was not drawn, drawn again
    /// after them (D-254). Not a failure yet.
    Retrying {
        index: usize,
        id: String,
        detail: String,
        drawing: bool,
    },
    Failed {
        index: usize,
        id: String,
        detail: String,
    },
    Joining {
        segments: usize,
    },
}

/// The one piece of state the shell owns: whether a render is running, and how
/// to stop it. In Rust, not in the webview (plan.md §M4).
#[derive(Default)]
struct Active(Mutex<Option<Cancel>>);

/// Holds the window's one render slot for as long as the render runs (D-115).
///
/// The slot is what makes `cancel_render` able to reach a running render and
/// what stops a second one starting. Releasing it was a statement placed after
/// `handle.await?` — so an `Err` from the join, which is what a **panic** in
/// the render thread produces, returned past it and left the slot claimed
/// forever. The window then refused every later render with "a render is
/// already running in this window", and only restarting the app cleared it.
///
/// A guard cannot be skipped by an early return, and runs while a panic
/// unwinds.
struct ActiveRender<'a>(&'a Active);

impl<'a> ActiveRender<'a> {
    fn claim(active: &'a Active, cancel: Cancel) -> Result<Self, String> {
        let mut slot = active
            .0
            .lock()
            .map_err(|_| "the render state is poisoned")?;
        if slot.is_some() {
            return Err("a render is already running in this window".to_owned());
        }
        *slot = Some(cancel);
        drop(slot);
        Ok(ActiveRender(active))
    }
}

impl Drop for ActiveRender<'_> {
    fn drop(&mut self) {
        // A poisoned mutex is recovered from rather than propagated: leaving
        // the slot claimed is the failure this type exists to prevent, and
        // there is no invariant in an `Option<Cancel>` a panic could break.
        let mut slot = self
            .0
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        *slot = None;
    }
}

/// The project this window is open on, and a refusal if the page named another
/// one (D-127).
///
/// `open_film` and `reveal_project` take no path at all, for a reason written
/// down beside `Session`: the frontend must never hand a path to a command that
/// acts on it. The commands that *write* — remove a scene, move one, edit a
/// narration, copy media in — were taking `root: String` straight from the
/// webview, so the rule was applied to the two that open a file and not to the
/// four that rearrange the operator's folder.
///
/// The supplied value is still compared rather than ignored, so a page that has
/// drifted onto a stale project is told so instead of silently rearranging the
/// one that happens to be open.
fn project_root(session: &Session, claimed: &str) -> Result<PathBuf, String> {
    let open = session
        .root
        .lock()
        .map_err(|_| "the window's project state is poisoned")?
        .clone()
        .ok_or("no project is open in this window")?;

    let same = std::fs::canonicalize(&open)
        .ok()
        .zip(std::fs::canonicalize(claimed).ok())
        .is_some_and(|(a, b)| a == b)
        || open.as_path() == std::path::Path::new(claimed);

    if !same {
        return Err("that is not the project this window has open".to_owned());
    }
    // D-210: on 2026-10-22 a project was renamed in Finder while the window had
    // it open, and the next drop said "…/ch 1-50 is not a folder" twice — true,
    // and no help, because it reads as a fault in what was dropped. Say what
    // happened and the one way out.
    if !open.is_dir() {
        return Err(moved_away(&open));
    }
    Ok(open)
}

/// The sentence for a project folder that is no longer where the window
/// opened it (D-210).
fn moved_away(open: &std::path::Path) -> String {
    format!(
        "{} is no longer there — it was moved, renamed or deleted after this \
         window opened it. Nothing was changed. Go back to Home and open the \
         project from where it is now.",
        open.display()
    )
}

/// What the window is looking at, remembered on the Rust side.
///
/// Two things live here for one reason: **the frontend must never hand a path
/// to a command that opens something.** `open_film` and `reveal_project` take
/// no arguments at all, so there is no path for a compromised page to
/// substitute, and the shell needs no filesystem scope in its capability file.
#[derive(Default)]
struct Session {
    root: Mutex<Option<PathBuf>>,
    film: Mutex<Option<PathBuf>>,
    /// What the probe said about each file, while the file is unchanged
    /// (D-194). See [`RememberedProbe`].
    probes: Mutex<ProbeMemo>,
    /// Whether the answers kept on disk have been read into `probes` (D-233).
    restored: std::sync::OnceLock<()>,
    /// One read of a project at a time (D-233). A second read of the same
    /// folder waits for the first and then answers from `probes`, instead of
    /// probing every file alongside it.
    read_turn: Mutex<()>,
    /// The folder being read and how to stop it, so opening another folder
    /// ends a read nobody is waiting for any more (D-233).
    reading: Mutex<Option<(PathBuf, Cancel)>>,
    /// The changes made in this window that Undo takes back, newest last:
    /// pictures (D-194), removals (D-213) and imports (D-236). Kept with the project they were made in, so an undo can never
    /// reach into a project the window has since navigated away from.
    undo: Mutex<(Option<PathBuf>, Vec<spoonstill_app::picture::Change>)>,
}

/// How many picture changes Undo can walk back through.
const UNDO_DEPTH: usize = 50;

fn remember_change(
    session: &Session,
    root: &std::path::Path,
    change: spoonstill_app::picture::Change,
) {
    if let Ok(mut slot) = session.undo.lock() {
        if slot.0.as_deref() != Some(root) {
            *slot = (Some(root.to_path_buf()), Vec::new());
        }
        slot.1.push(change);
        if slot.1.len() > UNDO_DEPTH {
            slot.1.remove(0);
        }
    }
}

type ProbeMemo = probe_store::Memo;

impl Session {
    /// Read the answers kept from earlier sessions into the memo, once.
    fn restore_probes(&self) {
        self.restored.get_or_init(|| {
            let Some(file) = probe_store::path() else {
                return;
            };
            let stored = probe_store::read(&file);
            if let Ok(mut memo) = self.probes.lock() {
                for (key, answer) in stored {
                    memo.entry(key).or_insert(answer);
                }
            }
        });
    }

    /// Wait for this read's turn, after stopping a read of another folder.
    ///
    /// Opening another folder stops a read of the last one: nobody is waiting
    /// for it, and it would hold the turn (D-233). A second read of the *same*
    /// folder is not stopped — it is what a window coming back to the front
    /// asks for — it waits, and then costs nothing, because every file it
    /// would probe was just probed. Ten clicks on a slow folder are one read
    /// and nine answers from memory, not ten reads fighting over one disk.
    fn take_read_turn(&self, root: &std::path::Path) -> (Cancel, std::sync::MutexGuard<'_, ()>) {
        let cancel = Cancel::new();
        let earlier = self
            .reading
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .replace((root.to_path_buf(), cancel.clone()));
        if let Some((folder, stop)) = earlier
            && folder != root
        {
            stop.request();
        }
        let turn = self
            .read_turn
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        (cancel, turn)
    }

    /// Keep the memo for the next session, if this read learned anything.
    fn keep_probes(&self, known_before: usize, root: &std::path::Path) {
        let snapshot = match self.probes.lock() {
            Ok(memo) if memo.len() != known_before => memo.clone(),
            _ => return,
        };
        if let Some(file) = probe_store::path() {
            let _ = probe_store::write(&file, &snapshot, root);
        }
    }
}

/// The real probe, remembering every answer it gave about a file that has not
/// changed since (D-194).
///
/// Putting a picture on a scene re-reads the project, and reading probes
/// every picture: measured at **1.49 s for 580 scenes** on the author's
/// machine — after every single drop, in a task that is a drop every few
/// seconds for an hour. With this, a re-read probes only what changed.
///
/// Only a usable answer is remembered. A failure may be a timeout on a slow
/// volume (D-179) that the next look would not repeat, and remembering it
/// would keep a good picture marked broken. Re-check forgets everything.
struct RememberedProbe<'a> {
    inner: spoonstill_app::ProbeCheck,
    memo: &'a Mutex<ProbeMemo>,
}

impl spoonstill_app::MediaCheck for RememberedProbe<'_> {
    fn check(
        &self,
        path: &std::path::Path,
        role: spoonstill_app::Role,
    ) -> Result<Option<spoonstill_app::Measured>, String> {
        use spoonstill_app::Measured::Still;
        let meta = std::fs::metadata(path).ok();
        let key = (
            path.to_path_buf(),
            role == spoonstill_app::Role::Image,
            meta.as_ref().map_or(0, std::fs::Metadata::len),
            meta.and_then(|m| m.modified().ok()),
        );
        if let Some(known) = self.memo.lock().ok().and_then(|m| m.get(&key).copied()) {
            return Ok(known.map(Still));
        }
        let answer = self.inner.check(path, role)?;
        // A recording's length is not kept: only a render plans by it, and a
        // render asks the probe itself.
        let size = match answer {
            Some(Still(size)) => Some(size),
            _ => None,
        };
        if let Ok(mut memo) = self.memo.lock() {
            memo.insert(key, size);
        }
        Ok(answer)
    }

    fn ready(&self) -> Result<(), spoonstill_core::Remedy> {
        self.inner.ready()
    }
}

/// Read a folder and report everything true about it — the same call
/// `still validate` makes.
#[tauri::command]
async fn validate_project(
    path: String,
    app: tauri::AppHandle,
    session: State<'_, Session>,
) -> Result<ProjectView, String> {
    let root = PathBuf::from(&path);
    let outcome = validate_project_inner(path, app, session).await;
    journalled("validate_project", Some(&root), outcome)
}

async fn validate_project_inner(
    path: String,
    app: tauri::AppHandle,
    session: State<'_, Session>,
) -> Result<ProjectView, String> {
    let handle = app.clone();
    let view = tauri::async_runtime::spawn_blocking(move || -> Result<ProjectView, String> {
        let root = PathBuf::from(&path);
        let session = handle.state::<Session>();
        session.restore_probes();
        // On a blocking thread, so the window stays live while it reads
        // (D-186); and in turn (D-233).
        let (cancel, _turn) = session.take_read_turn(&root);
        let known_before = session.probes.lock().map_or(0, |memo| memo.len());
        let project = spoonstill_app::import::load(
            &root,
            &RememberedProbe {
                inner: spoonstill_app::ProbeCheck::from_env(),
                memo: &session.probes,
            },
            &cancel,
        )
        .map_err(|e| e.to_string())?;
        session.keep_probes(known_before, &project.root);

        let scenes: Vec<SceneView> = project
            .scenes
            .iter()
            .enumerate()
            .map(|(index, scene)| {
                // The five spec-derived fields come from the same function a
                // narration save answers with, so a row that was edited and a
                // row that was reloaded cannot disagree about the badge, the
                // voice or the caption (D-182).
                let edited = edited_scene(scene);
                SceneView {
                    index,
                    position: 0,
                    id: scene.spec.id.as_str().to_owned(),
                    // Every source renders now that slice 4 has landed; the
                    // field stays because a provider that is not installed is
                    // still a row the window must be able to mark.
                    renderable: true,
                    source: edited.source,
                    image: relative(&scene.image, &project.root),
                    image_path: scene.image.display().to_string(),
                    image_version: file_version(&scene.image),
                    audio: scene
                        .audio
                        .as_ref()
                        .and_then(|p| p.file_name())
                        .map_or_else(String::new, |n| n.to_string_lossy().into_owned()),
                    narration: edited.narration,
                    voice: edited.voice,
                    seconds: edited.seconds,
                    caption: edited.caption,
                }
            })
            .collect();

        let mut scenes = scenes;
        let mut waiting: Vec<WaitingView> = project
            .awaiting
            .iter()
            .map(|a| WaitingView {
                id: a.id.clone(),
                position: 0,
                narration: a.text.clone().unwrap_or_default(),
                audio: a.audio.clone().unwrap_or_default(),
            })
            .collect();
        number_rows(&mut scenes, &mut waiting);

        let problems = project
            .problems
            .iter()
            .map(|problem| {
                // A missing tool is the one problem class the window can end
                // rather than merely report, so it is the one that arrives in
                // three pieces instead of as one formatted line (D-105).
                let remedy = match &problem.kind {
                    spoonstill_core::ProblemKind::ToolingMissing { remedy } => Some(remedy),
                    _ => None,
                };
                ProblemView {
                    severity: problem.severity().as_str().to_owned(),
                    scene: problem.scene.as_ref().map(|id| id.as_str().to_owned()),
                    message: remedy
                        .map_or_else(|| problem.kind.to_string(), |remedy| remedy.need.clone()),
                    install: remedy.and_then(|remedy| remedy.install.clone()),
                    detail: remedy
                        .map(|remedy| remedy.detail.clone())
                        .unwrap_or_default(),
                }
            })
            .collect();

        let spec = project.settings.output_spec;
        let convention = matches!(project.mode, spoonstill_app::Mode::Convention);
        // The same call the renderer makes, so the path on screen is the path
        // the film lands at rather than a second guess at it. A project whose
        // `output` setting escapes its root still opens — the grid is how you
        // find that out — so the failure becomes an empty destination and the
        // problem list says why.
        let destination = spoonstill_app::film::destination(
            &project,
            &spoonstill_app::RenderProjectOptions::for_project(&project.root),
        )
        .unwrap_or_default();
        Ok(ProjectView {
            convention,
            voice: project.settings.voice.0.clone(),
            provider: project.settings.provider.0.clone(),
            name: project.root.file_name().map_or_else(
                || "project".to_owned(),
                |n| n.to_string_lossy().into_owned(),
            ),
            root: project.root.display().to_string(),
            mode: match &project.mode {
                spoonstill_app::Mode::Manifest(path) => format!(
                    "manifest {}",
                    path.file_name()
                        .unwrap_or(path.as_os_str())
                        .to_string_lossy()
                ),
                spoonstill_app::Mode::Convention => "stem-keyed pairing".to_owned(),
            },
            output: project.settings.output.display().to_string(),
            output_dir: destination
                .parent()
                .map_or_else(String::new, |p| p.display().to_string()),
            output_name: destination
                .file_name()
                .map_or_else(String::new, |n| n.to_string_lossy().into_owned()),
            output_path: destination.display().to_string(),
            geometry: format!("{}x{} @ {} fps", spec.width(), spec.height(), spec.fps()),
            aspect: spec.aspect().as_str().to_owned(),
            short_edge: spec.short_edge(),
            native_short_edge: project
                .problems
                .iter()
                .find_map(|problem| match &problem.kind {
                    spoonstill_core::ProblemKind::UndersizedSources {
                        native_short_edge, ..
                    } => *native_short_edge,
                    _ => None,
                }),
            subtitles: project.settings.subtitles,
            subtitle_theme: project.settings.subtitle_theme.as_str().to_owned(),
            subtitle_placement: project.settings.subtitle_placement.as_str().to_owned(),
            subtitle_file: project.settings.subtitle_file,
            camera: project.settings.camera.as_str().to_owned(),
            artwork: project.settings.artwork.as_str().to_owned(),
            fit: project.settings.fit.as_str().to_owned(),
            found: {
                // A scene "has" text when it is spoken or recorded, and a
                // recording only when recorded: lines can be replaced by the
                // author's own voice, never the other way round.
                let silent = project
                    .scenes
                    .iter()
                    .filter(|s| s.spec.source.kind() == "silent")
                    .count();
                let unrecorded = project
                    .scenes
                    .iter()
                    .filter(|s| s.spec.source.kind() != "file")
                    .count();
                spoonstill_app::nearby_media(&project.root)
                    .into_iter()
                    .map(|n| FoundView {
                        folder: file_name(&n.folder),
                        kind: n.kind,
                        files: n.files.iter().map(|f| f.display().to_string()).collect(),
                        open: if n.kind == "text" { silent } else { unrecorded },
                    })
                    .filter(|f| f.open > 0)
                    .collect()
            },
            has_errors: project.has_errors(),
            empty: project.scenes.is_empty()
                && project.awaiting.is_empty()
                && project
                    .problems
                    .iter()
                    .all(|p| matches!(p.kind, spoonstill_core::ProblemKind::NoScenes)),
            scenes,
            waiting,
            problems,
        })
    })
    .await
    .map_err(|e| format!("the validation thread failed: {e}"))??;

    // Thumbnails are real files, so the webview has to be allowed to read
    // them — **and only them** (D-127). That sentence was already here; the
    // code under it granted the whole folder with `allow_directory`, which is
    // every recording, every script, `removed/` and `.spoonstill/` besides.
    // Granting the stills one at a time is what the comment always claimed.
    //
    // Additive on purpose, and there is no undoing it: Tauri's scope has an
    // allow list and a *deny* list, deny wins, and nothing removes from allow —
    // so `forbid_directory` on a project the operator navigated away from would
    // block it for the rest of the session, and reopening it would show a grid
    // of broken thumbnails. What is bounded instead is the *size* of the grant:
    // the stills actually displayed, rather than everything beside them.
    let scope = app.asset_protocol_scope();
    for scene in &view.scenes {
        if !scene.image_path.is_empty() {
            let _ = scope.allow_file(&scene.image_path);
        }
    }

    let root = PathBuf::from(&view.root);
    remember(&app, &root);
    if let Ok(mut slot) = session.root.lock() {
        *slot = Some(root);
    }
    Ok(view)
}

/// Write a scene's spoken line, or remove it.
///
/// This is the one command that writes into the operator's folder, and it
/// writes the one file that is unambiguously theirs: `NNN.txt`, the words they
/// typed. It is not the renderer writing state — that is what `.spoonstill/`
/// is for (D-013) — it is a text editor for a text file, in the window where
/// they are already looking at the scene.
///
/// **Manifest mode is refused.** There the CSV is the source of truth, and a
/// window that quietly wrote a `.txt` beside it would create exactly the
/// two-sources-disagree conflict D-056 rejects.
///
/// **Nothing here probes a file** (D-182). Saving one line used to read the
/// whole project twice over — once here, through a probing `import::load`
/// whose entire result was thrown away after one `matches!`, and once more
/// when the page reloaded afterwards. At 500 scenes that is 1.32 s each way,
/// against **0.01 s** for the same read with the probes left out. The mode,
/// the scene ids and the scene's own spec are all decided before a single
/// `ffprobe` is spawned; the probes answer a different question, and this
/// command does not ask it.
///
/// It returns **the row it changed**, so the page has no rule of its own to
/// get wrong (D-010) and no reason to ask for the project again.
#[tauri::command]
async fn set_narration(
    session: State<'_, Session>,
    root: String,
    scene: String,
    text: String,
) -> Result<Option<EditedScene>, String> {
    let named = PathBuf::from(&root);
    let outcome = set_narration_inner(&session, root, scene, text).await;
    journalled("set_narration", Some(&named), outcome)
}

async fn set_narration_inner(
    session: &Session,
    root: String,
    scene: String,
    text: String,
) -> Result<Option<EditedScene>, String> {
    let root = project_root(session, &root)?;
    // The id came from a row we produced, but it reaches us as a string from a
    // webview, so it is checked like any other untrusted input (D-052, D-054).
    if scene.is_empty()
        || scene.contains(['/', '\\'])
        || scene.contains("..")
        || scene.starts_with('.')
    {
        return Err(format!("{scene:?} is not a scene name"));
    }

    tauri::async_runtime::spawn_blocking(move || {
        let root = PathBuf::from(&root);
        // 0.01 s at n=500 (D-182). There is nothing here worth stopping.
        let before =
            spoonstill_app::import::load(&root, &spoonstill_app::SkipProbe, &Cancel::new())
                .map_err(|e| e.to_string())?;
        if !matches!(before.mode, spoonstill_app::Mode::Convention) {
            return Err(
                "this project is driven by a manifest — edit the CSV rather than the folder"
                    .to_owned(),
            );
        }
        // A scene the folder does not have. The page can only send an id off a
        // row it drew, so this is unreachable from the grid — but the command
        // is reachable from a webview, and without it an unknown id writes a
        // `NNN.txt` that pairs with nothing and turns up later as an unpaired
        // narration with no explanation of where it came from.
        let waiting = before.awaiting.iter().any(|a| a.id == scene);
        if !waiting
            && !before
                .scenes
                .iter()
                .any(|s| s.spec.id.as_str() == scene.as_str())
        {
            return Err(format!("there is no scene {scene} in this project"));
        }

        let path = root.join(format!("{scene}.txt"));
        let trimmed = text.trim();
        // A scene waiting for its picture *is* its words (D-193). Emptying
        // them would delete the scene in silence, which is Remove's job — and
        // Remove keeps the file.
        if waiting && trimmed.is_empty() {
            return Err(format!(
                "scene {scene} has no picture yet, so its words are all it is — \
                 use Remove to take it out"
            ));
        }
        if waiting {
            std::fs::write(&path, format!("{trimmed}\n"))
                .map_err(|e| format!("{}: {e}", path.display()))?;
            return Ok(Some(EditedScene {
                source: "waiting".to_owned(),
                narration: trimmed.to_owned(),
                voice: String::new(),
                seconds: None,
                caption: String::new(),
            }));
        }
        if trimmed.is_empty() {
            // Removing the words makes it a silent scene again, which is a
            // real state and not an error (D-050). An absent file and a blank
            // one are different things, so we remove rather than write "".
            match std::fs::remove_file(&path) {
                Ok(()) => Ok(()),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
                Err(e) => Err(format!("{}: {e}", path.display())),
            }
        } else {
            std::fs::write(&path, trimmed).map_err(|e| format!("{}: {e}", path.display()))
        }?;

        // Read the shape again — still without probing — and hand back the one
        // row that moved. `None` means the scene is no longer one the importer
        // can see, which the page answers by asking for the whole project: it
        // is the state where something else has changed underneath, and this
        // command's cheap answer would be a confident wrong one.
        let after = spoonstill_app::import::load(&root, &spoonstill_app::SkipProbe, &Cancel::new())
            .map_err(|e| e.to_string())?;
        Ok(after
            .scenes
            .iter()
            .find(|s| s.spec.id.as_str() == scene.as_str())
            .map(edited_scene))
    })
    .await
    .map_err(|e| format!("the write failed: {e}"))?
}

/// Give every row its place in the film, counting the scenes waiting for a
/// picture (D-193).
///
/// Both lists arrive in film order. A waiting scene's id is always a number;
/// it goes before the first finished scene whose number is larger. A finished
/// scene whose name is not a number keeps its place among the others.
fn number_rows(scenes: &mut [SceneView], waiting: &mut [WaitingView]) {
    let number = |id: &str| id.parse::<usize>().ok();
    let (mut s, mut w, mut position) = (0, 0, 1);
    while s < scenes.len() || w < waiting.len() {
        let take_waiting = match (scenes.get(s), waiting.get(w)) {
            (None, Some(_)) => true,
            (Some(_), None) => false,
            (Some(scene), Some(line)) => match (number(&scene.id), number(&line.id)) {
                (Some(a), Some(b)) => b < a,
                _ => false,
            },
            (None, None) => break,
        };
        if take_waiting {
            waiting[w].position = position;
            w += 1;
        } else {
            scenes[s].position = position;
            s += 1;
        }
        position += 1;
    }
}

/// The five fields a `.txt` can move, read off the scene's own spec.
///
/// The same `match` the grid is built from in `validate_project`, which is
/// what makes a saved row and a reloaded row agree by construction rather
/// than by two people remembering the same rule.
fn edited_scene(scene: &spoonstill_app::ResolvedScene) -> EditedScene {
    let (narration, voice, seconds) = match &scene.spec.source {
        spoonstill_core::AudioSource::Silent { seconds } => {
            (String::new(), String::new(), Some(*seconds))
        }
        spoonstill_core::AudioSource::File { .. } => (String::new(), String::new(), None),
        spoonstill_core::AudioSource::Tts { text, voice, .. } => {
            (text.clone(), voice.0.clone(), None)
        }
    };
    EditedScene {
        source: scene.spec.source.kind().to_owned(),
        narration,
        voice,
        seconds,
        caption: scene.spec.caption.clone().unwrap_or_default(),
    }
}

/// The voices-on-this-computer kit, for the window's install prompt (D-226):
/// whether it speaks, and whether it also has the models the Recap and
/// Story cameras look at pictures with (D-225, D-254).
#[derive(Debug, Clone, Serialize)]
struct VoiceKitView {
    ready: bool,
    complete: bool,
}

#[tauri::command]
fn voice_kit() -> VoiceKitView {
    let (ready, complete) = spoonstill_app::tooling::voice_kit();
    VoiceKitView { ready, complete }
}

/// Whether a voice service can be reached right now.
///
/// D-002: the operator finds this out on the Voice tab in a second, not at
/// scene 340 of 500.
#[tauri::command]
async fn provider_status(provider: String) -> Result<ProviderStatus, String> {
    journalled(
        "provider_status",
        None,
        provider_status_inner(provider).await,
    )
}

async fn provider_status_inner(provider: String) -> Result<ProviderStatus, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let mut status = status_of(spoonstill_app::tooling::provider(&provider));
        // The one field a voice service has and FFmpeg does not: whose voice
        // the word `default` actually means (D-086). Asked even when the tool
        // is missing, because the Voice screen still has to name the project's
        // choice while the operator installs it.
        if let Ok(engine) = spoonstill_app::tts::provider(&provider) {
            status.default_voice = engine.default_voice().to_owned();
        }
        status
    })
    .await
    .map_err(|e| format!("the check failed: {e}"))
}

/// Make a new project folder.
///
/// The frontend passes a folder the operator chose in the system dialog and
/// gets back the one true path — it never joins a name onto a parent itself.
///
/// **Making a project opens it** (D-156). Every command that writes is bound to
/// the project this window has open (D-127), and `Session` learned that only
/// from `validate_project` — so a folder just made here was, to Rust, no
/// project at all, and the very first thing an operator does in it, drop their
/// photographs onto the empty screen, was refused with "no project is open in
/// this window". The window made the folder; it is unambiguously open on it.
#[tauri::command]
async fn create_project(session: State<'_, Session>, path: String) -> Result<String, String> {
    let root = PathBuf::from(&path);
    journalled(
        "create_project",
        Some(&root),
        create_project_inner(&session, path).await,
    )
}

async fn create_project_inner(session: &Session, path: String) -> Result<String, String> {
    let root = tauri::async_runtime::spawn_blocking(move || {
        match spoonstill_app::create_project(std::path::Path::new(&path)) {
            Ok(root) => Ok(root),
            // A folder that is already a project is opened, not refused
            // (D-224). The refusal exists so that a new film is never made on
            // top of another; choosing your own folder of pictures under "New
            // project" asks for neither, and answering it with an error in the
            // status line left the operator on Home with nothing open — twice,
            // with Samir and with a folder of twenty upscaled stills.
            Err(spoonstill_app::IngestError::AlreadyAProject { path, .. }) => Ok(path),
            Err(error) => Err(error.to_string()),
        }
    })
    .await
    .map_err(|e| format!("the folder could not be made: {e}"))??;

    // Adopted after the folder exists, and never on the way to a failure: a
    // refused folder must not become the one this window would write into.
    // The lock is taken and released here, not held across the await above.
    if let Ok(mut slot) = session.root.lock() {
        *slot = Some(root.clone());
    }
    Ok(root.display().to_string())
}

/// Copy photos, recordings and scripts into a project (D-080).
///
/// The copy can be gigabytes, so it runs on a blocking thread like the render
/// does. The report comes back as rows because the operator is entitled to see
/// exactly which of their files became which scene.
#[tauri::command]
async fn add_media(
    session: State<'_, Session>,
    root: String,
    files: Vec<String>,
) -> Result<IngestView, String> {
    let named = PathBuf::from(&root);
    let outcome = add_media_inner(&session, root, files).await;
    // What the drop did, not only that it finished (D-217). The report that
    // led there was read back from this log, and its one `add_media` row said
    // "window command finished" and nothing else — not how many files, of
    // what kind, or where they went. The summary is counts and scene numbers;
    // it holds no file name and none of a narration's words (D-194).
    let said = outcome
        .as_ref()
        .map(|view| view.summary.clone())
        .map_err(String::clone);
    let _ = journalled_said("add_media", Some(&named), said);
    outcome
}

async fn add_media_inner(
    session: &Session,
    root: String,
    files: Vec<String>,
) -> Result<IngestView, String> {
    let root = project_root(session, &root)?;
    let worked_in = root.clone();
    let (view, change) = tauri::async_runtime::spawn_blocking(move || {
        let sources: Vec<PathBuf> = files.into_iter().map(PathBuf::from).collect();
        let report = spoonstill_app::add_media(&worked_in, &sources).map_err(|e| e.to_string())?;
        let change = spoonstill_app::picture::Change::added(&worked_in, report.files());

        let rows = report
            .images
            .iter()
            .map(|image| IngestRow {
                name: image.name.clone(),
                from: file_name(&image.source),
                with: match (report.narration_for(image), report.script_for(image)) {
                    (Some(audio), _) => file_name(&audio.source),
                    (None, Some(script)) => format!("{} (spoken)", file_name(&script.source)),
                    (None, None) => report
                        .filled_for(image)
                        .map_or_else(|| "silent".to_owned(), |w| format!("{w} (waiting)")),
                },
            })
            .collect();

        let view = IngestView {
            rows,
            skipped: report
                .skipped
                .iter()
                .map(|s| format!("{} — {}", file_name(&s.source), s.reason))
                .collect(),
            summary: report.summary(),
            orphans: report.audio_without_image + report.script_without_image,
            waiting: report.waiting_scenes(),
            held: report
                .held
                .iter()
                .map(|(path, scene)| HeldPicture {
                    path: path.display().to_string(),
                    scene: scene.clone(),
                })
                .collect(),
            changed: change.is_some(),
        };
        Ok::<_, String>((view, change))
    })
    .await
    .map_err(|e| format!("the copy failed: {e}"))??;
    if let Some(change) = change {
        remember_change(session, &root, change);
    }
    Ok(view)
}

/// One cut, as the Import chapter screen shows it (D-193).
#[derive(Debug, Clone, Serialize)]
struct CutView {
    text: String,
    /// Estimated from the text; the real length is measured when spoken.
    seconds: f64,
}

/// A chapter's cuts, with the one line that sums them up.
#[derive(Debug, Clone, Serialize)]
struct ChapterView {
    cuts: Vec<CutView>,
    summary: String,
}

fn chapter_view(cuts: Vec<spoonstill_core::chapter::Cut>) -> ChapterView {
    let total: f64 = cuts.iter().map(|c| c.seconds).sum();
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let whole = total.round() as u64;
    let length = if whole < 60 {
        format!("{whole} s")
    } else {
        format!("{} min {} s", whole / 60, whole % 60)
    };
    let n = cuts.len();
    ChapterView {
        summary: format!(
            "{n} scene{} · about {length}",
            if n == 1 { "" } else { "s" }
        ),
        cuts: cuts
            .into_iter()
            .map(|c| CutView {
                text: c.text,
                seconds: c.seconds,
            })
            .collect(),
    }
}

/// Cut a chapter into scenes (D-193), by time or by a number of sentences
/// (D-194). Pure: nothing is read or written.
#[tauri::command]
fn chapter_cut(text: String, by: Option<String>, min: f64, max: f64) -> ChapterView {
    chapter_view(spoonstill_app::chapter::plan_by(
        &text,
        by.as_deref().unwrap_or("time"),
        min,
        max,
    ))
}

/// Re-measure cuts the operator has edited by hand, without cutting again.
/// Pure, for the same reason: the estimate is Rust's, not the page's (D-010).
#[tauri::command]
fn chapter_review(pieces: Vec<String>) -> ChapterView {
    chapter_view(
        pieces
            .into_iter()
            .map(|text| spoonstill_core::chapter::Cut {
                seconds: spoonstill_app::chapter::estimate(&text),
                text,
            })
            .collect(),
    )
}

/// Read a chapter file the operator chose (D-193), measured before it is read.
#[tauri::command]
async fn chapter_read(path: String) -> Result<String, String> {
    let named = PathBuf::from(&path);
    let outcome = tauri::async_runtime::spawn_blocking(move || {
        spoonstill_app::chapter::read(std::path::Path::new(&path)).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| format!("the read failed: {e}"))
    .and_then(|r| r);
    journalled("chapter_read", Some(&named), outcome)
}

/// Add the cuts to the open project as scenes waiting for pictures (D-193).
#[tauri::command]
async fn import_chapter(
    session: State<'_, Session>,
    root: String,
    pieces: Vec<String>,
) -> Result<ImportedView, String> {
    let named = PathBuf::from(&root);
    let count = pieces.len();
    let outcome = import_chapter_inner(&session, root, pieces).await;
    let said = outcome
        .as_ref()
        .map(|done| format!("{} ({count} cuts sent)", done.summary))
        .map_err(Clone::clone);
    let _ = journalled_said("import_chapter", Some(&named), said);
    outcome
}

/// What an import did: the sentence, and the first scene it added, which is
/// where the operator is about to start work — the grid scrolls there.
#[derive(Debug, Clone, Serialize)]
struct ImportedView {
    summary: String,
    first: String,
}

async fn import_chapter_inner(
    session: &Session,
    root: String,
    pieces: Vec<String>,
) -> Result<ImportedView, String> {
    let root = project_root(session, &root)?;
    let worked_in = root.clone();
    let (view, change) = tauri::async_runtime::spawn_blocking(move || {
        let done =
            spoonstill_app::chapter::import(&worked_in, &pieces).map_err(|e| e.to_string())?;
        let names: Vec<String> = done.scenes.iter().map(|s| format!("{s}.txt")).collect();
        let change =
            spoonstill_app::picture::Change::added(&worked_in, names.iter().map(String::as_str));
        let view = ImportedView {
            summary: done.summary(),
            first: done.scenes.first().cloned().unwrap_or_default(),
        };
        Ok::<_, String>((view, change))
    })
    .await
    .map_err(|e| format!("the import failed: {e}"))??;
    if let Some(change) = change {
        remember_change(session, &root, change);
    }
    Ok(view)
}

/// Put a picture on one scene (D-194). `path` is a file the operator chose or
/// dropped, as `add_media`'s are; the scene is checked like any id from the
/// page, and the project is the one this window has open (D-127).
#[tauri::command]
async fn set_picture(
    session: State<'_, Session>,
    root: String,
    scene: String,
    path: String,
) -> Result<String, String> {
    let named = PathBuf::from(&root);
    let outcome = picture_inner(&session, root, move |root| {
        spoonstill_app::picture::set(
            root,
            &scene,
            std::path::Path::new(&path),
            &spoonstill_app::ProbeCheck::from_env(),
        )
        .map(|placed| {
            let said = placed.summary();
            (
                said,
                Some(spoonstill_app::picture::Change::Placed(vec![placed])),
            )
        })
    })
    .await;
    journalled_said("set_picture", Some(&named), outcome)
}

/// Put several pictures down from one scene on (D-194): each on the next
/// scene still waiting for a picture, in the order dragged.
#[tauri::command]
async fn fill_pictures(
    session: State<'_, Session>,
    root: String,
    scene: String,
    paths: Vec<String>,
) -> Result<String, String> {
    let named = PathBuf::from(&root);
    let outcome = picture_inner(&session, root, move |root| {
        let sources: Vec<PathBuf> = paths.into_iter().map(PathBuf::from).collect();
        spoonstill_app::picture::fill(
            root,
            &scene,
            &sources,
            &spoonstill_app::ProbeCheck::from_env(),
        )
        .map(what_was_put)
    })
    .await;
    journalled_said("fill_pictures", Some(&named), outcome)
}

/// Several pictures put down, as the window says it and as Undo takes it back.
fn what_was_put(
    filled: spoonstill_app::picture::Filled,
) -> (String, Option<spoonstill_app::picture::Change>) {
    let said = filled.summary();
    let change = (!filled.placed.is_empty())
        .then_some(spoonstill_app::picture::Change::Placed(filled.placed));
    (said, change)
}

/// Replace the pictures an import left alone because their scenes had one
/// (D-257). One change, so one Undo; the old ones go to `removed/`.
#[tauri::command]
async fn replace_pictures(
    session: State<'_, Session>,
    root: String,
    pictures: Vec<HeldPicture>,
) -> Result<String, String> {
    let named = PathBuf::from(&root);
    let outcome = picture_inner(&session, root, move |root| {
        let pairs: Vec<(PathBuf, String)> = pictures
            .into_iter()
            .map(|held| (PathBuf::from(held.path), held.scene))
            .collect();
        spoonstill_app::picture::put(root, &pairs, &spoonstill_app::ProbeCheck::from_env())
            .map(what_was_put)
    })
    .await;
    journalled_said("replace_pictures", Some(&named), outcome)
}

/// Take a scene's picture off, into `removed/` (D-194).
#[tauri::command]
async fn remove_picture(
    session: State<'_, Session>,
    root: String,
    scene: String,
) -> Result<String, String> {
    let named = PathBuf::from(&root);
    let outcome = picture_inner(&session, root, move |root| {
        spoonstill_app::picture::remove(root, &scene).map(|change| {
            let said = match &change {
                spoonstill_app::picture::Change::Removed { binned, .. } => format!(
                    "Scene {scene}'s picture is in {}/ as {} — nothing was deleted.",
                    spoonstill_app::arrange::REMOVED_DIR,
                    binned
                        .file_name()
                        .map_or_else(String::new, |n| n.to_string_lossy().into_owned())
                ),
                _ => String::new(),
            };
            (said, Some(change))
        })
    })
    .await;
    journalled_said("remove_picture", Some(&named), outcome)
}

/// Move a scene's picture to another scene, swapping if it has one (D-194).
#[tauri::command]
async fn move_picture(
    session: State<'_, Session>,
    root: String,
    scene: String,
    to: String,
) -> Result<String, String> {
    let named = PathBuf::from(&root);
    let outcome = picture_inner(&session, root, move |root| {
        spoonstill_app::picture::move_to(root, &scene, &to).map(|moved| {
            let said = moved.summary();
            (said, Some(spoonstill_app::picture::Change::Moved(moved)))
        })
    })
    .await;
    journalled_said("move_picture", Some(&named), outcome)
}

/// Take back the newest picture change made in this window (D-194).
#[tauri::command]
async fn undo_picture(session: State<'_, Session>, root: String) -> Result<String, String> {
    let named = PathBuf::from(&root);
    let outcome = undo_picture_inner(&session, root).await;
    journalled_said("undo_picture", Some(&named), outcome)
}

async fn undo_picture_inner(session: &Session, root: String) -> Result<String, String> {
    let root = project_root(session, &root)?;
    let change = {
        let mut slot = session
            .undo
            .lock()
            .map_err(|_| "the undo list is poisoned")?;
        if slot.0.as_deref() != Some(root.as_path()) {
            None
        } else {
            slot.1.pop()
        }
    };
    let Some(change) = change else {
        return Err("There is nothing to undo.".to_owned());
    };
    // Popped whether or not it can be taken back: one that cannot (the folder
    // changed since) would otherwise sit on top and block every older one.
    tauri::async_runtime::spawn_blocking(move || {
        spoonstill_app::picture::undo(&root, &change).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| format!("the undo failed: {e}"))?
}

async fn picture_inner(
    session: &Session,
    root: String,
    work: impl FnOnce(
        &std::path::Path,
    ) -> Result<
        (String, Option<spoonstill_app::picture::Change>),
        spoonstill_app::picture::PictureError,
    > + Send
    + 'static,
) -> Result<String, String> {
    let root = project_root(session, &root)?;
    let worked_in = root.clone();
    let (said, change) =
        tauri::async_runtime::spawn_blocking(move || work(&worked_in).map_err(|e| e.to_string()))
            .await
            .map_err(|e| format!("the picture change failed: {e}"))??;
    if let Some(change) = change {
        remember_change(session, &root, change);
    }
    Ok(said)
}

/// Take a scene out of the project (D-100).
///
/// The files are moved, never deleted — `removed/` inside the project holds
/// them, and the window says so, because "delete" in a tool that owns the
/// operator's only copy of a photograph has to be a promise it can keep.
#[tauri::command]
async fn remove_scene(
    session: State<'_, Session>,
    root: String,
    scene: String,
) -> Result<String, String> {
    let named = PathBuf::from(&root);
    let outcome = remove_scene_inner(session, root, scene).await;
    journalled_said("remove_scene", Some(&named), outcome)
}

async fn remove_scene_inner(
    session: State<'_, Session>,
    root: String,
    scene: String,
) -> Result<String, String> {
    let root = project_root(&session, &root)?;
    let worked_in = root.clone();
    let (said, change) = tauri::async_runtime::spawn_blocking(move || {
        let removed = spoonstill_app::arrange::remove(std::path::Path::new(&worked_in), &scene)
            .map_err(|e| e.to_string())?;
        // Undoable like a picture change (D-213). A removal whose files cannot
        // be read back to record them is still a removal — it is only not on
        // the undo list, and `removed/` still holds every file.
        let change = spoonstill_app::picture::Change::scene_removed(&removed).ok();
        Ok::<_, String>((
            format!(
                "Scene {} removed — its {} file{} moved to {}/, not deleted.",
                removed.id,
                removed.files,
                if removed.files == 1 { "" } else { "s" },
                spoonstill_app::arrange::REMOVED_DIR
            ),
            change,
        ))
    })
    .await
    .map_err(|e| format!("the removal failed: {e}"))??;
    if let Some(change) = change {
        remember_change(&session, &root, change);
    }
    Ok(said)
}

/// Move a scene to another position in the film (D-100).
///
/// `to` counts from 1 and is clamped, so the last row's "move down" is a no-op
/// rather than an error.
#[tauri::command]
async fn move_scene(
    session: State<'_, Session>,
    root: String,
    scene: String,
    to: usize,
) -> Result<String, String> {
    let named = PathBuf::from(&root);
    let outcome = move_scene_inner(session, root, scene, to).await;
    journalled_said("move_scene", Some(&named), outcome)
}

async fn move_scene_inner(
    session: State<'_, Session>,
    root: String,
    scene: String,
    to: usize,
) -> Result<String, String> {
    let root = project_root(&session, &root)?;
    tauri::async_runtime::spawn_blocking(move || {
        let moved = spoonstill_app::arrange::move_to(std::path::Path::new(&root), &scene, to)
            .map_err(|e| e.to_string())?;
        // The numbers the operator can check against the grid they are looking
        // at: which scene, and where it went (D-150).
        Ok(format!(
            "Scene {} is now {} — position {} of {}.",
            moved.was,
            moved.now,
            moved.to,
            moved.scenes.len()
        ))
    })
    .await
    .map_err(|e| format!("the move failed: {e}"))?
}

/// Every voice a provider offers, or the sentence that says why there are none.
#[tauri::command]
async fn voices(provider: String) -> Result<CatalogueView, String> {
    journalled("voices", None, voices_inner(provider).await)
}

async fn voices_inner(provider: String) -> Result<CatalogueView, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let engine = spoonstill_app::tts::provider(&provider).map_err(|e| e.to_string())?;
        if let spoonstill_app::tts::Availability::Missing(remedy) = engine.availability() {
            return Err(remedy.to_string());
        }
        // Remembered from the last fetch when the service will not answer
        // (D-213): fourteen of these failed on 2026-11-01 while a render was
        // waiting out a throttle, and choosing a voice needs no network.
        let catalogue =
            spoonstill_app::catalogue::voices(engine.as_ref()).map_err(|e| e.to_string())?;
        Ok(CatalogueView {
            remembered: catalogue.remembered,
            voices: catalogue
                .voices
                .into_iter()
                .map(|v| VoiceView {
                    id: v.id,
                    locale: v.locale,
                    gender: v.gender,
                    note: v.note,
                })
                .collect(),
        })
    })
    .await
    .map_err(|e| format!("the voice list failed: {e}"))?
}

/// Where the film would go if the operator pressed Render right now.
///
/// The window holds a folder and a file name in two boxes, and this is what
/// turns them back into one path — **in Rust**, because joining a path from
/// parts in the webview is exactly the thing the rest of this file refuses to
/// do (D-052, D-054). It is also the validation: a name with a separator in
/// it, or a folder that is not there, is refused here with a sentence rather
/// than discovered forty minutes into a render.
#[tauri::command]
fn resolve_output(dir: String, name: String) -> Result<String, String> {
    // A file *name* is typed by a person into a box, so surrounding whitespace
    // is a slip and trimming it is a courtesy.
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Err("the film needs a file name".to_owned());
    }
    if trimmed.contains(['/', '\\']) {
        return Err(
            "a file name cannot contain a folder separator — choose the folder above".to_owned(),
        );
    }
    if trimmed.starts_with('.') || trimmed.contains("..") {
        return Err(format!("{trimmed:?} is not a file name"));
    }

    // A *folder* is not typed text, it is a path — from the picker, or from
    // the project's own root. It is never trimmed. `~/Downloads/RANDOM vidoe `
    // is a directory that genuinely exists on macOS, and trimming it named a
    // folder that does not, which greyed out Render with the only explanation
    // sitting on a screen the operator was not looking at. D-089.
    if dir.is_empty() {
        return Err("choose a folder to save the film into".to_owned());
    }
    let folder = PathBuf::from(&dir);
    if !folder.is_dir() {
        // Quoted, so a name that ends in a space is something the operator can
        // see rather than a sentence that reads as if it should have worked.
        return Err(format!("{dir:?} is not a folder"));
    }

    // A film is an MP4 (D-078 asserts the finished file against that profile),
    // so a name with no extension gets the one it was always going to have
    // rather than producing a file the operator's player will not open.
    let mut named = PathBuf::from(trimmed);
    if named.extension().is_none() {
        named.set_extension("mp4");
    }
    Ok(folder.join(named).display().to_string())
}

/// Speak a line in a voice, so the operator can hear it before committing 500
/// scenes to it (D-082's override, made audible).
///
/// Returns the artifact's path, which the window plays through the asset
/// protocol. This is the **one** place a path is granted to the webview
/// individually: it is a file this command just produced inside the project's
/// own state directory, not a path the frontend named.
#[tauri::command]
async fn preview_voice(
    session: State<'_, Session>,
    root: String,
    provider: String,
    voice: String,
    text: String,
    speed: Option<f64>,
    app: tauri::AppHandle,
) -> Result<String, String> {
    let named = PathBuf::from(&root);
    let outcome = preview_voice_inner(session, root, provider, voice, text, speed, app).await;
    journalled("preview_voice", Some(&named), outcome)
}

async fn preview_voice_inner(
    session: State<'_, Session>,
    root: String,
    provider: String,
    voice: String,
    text: String,
    speed: Option<f64>,
    app: tauri::AppHandle,
) -> Result<String, String> {
    // An audition writes into the named project's audio cache, so it is bound
    // to the open project like the commands that rearrange it (D-127).
    let root = project_root(&session, &root)?;
    let spoken = tauri::async_runtime::spawn_blocking(move || {
        let line = if text.trim().is_empty() {
            spoonstill_app::audio::PREVIEW_LINE
        } else {
            text.trim()
        };
        spoonstill_app::audio::preview(std::path::Path::new(&root), &provider, &voice, line, speed)
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| format!("the audition failed: {e}"))??;

    let _ = app.asset_protocol_scope().allow_file(&spoken.path);
    Ok(spoken.path.display().to_string())
}

/// A file's own name, for a report the operator can read at a glance.
fn file_name(path: &std::path::Path) -> String {
    path.file_name()
        .unwrap_or(path.as_os_str())
        .to_string_lossy()
        .into_owned()
}

/// What the window asks for when it presses Render.
///
/// One struct rather than five arguments: the shape of a render request is a
/// thing, and it will grow — the aspect override and the draft toggle in the
/// design brief both land here.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RenderRequest {
    /// The project folder.
    path: String,
    /// Segments at once. `None` takes the measured default (D-076).
    jobs: Option<usize>,
    /// Narrations at once.
    audio_jobs: Option<usize>,
    /// Take the lock a crashed run left behind.
    #[serde(default)]
    force: bool,
    /// Speak every spoken scene in this voice, for this run only (D-082).
    voice: Option<String>,
    /// The folder to write the film into. `None` leaves the project's own
    /// `output` setting alone.
    out_dir: Option<String>,
    /// The film's file name, alongside `out_dir`. Both or neither.
    out_name: Option<String>,
    /// Burn subtitles for this run, whatever `project.yaml` says (D-106).
    /// `None` leaves the project's own answer alone.
    subtitles: Option<bool>,
    /// Which look, for this run.
    subtitle_theme: Option<String>,
    /// Which edge they sit against, for this run.
    subtitle_position: Option<String>,
    /// Save the subtitles as a `.srt` beside the film, for this run (D-214).
    /// `None` leaves the project's own answer alone.
    subtitle_file: Option<bool>,
    /// Render this run in a different shape — `16:9`, `9:16`, `1:1` (D-143).
    /// `None` leaves the project's own answer alone.
    aspect: Option<String>,
    /// The same, for the size: a name (`4k`) or a short edge in pixels.
    resolution: Option<String>,
    /// What a picture that is not that shape becomes (D-240). `None` leaves
    /// the project's own.
    #[serde(default)]
    fit: Option<String>,
    /// Speak with this provider, for this run only — the Voice screen's
    /// "Online" or "On this computer" (D-220). `None` leaves the project's own.
    provider: Option<String>,
    /// Move the camera this way, for this run only (D-220). `None` leaves the
    /// project's own.
    camera: Option<String>,
    /// What the pictures are under the Recap and Story cameras, for this run
    /// only (D-255). `None` leaves the project's own.
    #[serde(default)]
    artwork: Option<String>,
    /// Living pictures under the Recap camera (D-225). `None` is on.
    #[serde(default)]
    living: Option<bool>,
    /// Transitions under the Recap camera (D-254), and the Story camera's
    /// effects (D-259). `None` is on.
    #[serde(default)]
    transitions: Option<bool>,
    /// How fast the lines are read, 0.5 to 2.0. `None` is the voice's own pace.
    #[serde(default)]
    voice_speed: Option<f64>,
}

/// The cameras, for the Output screen's chooser (D-220).
#[tauri::command]
fn cameras() -> Vec<ThemeView> {
    spoonstill_core::Camera::ALL
        .into_iter()
        .map(|camera| ThemeView {
            id: camera.as_str().to_owned(),
            description: camera.description().to_owned(),
            default: camera == spoonstill_core::Camera::default(),
            word_timed: false,
            comes_and_goes: String::new(),
        })
        .collect()
}

/// What pictures can be, for the Output screen's chooser (D-255).
#[tauri::command]
fn artworks() -> Vec<ThemeView> {
    spoonstill_core::Artwork::ALL
        .into_iter()
        .map(|artwork| ThemeView {
            id: artwork.as_str().to_owned(),
            description: artwork.description().to_owned(),
            default: artwork == spoonstill_core::Artwork::default(),
            word_timed: false,
            comes_and_goes: String::new(),
        })
        .collect()
}

/// The subtitle themes, for the window's chooser (D-106).
#[tauri::command]
fn subtitle_themes() -> Vec<ThemeView> {
    spoonstill_app::subtitles::themes()
        .into_iter()
        .map(|choice| ThemeView {
            id: choice.id.to_owned(),
            description: choice.description.to_owned(),
            default: choice.default,
            word_timed: choice.word_timed,
            comes_and_goes: choice.comes_and_goes.to_owned(),
        })
        .collect()
}

/// Every shape and size the Output screen can offer (D-143).
///
/// The dimensions are computed per aspect in Rust rather than multiplied in
/// the webview: 4K portrait is 2160x3840 and 4K landscape is 3840x2160, and a
/// page that worked that out itself would be a second implementation of
/// `OutputSpec` with nothing keeping the two honest (D-010).
#[tauri::command]
fn output_formats() -> FormatsView {
    let aspects: Vec<spoonstill_app::AspectChoice> = spoonstill_app::formats::aspects();
    let parsed: Vec<spoonstill_core::Aspect> = aspects
        .iter()
        .filter_map(|a| spoonstill_core::Aspect::parse(a.id))
        .collect();

    let sizes = spoonstill_app::formats::sizes(spoonstill_core::Aspect::Landscape16x9)
        .into_iter()
        .map(|size| SizeView {
            dimensions: parsed
                .iter()
                .map(|&aspect| {
                    let drawn = spoonstill_app::formats::sizes(aspect)
                        .into_iter()
                        .find(|s| s.id == size.id)
                        .map_or_else(|| "—".to_owned(), |s| s.dimensions());
                    (aspect.as_str().to_owned(), drawn)
                })
                .collect(),
            id: size.id.to_owned(),
            description: size.description.to_owned(),
            short_edge: size.short_edge,
            default: size.default,
        })
        .collect();

    FormatsView {
        aspects: aspects
            .into_iter()
            .map(|aspect| AspectView {
                id: aspect.id.to_owned(),
                description: aspect.description.to_owned(),
                default: aspect.default,
            })
            .collect(),
        sizes,
    }
}

/// The two lists the Output screen's choosers are built from.
#[derive(Debug, Clone, Serialize)]
struct FormatsView {
    aspects: Vec<AspectView>,
    sizes: Vec<SizeView>,
}

/// One shape.
#[derive(Debug, Clone, Serialize)]
struct AspectView {
    id: String,
    description: String,
    default: bool,
}

/// One size, with what it comes to in every shape.
#[derive(Debug, Clone, Serialize)]
struct SizeView {
    id: String,
    description: String,
    short_edge: u32,
    default: bool,
    /// Keyed by aspect id — `{"16:9": "3840x2160", "9:16": "2160x3840"}`.
    dimensions: std::collections::BTreeMap<String, String>,
}

/// One theme, drawn over a stand-in photograph, as raw RGBA.
///
/// Raw rather than a PNG because nothing in this program encodes a PNG and
/// nothing should have to: the webview paints it straight into a `<canvas>`
/// with `putImageData`, which wants exactly these bytes. The first eight are
/// the width and height as little-endian `u32`s, so one response carries the
/// picture and its shape and the two cannot disagree.
///
/// It is the *renderer's* preview (`spoonstill_app::subtitles::preview`), not
/// a CSS imitation — see that module for why that matters.
#[tauri::command]
async fn subtitle_preview(
    text: String,
    theme: String,
    position: String,
    short_edge: u32,
    aspect: Option<String>,
) -> Result<tauri::ipc::Response, String> {
    let preview = tauri::async_runtime::spawn_blocking(move || {
        spoonstill_app::subtitles::preview(
            &text,
            &theme,
            &position,
            short_edge,
            aspect.as_deref().unwrap_or_default(),
        )
    })
    .await
    .map_err(|e| format!("the preview thread failed: {e}"))??;

    let mut body = Vec::with_capacity(preview.rgba.len() + 8);
    body.extend_from_slice(&preview.width.to_le_bytes());
    body.extend_from_slice(&preview.height.to_le_bytes());
    body.extend_from_slice(&preview.rgba);
    Ok(tauri::ipc::Response::new(body))
}

/// The same preview, playing (D-258): the photograph, and what the film lays
/// over it on every frame that changes.
///
/// Raw, for the reason [`subtitle_preview`] is. Little-endian 32-bit numbers:
/// width, height, frames a second, how many frames before it starts again, and
/// how many pictures there are; the photograph; then each picture as the frame
/// it goes up on, its left and top edges on the frame (which can be negative),
/// its width and height, and its pixels.
#[tauri::command]
async fn subtitle_motion(
    text: String,
    theme: String,
    position: String,
    short_edge: u32,
    aspect: Option<String>,
) -> Result<tauri::ipc::Response, String> {
    let motion = tauri::async_runtime::spawn_blocking(move || {
        spoonstill_app::subtitles::motion(
            &text,
            &theme,
            &position,
            short_edge,
            aspect.as_deref().unwrap_or_default(),
        )
    })
    .await
    .map_err(|e| format!("the preview thread failed: {e}"))??;
    Ok(tauri::ipc::Response::new(motion_as_bytes(&motion)))
}

fn motion_as_bytes(motion: &spoonstill_app::subtitles::Motion) -> Vec<u8> {
    // A preview is a few hundred frames of a few hundred pixels.
    let frames = |count: u64| u32::try_from(count).unwrap_or(u32::MAX).to_le_bytes();
    #[allow(clippy::cast_possible_truncation)]
    let edge = |at: i64| (at as i32).to_le_bytes();
    let mut body = Vec::new();
    body.extend(motion.bare.width.to_le_bytes());
    body.extend(motion.bare.height.to_le_bytes());
    body.extend(motion.fps.to_le_bytes());
    body.extend(frames(motion.frames));
    body.extend(frames(motion.shown.len() as u64));
    body.extend(&motion.bare.rgba);
    for shown in &motion.shown {
        body.extend(frames(shown.from));
        body.extend(edge(shown.x));
        body.extend(edge(shown.y));
        body.extend(shown.picture.width.to_le_bytes());
        body.extend(shown.picture.height.to_le_bytes());
        body.extend(&shown.picture.rgba);
    }
    body
}

/// One theme in the window's list.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct ThemeView {
    id: String,
    description: String,
    default: bool,
    word_timed: bool,
    /// How a subtitle look's captions come and go; empty where they only change.
    comes_and_goes: String,
}

/// Why a render made no film: what the screen says, and what it folds away
/// under that (D-105, D-250).
#[derive(Debug, Serialize)]
struct StoppedView {
    /// A line for each scene that failed, or the one sentence there is.
    said: String,
    /// All of it: the commands, and what the tools printed. Empty when `said`
    /// already is.
    detail: String,
}

impl From<String> for StoppedView {
    fn from(said: String) -> Self {
        Self {
            said,
            detail: String::new(),
        }
    }
}

impl From<spoonstill_app::FilmError> for StoppedView {
    fn from(error: spoonstill_app::FilmError) -> Self {
        let (said, whole) = (error.said(), error.to_string());
        let detail = if said == whole { String::new() } else { whole };
        Self { said, detail }
    }
}

/// The whole of it, which is what the activity log keeps.
impl std::fmt::Display for StoppedView {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(if self.detail.is_empty() {
            &self.said
        } else {
            &self.detail
        })
    }
}

/// Render the whole project, reporting each scene as it lands.
#[tauri::command]
async fn render_project(
    request: RenderRequest,
    on_progress: Channel<ProgressView>,
    active: State<'_, Active>,
    session: State<'_, Session>,
) -> Result<FilmView, StoppedView> {
    // The render's own events already reach both sinks (D-093); what was
    // missing is the **top-level outcome** — the sentence the operator is
    // looking at when they say "it did not work".
    let named = PathBuf::from(&request.path);
    let outcome = render_project_inner(request, on_progress, active, session).await;
    journalled("render_project", Some(&named), outcome)
}

async fn render_project_inner(
    request: RenderRequest,
    on_progress: Channel<ProgressView>,
    active: State<'_, Active>,
    session: State<'_, Session>,
) -> Result<FilmView, StoppedView> {
    let RenderRequest {
        path,
        jobs,
        audio_jobs,
        force,
        voice,
        out_dir,
        out_name,
        subtitles,
        subtitle_theme,
        subtitle_position,
        subtitle_file,
        aspect,
        resolution,
        fit,
        provider,
        camera,
        artwork,
        living,
        transitions,
        voice_speed,
    } = request;

    // Refused here like the theme below: a name the window should never have
    // sent is a bug worth seeing (D-055).
    let camera =
        match camera.filter(|c| !c.is_empty()) {
            None => None,
            Some(name) => Some(spoonstill_core::Camera::parse(&name).ok_or_else(|| {
                format!("{name:?} is not a camera. It is classic, recap or story.")
            })?),
        };
    let artwork = match artwork.filter(|a| !a.is_empty()) {
        None => None,
        Some(name) => Some(spoonstill_core::Artwork::parse(&name).ok_or_else(|| {
            format!("{name:?} is not a kind of picture. It is auto, landscape, manhwa or manga.")
        })?),
    };
    let fit = match fit.filter(|f| !f.is_empty()) {
        None => None,
        Some(name) => Some(
            spoonstill_core::Fit::parse(&name)
                .ok_or_else(|| format!("{name:?} is not a fit. It is blur or crop."))?,
        ),
    };
    let provider = provider.filter(|p| !p.is_empty());
    if let Some(name) = &provider {
        spoonstill_app::tts::provider(name).map_err(|e| e.to_string())?;
    }

    // Refused here rather than deep in the render, for the same reason the
    // output path is: a name the window should never have sent is a bug worth
    // seeing, not a silent fallback to the default look (D-055).
    let subtitle_placement = match subtitle_position.filter(|p| !p.is_empty()) {
        None => None,
        Some(edge) => Some(
            spoonstill_core::captions::Placement::parse(&edge)
                .ok_or_else(|| format!("{edge:?} is not bottom or top"))?,
        ),
    };
    let subtitle_theme = match subtitle_theme.filter(|t| !t.is_empty()) {
        None => None,
        Some(name) => Some(
            spoonstill_core::captions::SubtitleTheme::parse(&name).ok_or_else(|| {
                format!(
                    "{name:?} is not one of {}",
                    spoonstill_core::captions::SubtitleTheme::names()
                )
            })?,
        ),
    };

    // Refused here for the same reason the theme is: a shape the window should
    // never have sent is a bug worth seeing. The render would refuse it too —
    // `apply_geometry_override` calls the same `OutputSpec::new` — but it
    // would do it after taking the lock and loading the project (D-143).
    let aspect = match aspect.filter(|a| !a.is_empty()) {
        None => None,
        Some(text) => Some(
            spoonstill_core::Aspect::parse(&text)
                .ok_or_else(|| format!("{text:?} is not one of 16:9, 9:16, 1:1"))?,
        ),
    };
    let short_edge = match resolution.filter(|r| !r.is_empty()) {
        None => None,
        Some(text) => Some(spoonstill_app::formats::parse_size(&text)?),
    };

    // Resolved and refused here, before the lock is taken and before a single
    // frame is encoded — the same check the box on screen ran as it was typed.
    let out = match (out_dir, out_name) {
        (Some(dir), Some(name)) => Some(PathBuf::from(resolve_output(dir, name)?)),
        _ => None,
    };

    let cancel = Cancel::new();
    // Claimed through a guard, so the slot is released on **every** exit path
    // (D-115). It used to be cleared by a line after `handle.await?`, which the
    // `?` skips: one panicked render and the window believed a render was
    // running for the rest of the session, refusing every later one.
    let _claim = ActiveRender::claim(&active, cancel.clone())?;

    let handle = tauri::async_runtime::spawn_blocking({
        let cancel = cancel.clone();
        move || {
            let defaults = RenderProjectOptions::for_project(&path);
            let options = RenderProjectOptions {
                // `None` lets `render_project` size the pool against this
                // run's geometry, which the window can change (D-143, D-144).
                jobs: jobs.map(|jobs| jobs.max(1)),
                audio_jobs: audio_jobs.unwrap_or(defaults.audio_jobs).max(1),
                force,
                // An override for this run. Nothing here writes to
                // `project.yaml` (D-013).
                voice: voice.filter(|v| !v.is_empty()),
                provider,
                camera,
                artwork,
                living,
                transitions,
                fit,
                voice_speed: voice_speed.filter(|s| s.is_finite() && (*s - 1.0).abs() > 1e-9),
                out,
                subtitles,
                subtitle_theme,
                subtitle_placement,
                subtitle_file,
                aspect,
                short_edge,
                // The machine's answer (D-199): the graphics card when it works
                // and Settings has not turned it off. Asked here, inside the
                // blocking task, because the first ask encodes a test frame.
                encoder: Some(spoonstill_app::tooling::default_encoder()),
                ..defaults
            };

            spoonstill_app::render_project(&options, &cancel, &|event| {
                let _ = on_progress.send(view_of(event));
            })
            .map(|film| FilmView {
                path: film.path.display().to_string(),
                duration: film.duration,
                scenes: film.scenes,
                frames: film.frames,
                reused_audio: film.reused_audio,
                reused_segments: film.reused_segments,
                subtitle_lines: film.subtitle_file.as_ref().map_or(0, |file| file.lines),
                subtitle_file: film
                    .subtitle_file
                    .map(|file| file.path.display().to_string()),
            })
            .map_err(StoppedView::from)
        }
    });

    let result = handle
        .await
        .map_err(|e| format!("the render thread failed: {e}"))?;

    if let (Ok(film), Ok(mut slot)) = (&result, session.film.lock()) {
        *slot = Some(PathBuf::from(&film.path));
    }
    result
}

/// Play the film this window just made, in whatever the system uses for MP4s.
///
/// **Takes no path.** The only file it can open is the one a render in this
/// window produced, which is why the capability file grants the shell no
/// filesystem scope at all: there is no argument here to point somewhere else.
#[tauri::command]
async fn open_film(app: tauri::AppHandle, session: State<'_, Session>) -> Result<(), String> {
    journalled("open_film", None, open_film_inner(app, session))
}

fn open_film_inner(app: tauri::AppHandle, session: State<'_, Session>) -> Result<(), String> {
    let film = session
        .film
        .lock()
        .ok()
        .and_then(|slot| slot.clone())
        .ok_or("no film has been made in this window yet")?;
    app.opener()
        .open_path(film.to_string_lossy(), None::<&str>)
        .map_err(|e| e.to_string())
}

/// Where this machine's activity CSV is, and whether anything is in it yet.
#[derive(Debug, Clone, Serialize)]
struct ActivityView {
    path: String,
    exists: bool,
    /// Bytes, so the window can say "empty" rather than opening nothing.
    size: u64,
}

/// The one CSV holding every event from every project (D-093).
#[tauri::command]
fn activity_log() -> Result<ActivityView, String> {
    let path = spoonstill_app::runs_index_path()
        .ok_or("this machine will not say where its config directory is")?;
    let size = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
    Ok(ActivityView {
        exists: path.exists(),
        size,
        path: path.display().to_string(),
    })
}

/// Open that CSV in whatever opens a CSV here, or show it in the file manager.
///
/// The path is **this program's**, resolved in Rust — the window names neither
/// a directory nor a file, so there is nothing here for a webview to point
/// somewhere else (D-085's rule, applied again).
#[tauri::command]
async fn open_activity_log(app: tauri::AppHandle, reveal: bool) -> Result<(), String> {
    journalled(
        "open_activity_log",
        None,
        open_activity_log_inner(app, reveal),
    )
}

fn open_activity_log_inner(app: tauri::AppHandle, reveal: bool) -> Result<(), String> {
    let path = spoonstill_app::runs_index_path()
        .ok_or("this machine will not say where its config directory is")?;
    if !path.exists() {
        return Err("nothing has been recorded yet — render something first".to_owned());
    }
    let target = if reveal {
        path.parent().unwrap_or(&path).to_path_buf()
    } else {
        path
    };
    app.opener()
        .open_path(target.to_string_lossy(), None::<&str>)
        .map_err(|e| e.to_string())
}

/// Show the open project in the system file manager. Also takes no path.
///
/// This and the three commands like it are `async` for one reason: a plain
/// command runs on the window's own thread, and Explorer can take a second or
/// more to answer `SHOpenFolderAndSelectItems` — a second in which the window
/// cannot redraw or take a click (D-233). The opener plugin's own commands are
/// `async` for the same reason.
#[tauri::command]
async fn reveal_project(app: tauri::AppHandle, session: State<'_, Session>) -> Result<(), String> {
    journalled("reveal_project", None, reveal_project_inner(app, session))
}

fn reveal_project_inner(app: tauri::AppHandle, session: State<'_, Session>) -> Result<(), String> {
    let root = session
        .root
        .lock()
        .ok()
        .and_then(|slot| slot.clone())
        .ok_or("no project is open")?;
    app.opener().reveal_item_in_dir(&root).map_err(|e| {
        // `reveal` wants something inside the folder on some platforms; the
        // folder itself is the fallback, and saying which failed is better
        // than a silent no-op — the bug this replaced was exactly that.
        let _ = app.opener().open_path(root.to_string_lossy(), None::<&str>);
        e.to_string()
    })
}

/// Ask a running render to stop (D-045: ask, wait, force — the ladder itself
/// lives at the process boundary, not here).
#[tauri::command]
fn cancel_render(active: State<'_, Active>) -> Result<bool, String> {
    let slot = active
        .0
        .lock()
        .map_err(|_| "the render state is poisoned")?;
    match slot.as_ref() {
        Some(cancel) => {
            cancel.request();
            Ok(true)
        }
        None => Ok(false),
    }
}

/// Ask whether a newer version has been published (D-218).
///
/// Takes no argument: where to ask, and whose signature to trust, are compiled
/// in. Always answers — "could not ask" is a view with a `problem` in it and a
/// time to ask again, because the page has to draw that too — and the outcome
/// is written down either way.
#[tauri::command]
async fn update_check(
    app: tauri::AppHandle,
    updates: State<'_, update::Updates>,
) -> Result<update::UpdateView, String> {
    let view = update::check(&app, &updates).await;
    let _ = journalled_said("update_check", None, view.said());
    Ok(view)
}

/// "Later": leave the dialog down for a day for this version (D-218).
#[tauri::command]
fn update_later(updates: State<'_, update::Updates>) {
    updates.later();
}

/// Install the version the last check found, and start it (D-218).
///
/// **Takes no argument**, for `open_film`'s reason: there is nothing here for a
/// page to point somewhere else. What is installed is the release the check
/// found, and only after its signature has been verified against the key this
/// build was compiled with.
///
/// Refused while a render is running. Installing ends this process, and a
/// render that has been going for two hours is not something to end on behalf
/// of a dialog — the refusal is here, in Rust, beside the render slot, rather
/// than left to a button the page is trusted to have disabled.
#[tauri::command]
async fn update_install(
    app: tauri::AppHandle,
    updates: State<'_, update::Updates>,
    active: State<'_, Active>,
    on_progress: Channel<update::Progress>,
) -> Result<(), update::Failure> {
    let outcome = update_install_inner(&updates, &active, on_progress).await;
    let _ = journalled(
        "update_install",
        None,
        outcome.clone().map_err(|failure| failure.said),
    );
    if outcome.is_ok() {
        // The new version is where the old one was; this process is still the
        // old one. Windows never reaches here — its installer has already
        // ended this process and starts the new one itself.
        app.restart();
    }
    outcome
}

async fn update_install_inner(
    updates: &update::Updates,
    active: &Active,
    on_progress: Channel<update::Progress>,
) -> Result<(), update::Failure> {
    // A poisoned lock is read as "a render may be running": the cautious
    // answer, to a question whose wrong answer ends somebody's render.
    let rendering = active.0.lock().map_or(true, |slot| slot.is_some());
    if rendering {
        return Err(update::Failure::refused(
            "A render is running, and installing would end it. Update when it has finished \
             — or stop it first.",
        ));
    }
    update::install(
        updates,
        |progress| {
            let _ = on_progress.send(progress);
        },
        |what| {
            spoonstill_app::Journal::for_surface(None)
                .record(&Event::info("update_install", what.to_owned()));
        },
    )
    .await
}

/// Open the page a build can be downloaded from by hand (D-218).
///
/// The way out when an update cannot install itself. The address is a
/// constant in Rust: the page asks for "the downloads page" and cannot say
/// which page that is.
#[tauri::command]
async fn open_releases(app: tauri::AppHandle) -> Result<(), String> {
    journalled(
        "open_releases",
        None,
        app.opener()
            .open_url(update::RELEASES_PAGE, None::<&str>)
            .map_err(|e| e.to_string()),
    )
}

/// The project named on the command line, if there was one.
///
/// `spoonstill-desktop /path/to/film` opens that folder at startup — which is
/// what a file manager's "Open With" passes, and what lets the window be
/// driven from a terminal like every other part of this program (D-010: if the
/// CLI cannot do it, it does not exist — the reverse is worth honouring too).
#[tauri::command]
fn initial_project() -> Option<String> {
    std::env::args()
        .nth(1)
        .filter(|argument| !argument.starts_with('-'))
        .filter(|argument| std::path::Path::new(argument).is_dir())
}

fn view_of(event: FilmEvent) -> ProgressView {
    match event {
        FilmEvent::Planned {
            scenes,
            jobs,
            audio_jobs,
            per_worker,
            limited_by_memory,
            encoder,
        } => ProgressView::Planned {
            scenes,
            jobs,
            audio_jobs,
            // Worded in Rust, not the webview: a page that divides bytes is a
            // second answer to a question this crate already answers (D-010).
            per_worker: spoonstill_app::capacity::gigabytes(per_worker),
            limited_by_memory,
            encoder,
        },
        FilmEvent::MemoryPressure(pressure) => ProgressView::MemoryPressure {
            jobs: pressure.jobs,
            needed: spoonstill_app::capacity::gigabytes(pressure.needed),
            budget: spoonstill_app::capacity::gigabytes(pressure.budget),
            fits: pressure.fits,
        },
        FilmEvent::Warned { detail } => ProgressView::Warned { detail },
        FilmEvent::Preparing { what, done, total } => ProgressView::Preparing {
            what: what.to_owned(),
            done,
            total,
        },
        FilmEvent::Audio {
            index,
            id,
            kind,
            duration,
            reused,
        } => ProgressView::Audio {
            index,
            id,
            source: kind.to_owned(),
            duration,
            reused,
        },
        FilmEvent::Segment {
            index,
            id,
            frames,
            duration,
            reused,
        } => ProgressView::Segment {
            index,
            id,
            frames,
            duration,
            reused,
        },
        FilmEvent::Workers { jobs } => ProgressView::Workers { jobs },
        FilmEvent::Retrying {
            index,
            id,
            detail,
            drawing,
        } => ProgressView::Retrying {
            index,
            id,
            detail,
            drawing,
        },
        // The row says it in a line; the whole of it comes with the render's
        // own answer, which is one `StoppedView` for all of them.
        FilmEvent::Failed { index, id, detail } => ProgressView::Failed {
            index,
            id,
            detail: detail.lines().next().unwrap_or_default().to_owned(),
        },
        FilmEvent::VoiceWaiting { seconds } => ProgressView::VoiceWaiting { seconds },
        FilmEvent::Joining { segments } => ProgressView::Joining { segments },
    }
}

/// A path relative to the project root when it is inside it — the grid is
/// unreadable at 500 rows of absolute paths.
fn relative(path: &std::path::Path, root: &std::path::Path) -> String {
    path.strip_prefix(root)
        .unwrap_or(path)
        .display()
        .to_string()
}

/// The name Windows puts in the title bar, the taskbar and Alt-Tab (D-160).
///
/// `tauri.conf.json` sets `title: ""` on purpose: `titleBarStyle: "Overlay"`
/// makes the macOS title bar transparent and the page draws its own header, so
/// a title string there would print twice. But `title_bar_style` is
/// `#[cfg(target_os = "macos")]` in the pinned `tauri-runtime-wry` (D-132), so
/// **Windows keeps its native title bar** — and an empty title left it blank,
/// with a nameless entry in the taskbar and in Alt-Tab.
///
/// Set here rather than in the config for the reason D-132 established: the
/// config is one value for both platforms, and this one has to differ. Checked
/// in `tauri-runtime-wry` rather than assumed — `TitleBarStyle::Overlay` maps to
/// `with_titlebar_transparent(true)` plus `with_fullsize_content_view(true)` and
/// **not** to `with_title_hidden(true)`, so a non-empty title in the config
/// would be drawn over the page's own header on macOS. This way that machine is
/// provably unchanged.
#[cfg(target_os = "windows")]
const WINDOW_TITLE: &str = "spoonstill";

fn main() {
    tauri::Builder::default()
        .setup(|_app| {
            // Windows only, and deliberately not an `else` — a platform this
            // project does not target (D-071) keeps whatever the config said.
            #[cfg(target_os = "windows")]
            {
                use tauri::Manager;
                if let Some(window) = _app.get_webview_window("main") {
                    let _ = window.set_title(WINDOW_TITLE);
                }
            }
            Ok(())
        })
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        // D-218. Registered for its Rust API only: the page is granted none of
        // this plugin's own commands (see `update.rs`).
        .plugin(tauri_plugin_updater::Builder::new().build())
        .manage(Active::default())
        .manage(Session::default())
        .manage(update::Updates::default())
        // Closing the window during a render asks it to stop, the same way the
        // Cancel button does (D-115). Without this the process simply ended
        // mid-encode: the CLI has had a signal ladder since D-045 and the
        // window had nothing, so every scene in flight left a `.partial` file
        // behind and the operator was told nothing.
        //
        // `request()` is cooperative and returns immediately — the pool stops
        // admitting work and each running FFmpeg is asked, then forced. The
        // close is **not** prevented: a window that refuses to shut is a worse
        // failure than a scene that has to be re-encoded, and every artifact is
        // written beside-then-renamed (D-042), so there is nothing half-written
        // for a caller to find.
        .on_window_event(|window, event| {
            if matches!(event, tauri::WindowEvent::CloseRequested { .. }) {
                use tauri::Manager;
                if let Some(active) = window.try_state::<Active>()
                    && let Ok(slot) = active.0.lock()
                    && let Some(cancel) = slot.as_ref()
                {
                    cancel.request();
                    // D-211: the process usually exits before the render can
                    // record that it was stopped, so the log ended mid-render
                    // with nothing to say why — twice in the Windows log.
                    let root = window
                        .try_state::<Session>()
                        .and_then(|session| session.root.lock().ok()?.clone());
                    spoonstill_app::Journal::for_surface(root.as_deref()).record(
                        &Event::warn("render_project", "window closed during a render").with(
                            "detail",
                            "the render was stopped; finished segments are kept, \
                                 so the next run resumes from them",
                        ),
                    );
                }
            }
        })
        .invoke_handler(tauri::generate_handler![
            initial_project,
            recent_projects,
            forget_project,
            app_settings,
            set_default_voice,
            set_chapter_cut,
            graphics_status,
            set_use_graphics,
            usage,
            voice_choice,
            activity_log,
            open_activity_log,
            install_tool,
            ffmpeg_status,
            create_project,
            add_media,
            chapter_cut,
            chapter_review,
            chapter_read,
            import_chapter,
            set_picture,
            fill_pictures,
            replace_pictures,
            remove_picture,
            move_picture,
            undo_picture,
            voices,
            preview_voice,
            resolve_output,
            provider_status,
            validate_project,
            set_narration,
            remove_scene,
            move_scene,
            subtitle_themes,
            cameras,
            artworks,
            voice_kit,
            output_formats,
            subtitle_preview,
            subtitle_motion,
            render_project,
            cancel_render,
            open_film,
            reveal_project,
            update_check,
            update_later,
            update_install,
            open_releases
        ])
        .run(tauri::generate_context!())
        .expect("the spoonstill window could not start");
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The window holds a folder and a file name in two boxes and this is the
    /// only thing that puts them back together, so it is the only thing that
    /// can refuse a name that would escape the folder the operator chose.
    /// What `subtitle_motion` sends is what the page reads: the file is what
    /// `scripts/ui-preview.mjs` plays through the page's own script (D-258).
    #[test]
    fn a_preview_that_plays_is_sent_as_the_page_reads_it() {
        use spoonstill_app::subtitles::{Motion, Preview, Shown};

        let picture = |width: u32, height: u32, grey: u8| Preview {
            width,
            height,
            rgba: [grey, grey, grey, 255].repeat((width * height) as usize),
        };
        let shown = |from, x, y, picture| Shown {
            from,
            x,
            y,
            picture,
        };
        let motion = Motion {
            bare: picture(2, 1, 9),
            fps: 10,
            frames: 12,
            shown: vec![
                shown(0, 0, 0, picture(0, 0, 0)),
                shown(2, -1, 3, picture(1, 1, 20)),
                shown(5, 2, 1, picture(1, 2, 30)),
                shown(8, 0, 0, picture(0, 0, 0)),
            ],
        };
        let sent: String = (motion_as_bytes(&motion).iter())
            .map(|byte| format!("{byte:02x}"))
            .collect();
        let read: String = include_str!("../tests/motion.hex")
            .split_whitespace()
            .collect();
        assert_eq!(sent, read);
    }

    /// Two pictures change places: each path holds the other one, whatever
    /// their names, sizes and dates, and the page has to be told (D-257).
    #[test]
    fn a_path_with_another_picture_on_it_is_another_version() {
        let dir = std::env::temp_dir().join(format!("spoonstill-version-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("a folder");
        let [one, four, aside] = ["001.png", "004.png", "aside"].map(|name| dir.join(name));
        std::fs::write(&one, "first").expect("a picture");
        std::fs::write(&four, "the fourth").expect("a picture");
        let before = [file_version(&one), file_version(&four)];
        assert_eq!(before, [file_version(&one), file_version(&four)]);

        for (from, to) in [(&one, &aside), (&four, &one), (&aside, &four)] {
            std::fs::rename(from, to).expect("a rename");
        }

        let [a, b] = before;
        assert_eq!([file_version(&one), file_version(&four)], [b, a]);
        assert_ne!(file_version(&one), file_version(&four));
        assert_eq!(file_version(&dir.join("missing")), "");
        std::fs::remove_dir_all(&dir).expect("cleaned");
    }

    #[test]
    fn a_name_that_is_a_path_is_refused() {
        let dir = std::env::temp_dir().display().to_string();
        for name in ["a/b.mp4", "..\\b.mp4", "../out.mp4", ".hidden.mp4", "  "] {
            assert!(
                resolve_output(dir.clone(), name.to_owned()).is_err(),
                "{name:?} should not be accepted as a file name"
            );
        }
    }

    /// A path is never trimmed (D-089).
    ///
    /// `~/Downloads/RANDOM vidoe ` — trailing space and all — is a folder a
    /// file manager will make and macOS will keep. Trimming it named a folder
    /// that does not exist, so `resolve_output` failed, so Render greyed out,
    /// on a real project with five valid scenes and nothing wrong with it.
    #[test]
    fn a_folder_whose_name_ends_in_a_space_is_still_that_folder() {
        let base = std::env::temp_dir().join(format!("spoonstill-d088-{}", std::process::id()));
        for folder in ["RANDOM vidoe ", " leading", "  both  "] {
            let dir = base.join(folder);
            std::fs::create_dir_all(&dir).expect("create the awkwardly named folder");

            let resolved = resolve_output(dir.display().to_string(), "film".to_owned())
                .unwrap_or_else(|e| panic!("{folder:?} should resolve, got {e}"));

            assert_eq!(
                PathBuf::from(&resolved),
                dir.join("film.mp4"),
                "the folder the operator chose is the folder the film lands in"
            );
        }
        std::fs::remove_dir_all(&base).ok();
    }

    /// The folder is not there, and the message has to make that *visible* —
    /// an unquoted path ending in a space reads like a path that should work.
    #[test]
    fn a_missing_folder_is_quoted_so_invisible_characters_are_visible() {
        let missing = std::env::temp_dir().join("spoonstill-no-such-folder ");
        std::fs::remove_dir_all(&missing).ok();
        let error = resolve_output(missing.display().to_string(), "film.mp4".to_owned())
            .expect_err("a folder that is not there cannot resolve");
        assert!(error.contains('"'), "{error}");
        assert!(error.ends_with("is not a folder"), "{error}");
    }

    /// A film is an MP4 and the operator who typed `holiday` meant
    /// `holiday.mp4` — not a file their player refuses to open.
    #[test]
    fn a_bare_name_gains_the_extension_it_was_always_going_to_have() {
        let dir = std::env::temp_dir();
        let resolved = resolve_output(dir.display().to_string(), "holiday".to_owned())
            .expect("the temp directory exists");
        assert_eq!(PathBuf::from(&resolved), dir.join("holiday.mp4"));

        // An extension the operator gave is theirs and is left alone.
        let kept = resolve_output(dir.display().to_string(), "holiday.mov".to_owned())
            .expect("the temp directory exists");
        assert!(kept.ends_with("holiday.mov"), "{kept}");
    }

    /// A folder that is not there is a sentence now rather than a failure forty
    /// minutes into a render (D-002).
    #[test]
    fn a_folder_that_is_not_there_is_named() {
        let missing = std::env::temp_dir().join("spoonstill-no-such-folder-9d2f1");
        let error = resolve_output(missing.display().to_string(), "out.mp4".to_owned())
            .expect_err("the folder does not exist");
        assert!(error.contains("is not a folder"), "{error}");

        let error =
            resolve_output(String::new(), "out.mp4".to_owned()).expect_err("no folder was chosen");
        assert!(error.contains("choose a folder"), "{error}");
    }

    /// D-250. The screen is handed the sentence and the evidence apart, and the
    /// log keeps all of it.
    #[test]
    fn a_failed_render_is_a_sentence_with_its_evidence_apart() {
        use spoonstill_app::FilmError;

        let command = "/opt/homebrew/bin/ffmpeg -i 012.png";
        let view = StoppedView::from(FilmError::Render {
            failures: vec![spoonstill_app::SceneFailure {
                index: 11,
                id: "012".to_owned(),
                detail: format!("ffmpeg exited 244: out of memory\n  {command}\n  | a line"),
            }],
            not_started: 0,
        });
        assert_eq!(
            view.said,
            "1 scene failed to render:\n  scene 012: ffmpeg exited 244: out of memory"
        );
        assert!(view.detail.contains(command) && view.detail.contains("| a line"));
        assert_eq!(view.to_string(), view.detail);

        // Nothing to fold away is nothing to unfold.
        let view = StoppedView::from(FilmError::Cancelled);
        assert!(view.detail.is_empty());
        assert_eq!(view.to_string(), view.said);
    }

    /// D-115. The window's render slot is released on every exit path.
    ///
    /// It used to be released by a statement after `handle.await?`, and a
    /// panic in the render thread makes that `?` return — so the slot stayed
    /// claimed and the window refused every later render with "a render is
    /// already running in this window" until the app was restarted.
    #[test]
    fn the_render_slot_is_released_even_when_the_render_panics() {
        let active = Active::default();

        // Held: a second claim is refused, which is the behaviour that must
        // survive the fix rather than be traded away for it.
        let first = ActiveRender::claim(&active, Cancel::new()).expect("claims");
        assert!(
            ActiveRender::claim(&active, Cancel::new()).is_err(),
            "two renders at once in one window"
        );
        drop(first);
        assert!(active.0.lock().unwrap().is_none(), "not released on drop");

        // Unwound past: the guard still runs.
        let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _claim = ActiveRender::claim(&active, Cancel::new()).expect("claims");
            panic!("the render thread died");
        }));
        assert!(panicked.is_err(), "the panic should have propagated");
        assert!(
            active.0.lock().unwrap().is_none(),
            "a panicked render left the window believing one was still running"
        );

        // So the next render can start, which is the whole point.
        let after = ActiveRender::claim(&active, Cancel::new()).expect("claims after a panic");
        drop(after);
    }

    /// Closing the window during a render asks it to stop (D-115).
    ///
    /// The handler itself needs a running Tauri window, so what is asserted
    /// here is the part that is ours: the slot a `CloseRequested` reaches
    /// carries a live `Cancel`, and requesting it is observable. Without the
    /// slot holding a cancel there would be nothing for the handler to call.
    #[test]
    fn an_active_render_can_be_cancelled_through_the_slot() {
        let active = Active::default();
        let cancel = Cancel::new();
        let _claim = ActiveRender::claim(&active, cancel.clone()).expect("claims");

        assert!(!cancel.is_requested(), "nothing has asked it to stop yet");
        // Exactly what the close handler and `cancel_render` both do.
        if let Some(held) = active.0.lock().unwrap().as_ref() {
            held.request();
        }
        assert!(
            cancel.is_requested(),
            "the cancel in the slot is not the one the render is watching"
        );
    }

    /// D-127. A command that writes acts on the project this window has open,
    /// not on a path the page named.
    ///
    /// `open_film` and `reveal_project` have taken no path since D-086, for the
    /// reason written beside `Session`. The four commands that *rearrange the
    /// operator's folder* — remove, move, edit a narration, copy media in —
    /// took `root: String` straight from the webview, so the rule covered the
    /// two that open a file and not the ones that move photographs.
    #[test]
    fn a_command_that_writes_is_bound_to_the_project_that_is_open() {
        let dir = std::env::temp_dir().join(format!("spoonstill-bound-{}", std::process::id()));
        let other = dir.join("somebody-elses-project");
        let open = dir.join("the-open-project");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&other).expect("scratch");
        std::fs::create_dir_all(&open).expect("scratch");

        let session = Session::default();

        // Nothing open: every write is refused, rather than acting on whatever
        // the page happened to send.
        let error =
            project_root(&session, &open.display().to_string()).expect_err("no project is open");
        assert!(error.contains("no project is open"), "{error}");

        *session.root.lock().unwrap() = Some(open.clone());

        // The project that is open, named the way the page names it.
        assert_eq!(
            project_root(&session, &open.display().to_string()).expect("the open project"),
            open
        );

        // Any other folder is refused, which is the whole point.
        let error = project_root(&session, &other.display().to_string())
            .expect_err("another project must be refused");
        assert!(
            error.contains("not the project this window has open"),
            "{error}"
        );

        // And a path that resolves to the same folder by another spelling is
        // the same project — a page is not wrong for saying `./x` where Rust
        // remembered `/tmp/x`.
        let spelled = open.join("..").join("the-open-project");
        assert_eq!(
            project_root(&session, &spelled.display().to_string()).expect("same folder"),
            open
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// D-233. The user's log held eighteen reads of one 720-scene folder
    /// finishing within a second: each click on a folder slow to open started
    /// a full read beside the others, and nine at once measured 95 s against
    /// 14 s for one. A read now waits for the one before it; one of the same
    /// folder is left to finish, one of another folder is stopped.
    #[test]
    fn reads_take_turns_and_a_read_of_a_folder_left_behind_is_stopped() {
        let session = std::sync::Arc::new(Session::default());
        let first = std::path::Path::new("C:/films/first");
        let (first_cancel, turn) = session.take_read_turn(first);

        let (sent, waited) = std::sync::mpsc::channel();
        let same = std::sync::Arc::clone(&session);
        let second = std::thread::spawn(move || {
            let (cancel, _turn) = same.take_read_turn(std::path::Path::new("C:/films/first"));
            sent.send(cancel.is_requested())
                .expect("the test is listening");
        });
        assert!(
            waited
                .recv_timeout(std::time::Duration::from_millis(300))
                .is_err(),
            "a second read of the folder started while the first still had the turn"
        );
        assert!(
            !first_cancel.is_requested(),
            "a read of the same folder was stopped"
        );
        drop(turn);
        assert_eq!(
            waited.recv_timeout(std::time::Duration::from_secs(5)),
            Ok(false)
        );
        second.join().expect("the second read finished");

        let (left_behind, turn) = session.take_read_turn(first);
        let other = std::sync::Arc::clone(&session);
        let third = std::thread::spawn(move || {
            drop(other.take_read_turn(std::path::Path::new("C:/films/second")));
        });
        let stopped = std::time::Instant::now();
        while !left_behind.is_requested() {
            assert!(
                stopped.elapsed() < std::time::Duration::from_secs(5),
                "opening another folder did not stop the read of this one"
            );
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        drop(turn);
        third.join().expect("the read of the other folder finished");
    }

    /// D-210, from the Mac's log of 2026-10-22: the open project's folder was
    /// renamed in Finder, and the next drop was refused with "… is not a
    /// folder". Every command that writes says what happened instead — and
    /// does nothing, including not re-creating the old folder.
    #[test]
    fn a_project_renamed_while_open_is_named_as_moved_not_as_not_a_folder() {
        let dir = std::env::temp_dir().join(format!("spoonstill-moved-{}", std::process::id()));
        let open = dir.join("ch 1-50");
        let renamed = dir.join("ch 1-5");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&open).expect("scratch");

        let session = Session::default();
        *session.root.lock().unwrap() = Some(open.clone());
        std::fs::rename(&open, &renamed).expect("rename, as Finder would");

        let error =
            project_root(&session, &open.display().to_string()).expect_err("the folder is gone");
        assert!(error.contains("is no longer there"), "{error}");
        assert!(
            error.contains("open the project from where it is now"),
            "{error}"
        );
        assert!(!error.ends_with("is not a folder"), "{error}");
        assert!(!open.exists(), "nothing re-created the old folder");

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// D-156. Making a project opens it, so the first thing done in a brand-new
    /// folder is not refused.
    ///
    /// `create_project` returned a path and told `Session` nothing, while every
    /// command that writes asks `Session` which project this window has open
    /// (D-127). So "New project" then dropping photographs onto the empty
    /// screen — the whole of what an operator does first — failed with "no
    /// project is open in this window", on the one screen that offers nothing
    /// else to do. Opening the same folder afterwards fixed it, which is why it
    /// read as intermittent.
    #[test]
    fn making_a_project_opens_it() {
        let dir = std::env::temp_dir().join(format!("spoonstill-made-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let made = dir.join("a brand new project");

        let session = Session::default();

        // Nothing is open before the folder is made, and that is correct.
        assert!(project_root(&session, &made.display().to_string()).is_err());

        let root = tauri::async_runtime::block_on(create_project_inner(
            &session,
            made.display().to_string(),
        ))
        .expect("the folder is made");

        // What `add_media` asks the moment a photograph is dropped in. Asked
        // with the path the page was handed, which is the path Rust returned.
        assert_eq!(
            project_root(&session, &root).expect("the window is open on the project it just made"),
            PathBuf::from(&root)
        );

        // And the drop itself — the reported sequence, end to end, with only
        // the webview left out. `add_media` copies and pairs; it spawns
        // nothing, so this runs on a machine with no FFmpeg like the rest.
        let source = dir.join("from the camera");
        std::fs::create_dir_all(&source).expect("scratch");
        let photograph = source.join("DSC_0001.jpg");
        std::fs::write(&photograph, b"stands in for a photograph").expect("scratch");

        let report = tauri::async_runtime::block_on(add_media_inner(
            &session,
            root.clone(),
            vec![photograph.display().to_string()],
        ))
        .expect("a photograph dropped onto a brand-new project");
        assert_eq!(report.rows.len(), 1, "the drop copied nothing in");
        assert!(
            made.join("001.jpg").is_file(),
            "the photograph is not in the project"
        );

        // A refused path is not adopted: the window stays open on the project
        // it has, rather than pointing at one that was never made.
        let not_a_folder = dir.join("a file, not a folder");
        std::fs::write(&not_a_folder, b"text").expect("scratch");
        assert!(
            tauri::async_runtime::block_on(create_project_inner(
                &session,
                not_a_folder.display().to_string()
            ))
            .is_err()
        );
        assert_eq!(
            project_root(&session, &root).expect("still the project that was made"),
            PathBuf::from(&root)
        );

        // D-224. A folder that already holds pictures is opened, not refused —
        // the operator chose their own folder under "New project" — and the
        // window is then open on it, exactly as "Open" would leave it. D-080's
        // rule still holds: nothing is made on top of it.
        let elsewhere = dir.join("somebody elses photographs");
        std::fs::create_dir_all(&elsewhere).expect("scratch");
        std::fs::write(elsewhere.join("001.jpg"), b"not really a photograph").expect("scratch");
        let opened = tauri::async_runtime::block_on(create_project_inner(
            &session,
            elsewhere.display().to_string(),
        ))
        .expect("a folder of pictures opens");
        assert_eq!(PathBuf::from(&opened), elsewhere);
        assert_eq!(
            project_root(&session, &opened).expect("the window is open on it"),
            elsewhere
        );
        let held: Vec<_> = std::fs::read_dir(&elsewhere)
            .expect("listed")
            .filter_map(Result::ok)
            .map(|e| e.file_name())
            .collect();
        assert_eq!(
            held,
            vec![std::ffi::OsString::from("001.jpg")],
            "nothing was made in it"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// D-218. An update is not installed over a running render.
    ///
    /// Installing ends this process. A render that has been going for two
    /// hours is ended with it, and the refusal therefore lives beside the
    /// render slot rather than in a button the page is trusted to have
    /// disabled. The refusal also has to come **before** the question of
    /// whether there is anything to install — with a render running, "nothing
    /// to install" would be the wrong thing to have said.
    #[test]
    fn an_update_is_not_installed_over_a_running_render() {
        let updates = update::Updates::default();
        let progress = || Channel::<update::Progress>::new(|_| Ok(()));

        let rendering = Active::default();
        let _claim = ActiveRender::claim(&rendering, Cancel::new()).expect("a render starts");
        let refused =
            tauri::async_runtime::block_on(update_install_inner(&updates, &rendering, progress()))
                .expect_err("an install during a render");
        assert!(
            refused.said.contains("A render is running"),
            "{}",
            refused.said
        );
        assert!(
            !refused.by_hand,
            "the downloads page is not the answer to a render"
        );

        // With nothing rendering it gets as far as the next question, which
        // here is that no check has found anything.
        let idle = Active::default();
        let refused =
            tauri::async_runtime::block_on(update_install_inner(&updates, &idle, progress()))
                .expect_err("nothing was found to install");
        assert!(
            refused.said.contains("no newer version"),
            "{}",
            refused.said
        );
    }

    /// D-217, the reported sequence through the window's own command, with
    /// only the webview left out: the pictures first, then the narration that
    /// was already recorded and the lines that were already written.
    ///
    /// On 2026-11-29 that ended with 280 scenes marked SILENT and nothing in
    /// the window to say why, because the second and third drops found "no
    /// photo to pair with" — the photographs were already in the project and
    /// pairing only looked inside the drop.
    #[test]
    fn narration_added_after_the_pictures_reaches_their_scenes() {
        let dir = std::env::temp_dir().join(format!("spoonstill-late-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let session = Session::default();
        let root = tauri::async_runtime::block_on(create_project_inner(
            &session,
            dir.join("Samir").display().to_string(),
        ))
        .expect("the folder is made");
        let project = PathBuf::from(&root);

        // The reporter's own layout: pictures counted `1.jpg`, recordings and
        // lines counted `001.mp3` and `001.txt`, each kind in its own folder.
        let file = |name: &str, bytes: &[u8]| {
            let path = dir.join(name);
            std::fs::create_dir_all(path.parent().expect("a folder")).expect("scratch");
            std::fs::write(&path, bytes).expect("scratch");
            path.display().to_string()
        };
        let add = |files: Vec<String>| {
            tauri::async_runtime::block_on(add_media_inner(&session, root.clone(), files))
                .expect("the drop")
        };

        let pictures = add(vec![
            file("image 1-5/1.jpg", b"j"),
            file("image 1-5/2.jpg", b"j"),
        ]);
        assert_eq!(pictures.rows.len(), 2);

        // A whole folder, the way it is dropped — `.DS_Store` and all.
        file("Audio 1-5/001.mp3", b"first");
        file("Audio 1-5/002.mp3", b"second");
        file("Audio 1-5/.DS_Store", b"finder");
        let recordings = add(vec![dir.join("Audio 1-5").display().to_string()]);
        assert_eq!(recordings.orphans, 0, "{}", recordings.summary);
        assert_eq!(
            recordings.summary,
            "2 recordings added to the scenes they are named for, 1 skipped"
        );
        assert_eq!(
            std::fs::read(project.join("002.mp3")).expect("on scene 002"),
            b"second"
        );

        // And picked in the dialog, which hands over files rather than a folder.
        let lines = add(vec![
            file("ch 1-5/001.txt", b"one"),
            file("ch 1-5/002.txt", b"two"),
        ]);
        assert_eq!(lines.orphans, 0, "{}", lines.summary);
        assert_eq!(
            lines.summary,
            "2 captions added to the scenes they are named for"
        );
        assert!(project.join("001.txt").is_file());

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A scratch project with one scene whose photograph is **not a
    /// photograph**, and a `Session` open on it.
    ///
    /// The fake image is the instrument, not a shortcut: a probing read
    /// refuses it, drops the scene and cannot find it by id, while a
    /// probe-free read keeps it. That is what makes the test below
    /// discriminating without counting processes or touching the environment.
    fn open_project_with_a_fake_photograph(name: &str) -> (PathBuf, Session) {
        let dir = std::env::temp_dir().join(format!(
            "spoonstill-narration-{name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("scratch");
        std::fs::write(dir.join("001.jpg"), b"stands in for a photograph").expect("scratch");
        std::fs::write(dir.join("002.jpg"), b"stands in for a photograph").expect("scratch");

        let session = Session::default();
        let root = std::fs::canonicalize(&dir).expect("the folder exists");
        *session.root.lock().expect("a fresh lock") = Some(root.clone());
        (root, session)
    }

    /// D-182. Saving one line reads the project's shape and nothing else.
    ///
    /// **The photographs here are text files**, so a probing read refuses
    /// both and `project.scenes` comes back empty — the save would then fail
    /// with *"there is no scene 001"*. It succeeds, which says no probe ran.
    /// Swapping `SkipProbe` for `ProbeCheck` fails this test verbatim, and
    /// has been seen to.
    ///
    /// That the scene is *editable at all* is a property worth keeping on its
    /// own: an operator fixing a project whose photograph is broken must not
    /// be blocked from writing what that scene should say.
    ///
    /// **On a machine with no `ffprobe` this test passes either way**, because
    /// `probes` is then false and every extension is believed. Said out loud
    /// rather than left to be discovered; every CI leg here renders real
    /// media, so every CI leg has FFmpeg.
    #[test]
    fn saving_a_narration_reads_the_shape_and_probes_nothing() {
        let (root, session) = open_project_with_a_fake_photograph("no-probe");
        let path = root.display().to_string();

        let edited = tauri::async_runtime::block_on(set_narration_inner(
            &session,
            path.clone(),
            "001".to_owned(),
            "  What this scene says.  ".to_owned(),
        ))
        .expect("a narration saved against an unreadable photograph")
        .expect("the row that changed");

        // Trimmed on the way to disk, and the row says what the file says.
        assert_eq!(
            std::fs::read_to_string(root.join("001.txt")).unwrap(),
            "What this scene says."
        );
        assert_eq!(edited.source, "tts");
        assert_eq!(edited.narration, "What this scene says.");
        assert!(!edited.voice.is_empty(), "a spoken scene names its voice");
        assert_eq!(
            edited.seconds, None,
            "a spoken scene's length is measured at render time (D-021), never declared"
        );
        assert_eq!(edited.caption, "What this scene says.");

        // And the other scene is untouched — the save wrote one file.
        assert!(!root.join("002.txt").exists());

        let _ = std::fs::remove_dir_all(&root);
    }

    /// Emptying it puts the scene back to silent, and removes the file rather
    /// than writing a blank one (D-050).
    #[test]
    fn emptying_a_narration_makes_the_scene_silent_again() {
        let (root, session) = open_project_with_a_fake_photograph("emptied");
        let path = root.display().to_string();
        std::fs::write(root.join("001.txt"), "something to remove").expect("scratch");

        let edited = tauri::async_runtime::block_on(set_narration_inner(
            &session,
            path,
            "001".to_owned(),
            "   ".to_owned(),
        ))
        .expect("a narration emptied")
        .expect("the row that changed");

        assert!(
            !root.join("001.txt").exists(),
            "a blank narration must remove the file, not write an empty one"
        );
        assert_eq!(edited.source, "silent");
        assert_eq!(edited.narration, "");
        assert_eq!(edited.caption, "");
        assert!(
            edited.seconds.is_some(),
            "a silent scene's length is declared, and the row has to show it"
        );

        let _ = std::fs::remove_dir_all(&root);
    }

    /// An id the folder does not have is refused rather than written.
    ///
    /// Unreachable from the grid, which can only send an id off a row it drew
    /// — and reachable from a webview, which is what the check is for. Without
    /// it the write succeeds and leaves a `NNN.txt` that pairs with nothing,
    /// surfacing later as an unpaired narration with no trace of where it came
    /// from.
    #[test]
    fn a_scene_the_folder_does_not_have_is_refused() {
        let (root, session) = open_project_with_a_fake_photograph("unknown-id");
        let path = root.display().to_string();

        let error = tauri::async_runtime::block_on(set_narration_inner(
            &session,
            path,
            "409".to_owned(),
            "words for a scene that is not there".to_owned(),
        ))
        .expect_err("an unknown scene");

        assert!(error.contains("409"), "{error}");
        assert!(
            !root.join("409.txt").exists(),
            "a refused save wrote the file anyway"
        );

        let _ = std::fs::remove_dir_all(&root);
    }

    /// And the five fields are read off the spec the same way the grid reads
    /// them, which is the claim `validate_project` now depends on.
    ///
    /// A supplied recording is the case that catches a wrong rule: a `.txt`
    /// beside it is that scene's **caption**, not its narration (D-106), so
    /// the badge must stay `file` and the narration must stay empty.
    #[test]
    fn a_recording_with_words_beside_it_is_captioned_not_narrated() {
        let (root, session) = open_project_with_a_fake_photograph("captioned");
        std::fs::write(root.join("001.wav"), b"stands in for a recording").expect("scratch");
        let path = root.display().to_string();

        let edited = tauri::async_runtime::block_on(set_narration_inner(
            &session,
            path,
            "001".to_owned(),
            "what the recording says".to_owned(),
        ))
        .expect("saved")
        .expect("the row that changed");

        assert_eq!(edited.source, "file", "a scene with a recording is `file`");
        assert_eq!(
            edited.narration, "",
            "the words belong to the caption, not to a provider"
        );
        assert_eq!(edited.caption, "what the recording says");

        let _ = std::fs::remove_dir_all(&root);
    }
}
