//! Edge TTS — Microsoft's neural voices, through the maintained `edge-tts`
//! command line tool.
//!
//! ## Why a subprocess rather than a Rust client
//!
//! D-023 already decided what Edge TTS *is* here: the internal and development
//! provider, free, never load-bearing in a sold build, because it speaks to a
//! reverse-engineered endpoint. That endpoint moves — it has an anti-abuse
//! token derived from a clock skew and a shared secret, and it has changed
//! more than once. Reimplementing it in Rust would mean owning a protocol whose
//! specification is "whatever Edge does this month", and shipping a build that
//! stops working on a Tuesday.
//!
//! `edge-tts` is the Python implementation that tracks those changes and is
//! already installed on the machines that want this provider. So this module
//! spawns it — through `spoonstill_media::command`, the one place a process is
//! spawned (D-011), which means argument vectors, a timeout, retained stderr
//! and a paste-ready command line for the diagnostics bundle, all for free.
//!
//! A provider that speaks HTTP itself, as ElevenLabs will, implements the same
//! trait and needs none of this.
//!
//! ## The text goes in a file, never in an argument
//!
//! `edge-tts` takes either `--text` or `--file`. This module always uses
//! `--file`, for three reasons, in increasing order of importance:
//!
//! 1. A paragraph can exceed the operating system's argument length limit.
//! 2. Arguments are visible to every process on the machine through `ps`.
//! 3. **The command line is logged** (D-016) and lands in the bundle the
//!    operator sends us. Their script is their content; it does not belong in
//!    our diagnostics, and the only reliable way to keep it out is for it never
//!    to be an argument.
//!
//! ## A network call in the middle of a 500-line batch (D-094)
//!
//! Everything else this program does is local and deterministic. This is the
//! one step that crosses a network, and it is the step that will fail while
//! nobody is watching. So the failure is **classified before it is reported**:
//! a dropped socket is tried again with a growing pause, and a line the service
//! will never speak — a bad voice, a line of only punctuation — is reported
//! immediately rather than three times slowly. `still render` at n=500 makes
//! that difference twenty-five minutes wide.
//!
//! The three facts the behaviour here is built on, all measured on this machine
//! on 2026-08-26 against `edge-tts 7.2.8`:
//!
//! - A short line takes about 0.6 s; **5 980 characters took 37.6 s** — about
//!   6.3 ms per character. A fixed 90 s ceiling therefore refuses a long
//!   paragraph on a slow link while calling it "the network is gone", which is
//!   why the ceiling is now derived from the length of the line.
//! - Every failure mode puts a **Python exception on the last line of stderr**
//!   and exits non-zero. `NoAudioReceived` and `ValueError: Invalid voice` are
//!   permanent; anything from `aiohttp` or a websocket is not.
//! - **Speaking one line twice does not produce the same bytes.** Two runs of
//!   the same text and voice gave files of identical length that differed in
//!   5 916 bytes. Nothing downstream depends on those bytes being stable —
//!   duration is measured, not assumed (D-021) — but it is why the raw speech
//!   cache of D-084 is load-bearing rather than an optimization: re-speaking a
//!   line is not a no-op.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Duration;

use spoonstill_media::atomic;
use spoonstill_media::command::{Cancel, FfmpegCommand};
use spoonstill_media::tools::{describe_failure, locate};

use crate::pace::{Gate, Pace};
use crate::{Availability, Provider, Remedy, Request, Spoken, TtsError, Voice, opening, together};

/// How long to let a package manager run. Installing pulls a dependency tree
/// over a network, so this is minutes rather than seconds.
const INSTALL_TIMEOUT: Duration = Duration::from_secs(300);

/// The package managers to try, in the order that works most often.
///
/// `pipx` first because it is the one that does not fight a system Python;
/// `brew` next on macOS; a `--user` pip last, which is the advice that fails on
/// a modern Homebrew Python and is therefore the fallback rather than the lead.
#[cfg(target_os = "macos")]
const INSTALLERS: &[(&str, &[&str])] = &[
    ("pipx", &["install", "edge-tts"]),
    ("brew", &["install", "edge-tts"]),
    (
        "python3",
        &["-m", "pip", "install", "--user", "--upgrade", "edge-tts"],
    ),
];

/// Windows has no Homebrew, and its Python is not externally managed, so a
/// plain `pip --user` is the normal answer rather than the last resort.
#[cfg(not(target_os = "macos"))]
const INSTALLERS: &[(&str, &[&str])] = &[
    ("pipx", &["install", "edge-tts"]),
    (
        "python",
        &["-m", "pip", "install", "--user", "--upgrade", "edge-tts"],
    ),
    (
        "python3",
        &["-m", "pip", "install", "--user", "--upgrade", "edge-tts"],
    ),
    // The python.org launcher, which its installer puts in a folder of its own
    // and which is the one Python spelling that survives a damaged `PATH`
    // being found by `tools::locate` (D-191).
    (
        "py",
        &[
            "-3",
            "-m",
            "pip",
            "install",
            "--user",
            "--upgrade",
            "edge-tts",
        ],
    ),
];

/// The Pythons that can make the private copy, in order (D-207).
///
/// Homebrew's first on macOS because it is current; Apple's `/usr/bin/python3`
/// is reached through `locate` after it, and is old but able to make a venv.
#[cfg(target_os = "macos")]
const PYTHONS: &[(&str, &[&str])] = &[
    ("/opt/homebrew/bin/python3", &[]),
    ("/usr/local/bin/python3", &[]),
    ("python3", &[]),
];

#[cfg(target_os = "windows")]
const PYTHONS: &[(&str, &[&str])] = &[("python", &[]), ("py", &["-3"]), ("python3", &[])];

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
const PYTHONS: &[(&str, &[&str])] = &[("python3", &[])];

/// The folder Install puts this application's own copy of `edge-tts` in
/// (D-207): a Python virtual environment beside `runs.csv`.
///
/// A copy a package manager owns is updated when that package manager says so,
/// and on 2026-10-15 Homebrew's `edge-tts` was 7.2.7 while Microsoft refused
/// everything older than 7.3 — so "update the tool" had no answer on a machine
/// whose copy came from Homebrew. A venv this application owns is updated by
/// this application, from PyPI, the moment Install is pressed.
#[must_use]
pub fn private_root() -> Option<PathBuf> {
    spoonstill_state::runs::config_dir().map(|dir| dir.join("edge-tts"))
}

/// A program inside a virtual environment, spelled the way the platform lays
/// one out.
fn in_venv(root: &Path, program: &str) -> PathBuf {
    if cfg!(windows) {
        root.join("Scripts").join(format!("{program}.exe"))
    } else {
        root.join("bin").join(program)
    }
}

/// The private copy, when there is one that can still start.
///
/// `exists()` follows links, so a venv whose interpreter was removed from
/// under it — a Homebrew Python upgraded from 3.12 to 3.13 — answers `false`
/// here and the package manager's copy is used instead, rather than a broken
/// copy being preferred over a working one. No process is spawned: this runs
/// every time a provider is built.
fn usable_private_copy(root: &Path) -> Option<PathBuf> {
    let program = in_venv(root, PROGRAM);
    (program.is_file() && in_venv(root, "python").exists()).then_some(program)
}

/// Make or refresh the private copy, and say what ran (D-207).
///
/// Always asks pip for the **newest** `edge-tts`, so pressing Install on a
/// working-but-stale copy is the update a 403 asks for. A venv whose
/// interpreter has gone is rebuilt once rather than reported.
fn install_private(root: &Path) -> Result<String, String> {
    let mut tried: Vec<String> = Vec::new();
    for attempt in 0..2 {
        if !in_venv(root, "python").exists() {
            // A venv left half-made, or one whose interpreter has gone, is
            // replaced whole: `python -m venv` over it keeps the dead links.
            if root.exists() {
                std::fs::remove_dir_all(root)
                    .map_err(|e| format!("could not clear {}: {e}", root.display()))?;
            }
            make_venv(root, &mut tried)?;
        }
        let mut command = FfmpegCommand::new(in_venv(root, "python"));
        command.args([
            "-m",
            "pip",
            "install",
            "--upgrade",
            "--disable-pip-version-check",
            "--quiet",
            "edge-tts",
        ]);
        let shown = command.display();
        match command.spawn().and_then(|c| c.wait_until(INSTALL_TIMEOUT)) {
            Ok(finished) if finished.status.success() => return Ok(shown),
            Ok(finished) => tried.push(format!(
                "`{shown}` exited {}: {}",
                finished.status.code().unwrap_or(-1),
                last_line(&finished.stderr)
            )),
            Err(error) => tried.push(describe_failure("python", &error)),
        }
        if attempt == 0 {
            // One rebuild: whatever pip's failure was, a fresh venv is the
            // cheapest thing that could clear it.
            let _ = std::fs::remove_dir_all(root);
        }
    }
    Err(tried.join("; "))
}

/// Create the virtual environment with the first Python that can.
fn make_venv(root: &Path, tried: &mut Vec<String>) -> Result<(), String> {
    if let Some(parent) = root.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("could not create {}: {e}", parent.display()))?;
    }
    for (program, prefix) in PYTHONS {
        let path = if Path::new(program).is_absolute() {
            if !Path::new(program).is_file() {
                continue;
            }
            PathBuf::from(program)
        } else {
            locate(program)
        };
        let mut command = FfmpegCommand::new(path);
        command.args(*prefix).args(["-m", "venv"]).arg(root);
        let shown = command.display();
        match command.spawn().and_then(|c| c.wait_until(INSTALL_TIMEOUT)) {
            Ok(finished) if finished.status.success() => return Ok(()),
            Ok(finished) => tried.push(format!(
                "`{shown}` exited {}: {}",
                finished.status.code().unwrap_or(-1),
                last_line(&finished.stderr)
            )),
            Err(error) => tried.push(describe_failure(program, &error)),
        }
        // The next Python starts from nothing, not from this one's half.
        let _ = std::fs::remove_dir_all(root);
    }
    Err(tried.join("; "))
}

/// Which `edge-tts` runs when nobody has named one: this application's own
/// copy when Install has made one that can start, else whatever the package
/// managers put on the machine (D-207, D-104).
fn default_program() -> PathBuf {
    private_root()
        .and_then(|root| usable_private_copy(&root))
        .unwrap_or_else(|| locate(PROGRAM))
}

/// The last thing a failing tool said, which is the part that names the cause.
///
/// A Python traceback is twenty lines of our own irrelevance and one line of
/// diagnosis, and the diagnosis is always last. Package managers print pages;
/// an error box holds a sentence.
fn last_line(stderr: &str) -> String {
    stderr
        .lines()
        .rev()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("no output")
        .to_owned()
}

/// Environment override for the `edge-tts` binary. Development convenience,
/// and the hook a packaged build would use — same shape as
/// `spoonstill_media::tools` (D-012: no auto-download, no candidate search).
pub const EDGE_TTS_ENV: &str = "SPOONSTILL_EDGE_TTS";

/// The command this provider runs, before it is located on a machine.
const PROGRAM: &str = "edge-tts";

/// The name used in `project.yaml`.
pub const ID: &str = "edge";

/// What an operator needs when the tool is not there. One constructor, so the
/// pre-flight check, a failed render and the window all say the same thing.
///
/// This used to be a single string, and it was the sentence that made D-105
/// necessary:
///
/// ```text
/// `edge-tts` is not on this machine. Install it with `pip install edge-tts`
/// (or `brew install edge-tts`), press Install in Settings, or point
/// SPOONSTILL_EDGE_TTS at it.
/// ```
///
/// Four instructions, three needing a terminal, one an environment variable,
/// shown on the Voice screen above an empty list with no button within reach.
/// It is now a plain sentence, a tool id the window turns into an Install
/// button *on that same screen*, and the path we tried kept as detail.
fn how_to_install(program: &Path) -> Remedy {
    Remedy::installable(
        "Spoonstill needs a small program called edge-tts to read your written lines \
         aloud, and it is not installed yet. Press Install and it will be fetched for \
         you — it takes about a minute and needs no account.",
        ID,
        format!(
            "tried {}; set {EDGE_TTS_ENV} to name a different one",
            program.display()
        ),
    )
}

/// Whether `program` can be run right now, and what to say if it cannot.
///
/// A free function rather than a method because [`Provider::install`] has to
/// ask it about a path that is **not** `self.program`: the binary it just
/// fetched did not exist when this provider was built, so the located path is
/// stale by exactly the amount that matters (D-104).
fn availability_of(program: &Path) -> Availability {
    let mut command = FfmpegCommand::new(program);
    command.arg("--version");
    match command.spawn().and_then(|c| c.wait_until(LIMIT_VERSION)) {
        Ok(finished) if finished.status.success() => {
            keep_version(program, said_by(&finished));
            Availability::Ready
        }
        // Present but not runnable — a half-finished install, a Python that
        // moved out from under its shim. Still installable: re-running the
        // package manager is exactly the fix, and it is still one button.
        Ok(finished) => Availability::Missing(Remedy::installable(
            "The edge-tts program is on this machine but will not run — its install \
             looks incomplete. Press Install to repair it.",
            ID,
            format!(
                "`{} --version` failed: {}",
                program.display(),
                last_line(&finished.stderr)
            ),
        )),
        Err(_) => Availability::Missing(how_to_install(program)),
    }
}

/// The first `edge-tts` that asks again by itself when the service closes the
/// connection before any audio (D-231): twice, a second and then two apart,
/// inside the one process. An older copy reports that as `NoAudioReceived` —
/// the "answered with silence" of a render's log, 117 of 176 lines on
/// 2026-12-18 — and every retry of it is a new Python process, which takes
/// 0.6 to 0.8 s to start on Windows before it asks anything. Read in the 7.4.2
/// source, 2026-12-19.
///
/// Its other change, a receive timeout, is not claimed here: it is sixty
/// seconds, and [`speak_timeout`] already stops a quiet line at sixty plus.
pub const CURRENT_FROM: (u32, u32, u32) = (7, 4, 0);

/// The version an `edge-tts --version` printed: `edge-tts 7.3.1`.
fn version_in(said: &str) -> Option<(u32, u32, u32)> {
    let number = said.split_whitespace().find_map(|word| {
        let mut parts = word.split('.');
        let major = parts.next()?.parse().ok()?;
        let minor = parts.next()?.parse().ok()?;
        // A pre-release or a local version is still its release.
        let patch: String = parts
            .next()?
            .chars()
            .take_while(char::is_ascii_digit)
            .collect();
        Some((major, minor, patch.parse().ok()?))
    })?;
    Some(number)
}

/// The last `--version` answer, and whose (D-231). The check before a render
/// has just asked it, and asking again is another Python start — 0.6 to 0.8 s
/// on Windows — to learn the same thing. Taken by [`outdated`], so an answer
/// is used once and never outlives the update that would change it.
static VERSION_SAID: std::sync::Mutex<Option<(PathBuf, String)>> = std::sync::Mutex::new(None);

fn keep_version(program: &Path, said: String) {
    if let Ok(mut kept) = VERSION_SAID.lock() {
        *kept = Some((program.to_path_buf(), said));
    }
}

/// Everything a `--version` run printed, wherever it printed it.
fn said_by(finished: &spoonstill_media::Finished) -> String {
    format!(
        "{} {}",
        String::from_utf8_lossy(&finished.stdout),
        finished.stderr
    )
}

/// What to tell the operator when the `edge-tts` this render will use is
/// older than [`CURRENT_FROM`], or `None` when it is current — or when its
/// version cannot be read, which says nothing either way (D-231).
///
/// Said, not done: an update fetches from the network, and that happens only
/// when the operator presses Install (D-012, D-207).
#[must_use]
pub fn outdated(program: &Path) -> Option<String> {
    let kept = VERSION_SAID
        .lock()
        .ok()
        .and_then(|mut kept| kept.take())
        .filter(|(whose, _)| whose == program)
        .map(|(_, said)| said);
    let said = match kept {
        Some(said) => said,
        None => {
            let mut command = FfmpegCommand::new(program);
            command.arg("--version");
            let finished = command
                .spawn()
                .and_then(|c| c.wait_until(LIMIT_VERSION))
                .ok()
                .filter(|f| f.status.success())?;
            said_by(&finished)
        }
    };
    outdated_from(&said)
}

/// How [`outdated`]'s sentence begins. The window looks for it to offer its
/// Update button (`OUTDATED_TOOL_MARK` in `app.js`; `ui_contract.rs` holds the
/// two together).
const OUTDATED_OPENING: &str = "the speech tool is edge-tts";

/// [`outdated`] for a `--version` answer already in hand.
fn outdated_from(said: &str) -> Option<String> {
    let (major, minor, patch) = version_in(said)?;
    ((major, minor, patch) < CURRENT_FROM).then(|| {
        format!(
            "{OUTDATED_OPENING} {major}.{minor}.{patch}; from {}.{} it asks again by itself \
             when Microsoft's service closes the connection before any audio, which this copy \
             reports as silence and leaves to be asked for from the start. Press Update voice \
             tool in Settings, or run `still voices --install`, to update it",
            CURRENT_FROM.0, CURRENT_FROM.1
        )
    })
}

/// What a line's ceiling starts at, before its length is considered.
///
/// This is the connection, the handshake and Python's own start-up — the part
/// that does not get bigger when the sentence does. Sixty seconds is not a
/// performance budget: it is the point past which "the network is gone" is a
/// better explanation than "this is taking a while".
const SPEAK_BASE: Duration = Duration::from_secs(60);

/// What each character of the line adds to that ceiling.
///
/// Measured at 6.3 ms/char (see the module note). Thirty is roughly five times
/// that, which is the headroom a hotel connection needs and still refuses a
/// wedged socket long before an operator gives up on it.
const SPEAK_PER_CHAR: Duration = Duration::from_millis(30);

/// No line waits longer than this, however long it is. A line this size is a
/// paragraph that should have been several scenes.
const SPEAK_CEILING: Duration = Duration::from_secs(900);

/// The most lines that share a request, and the most text (D-241).
///
/// The author's 280 lines make 35 requests of these, and a film would need
/// some 2,700 to reach the 335 the service has stopped at. More would not be
/// faster, since the service speaks a page no sooner than its lines, and a take
/// that fails is asked for again whole.
const SHARED_LINES: usize = 8;
const SHARED_BYTES: usize = 1_600;

/// How long to give one line, given how long the line is.
fn speak_timeout(characters: usize) -> Duration {
    let scaled = SPEAK_PER_CHAR
        .checked_mul(u32::try_from(characters).unwrap_or(u32::MAX))
        .unwrap_or(SPEAK_CEILING);
    SPEAK_BASE.saturating_add(scaled).min(SPEAK_CEILING)
}

/// The largest slice of a line this provider sends in one request (D-095).
///
/// Long-form is where a single request stops being a good bet. Measured here:
/// 20 000 characters is one 128-second call producing 19 minutes of audio, and
/// **any failure anywhere in it throws away all 128 seconds**. At the scene cap
/// — an hour of narration, about 62 000 characters — that is a seven-minute
/// all-or-nothing request over a reverse-engineered endpoint.
///
/// Nine thousand characters is roughly 520 s of speech and 58 s of generation:
/// a unit of work worth retrying on its own. The number comes from the
/// author's own `setuptts`, which speaks to this same service in production
/// and settled on 9 200–10 500 after real use; the conservative end of that
/// range is the one to copy.
///
/// This is **not** a protocol limit. `edge-tts` splits its own websocket
/// payloads and knows the real byte ceiling far better than we do. This limit
/// exists to bound what one failure costs.
///
/// ## One process per *line*, not per chunk — and the tax is 0.10 s
///
/// Read by an outside audit as "a subprocess for every text chunk", wanting a
/// persistent process or a native Rust client. The framing is wrong and the
/// recommendation reopens a settled decision.
///
/// For an ordinary narration line there is **exactly one piece** — nine
/// thousand characters is about 8.7 minutes of speech — so this is a subprocess
/// per line in every project this tool has ever rendered. Measured here:
/// `edge-tts --help`, which is the whole process-plus-Python-import tax, is
/// **0.10 s**; a real one-line speak, warm, is 0.51-0.58 s. So the tax is ~19%
/// of a short call and less of a long one, and it is paid **once per distinct
/// line ever**, because the speech cache is content-keyed (D-081, D-084) and a
/// second render speaks nothing. Across a 500-scene cold render at
/// `--audio-jobs 8` that is roughly six seconds, once, against D-154's measured
/// 151-161 s for the whole film.
///
/// **D-081 took the alternative the other way, on the record**: the CLI is
/// spawned rather than the protocol reimplemented. `edge-tts` has no daemon
/// mode, so a persistent process would mean owning a protocol between
/// spoonstill and a long-lived Python child to save six seconds per project.
///
/// **What would change the answer**, stated so it is checkable rather than
/// dismissed: a provider that charges per request, or profiling that ever
/// showed process startup above ~20% of a *cold* render's wall time. Either is
/// an amendment to D-081, with a measurement, in the same commit.
pub const CHUNK_CHARS: usize = 9_000;

/// A line at or under this length that comes back with no audio has nothing
/// speakable in it, and saying it again will not change that. Above it, the
/// same answer from the service is more likely to be about the payload.
///
/// Two hundred characters is a caption an operator can read at a glance — the
/// scale at which "there are no words in this" is a thing a human can verify.
const EXAMINABLE_CHARS: usize = 200;

/// Characters of text per second of speech, at `--rate +0%`.
///
/// **This is the fastest observed rate, on purpose.** Two measurements on this
/// machine:
///
/// | text | audio | rate |
/// |---|---|---|
/// | 20 000 chars of flowing prose | 1 153.2 s | 17.3 chars/s |
/// | 25 000 chars of short sentences | 2 099.7 s | 11.9 chars/s |
///
/// A 45% spread, because every full stop is a pause — the same voice reads
/// clipped narration far more slowly than it reads paragraphs. So there is no
/// single correct value here, and the only question is which end to use.
///
/// The fast end, because of what this number is *for*: refusing a line before
/// speaking it, on the grounds that no scene could hold the result. A limit
/// derived from the fast rate refuses only what **cannot** fit at any rate. A
/// limit derived from the slow rate would refuse lines that would have fitted,
/// which is a wrong answer given confidently — worse than the seven wasted
/// minutes it saves. Anything under the limit that still overruns is caught
/// downstream on its *measured* duration, which is the number that governs
/// (D-021).
///
/// Do not "correct" this to the slower figure.
const SPEECH_CHARS_PER_SECOND: f64 = 17.3;

/// The longest line that could fit in one scene.
///
/// A scene holds at most [`MAX_SCENE_SECONDS`] of narration (D-021), and
/// exceeding it is checked on the *measured* artifact — which today means a
/// 100 000-character script is spoken for eleven minutes, normalized by two
/// FFmpeg passes, and only then refused for being 1.6 hours long. Refusing it
/// before the first request costs nothing and saves all of that.
///
/// Deliberately generous: it is derived from the normal speaking rate, so a
/// line slowed with `--rate -50%` can still pass here and be caught downstream
/// on its measured duration. This limit is for the line nobody could have
/// meant, not for the borderline one.
fn max_line_chars() -> usize {
    (spoonstill_core::project::MAX_SCENE_SECONDS * SPEECH_CHARS_PER_SECOND) as usize
}

/// Split a line into pieces no longer than `limit`, at the most natural
/// boundary available.
///
/// Paragraph, then sentence, then word, then — only if a single word is longer
/// than the limit — a hard cut. The order matters for how the result *sounds*:
/// each piece is a separate request and the seam between two pieces is a seam
/// in the speech, so it belongs where a reader would have paused anyway.
///
/// Then the pieces are **packed**: consecutive units are merged while they
/// still fit. Cutting at every sentence would be correct and useless — an hour
/// of narration is fourteen hundred sentences, and fourteen hundred requests
/// is far worse than the one request this exists to avoid. The unit of work
/// wants to be as large as it can be while staying worth retrying.
///
/// Returns the whole line as one piece when it already fits, which is the case
/// for every line in a normal project.
fn split_line(text: &str, limit: usize) -> Vec<&str> {
    let text = text.trim();
    if text.is_empty() {
        return Vec::new();
    }
    if text.chars().count() <= limit {
        return vec![text];
    }

    // Atomic units, in order, as byte ranges into `text`. Ranges rather than
    // slices so that packing two of them keeps whatever separated them —
    // rejoining with a space of our own would edit the operator's line.
    let mut units: Vec<(usize, usize)> = Vec::new();
    for (from, to) in paragraphs(text) {
        if text[from..to].chars().count() <= limit {
            units.push((from, to));
            continue;
        }
        for (from, to) in sentences(text, from, to) {
            if text[from..to].chars().count() <= limit {
                units.push((from, to));
            } else {
                units.extend(words(text, from, to, limit));
            }
        }
    }

    let mut out: Vec<&str> = Vec::new();
    let mut current: Option<(usize, usize)> = None;
    for (from, to) in units {
        current = match current {
            Some((start, end)) => {
                if text[start..to].chars().count() <= limit {
                    Some((start, to))
                } else {
                    out.push(text[start..end].trim());
                    Some((from, to))
                }
            }
            None => Some((from, to)),
        };
    }
    if let Some((start, end)) = current {
        out.push(text[start..end].trim());
    }
    out.retain(|piece| !piece.is_empty());
    out
}

/// Byte ranges of the paragraphs in `text`, split on a blank line.
fn paragraphs(text: &str) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut start = 0;
    let bytes = text.as_bytes();
    let mut at = 0;
    while at + 1 < bytes.len() {
        if bytes[at] == b'\n' && bytes[at + 1] == b'\n' {
            let mut end = at + 2;
            while end < bytes.len() && bytes[end] == b'\n' {
                end += 1;
            }
            if at > start {
                out.push((start, at));
            }
            start = end;
            at = end;
        } else {
            at += 1;
        }
    }
    if start < text.len() {
        out.push((start, text.len()));
    }
    out
}

/// Byte ranges of the sentences in `text[from..to]`.
///
/// Cut after `.`, `!`, `?`, `…` or a full-width stop when whitespace follows,
/// keeping the punctuation — and any closing quote or bracket — with the
/// sentence it ends.
fn sentences(text: &str, from: usize, to: usize) -> Vec<(usize, usize)> {
    let slice = &text[from..to];
    let mut out = Vec::new();
    let mut start = from;
    let chars: Vec<(usize, char)> = slice.char_indices().collect();

    for (position, (_, ch)) in chars.iter().enumerate() {
        if !matches!(ch, '.' | '!' | '?' | '…' | '。' | '！' | '？') {
            continue;
        }
        // Run past a cluster like "?!" or `."` so it stays with its sentence.
        let after = chars[position + 1..].iter().find(|(_, next)| {
            !matches!(next, '.' | '!' | '?' | '…' | '"' | '\'' | '”' | '’' | ')')
        });
        if let Some((at, next)) = after
            && next.is_whitespace()
        {
            let cut = from + at;
            if cut > start {
                out.push((start, cut));
            }
            start = cut;
        }
    }
    if start < to {
        out.push((start, to));
    }
    out
}

/// Last resort: byte ranges that fill to `limit` on word boundaries, cutting a
/// word only when one word is longer than a whole chunk.
fn words(text: &str, from: usize, to: usize, limit: usize) -> Vec<(usize, usize)> {
    let slice = &text[from..to];
    let mut out = Vec::new();
    let mut start = from;
    let mut count = 0;
    let mut last_space: Option<usize> = None;

    for (offset, ch) in slice.char_indices() {
        let at = from + offset;
        if count == limit {
            let cut = last_space.filter(|space| *space > start).unwrap_or(at);
            out.push((start, cut));
            start = cut;
            count = text[start..at].chars().count();
            last_space = None;
        }
        if ch.is_whitespace() {
            last_space = Some(at);
        }
        count += 1;
    }
    if start < to {
        out.push((start, to));
    }
    out
}

/// Listing voices talks to the same service and returns 300-odd rows.
const LIST_TIMEOUT: Duration = Duration::from_secs(30);

/// `--version` should answer immediately or not at all.
const LIMIT_VERSION: Duration = Duration::from_secs(20);

/// The default voice, used when a project names none.
///
/// `edge-tts` has its own default and it changes between releases; naming ours
/// keeps a render reproducible across an upgrade of a tool we do not pin
/// (D-043: a cache key that hashes "default" must mean one voice).
pub const DEFAULT_VOICE: &str = "en-US-AvaNeural";

/// The voice a line gets when nobody chose one and it is not in Latin script
/// (D-158).
///
/// Without this a Hindi project does not render at all: the service accepts a
/// request for `en-US-AvaNeural`, returns no audio, and every scene fails. The
/// language comes from [`spoonstill_core::language::of`], which reads it off
/// the characters — so an operator who writes Hindi gets a Hindi voice without
/// having been told there was a setting.
///
/// **Named rather than searched**, exactly like [`DEFAULT_VOICE`] and for the
/// same reason: picking "the first `hi-` voice in the catalogue" makes a render
/// depend on a list that Microsoft changes, and the voice reaches the audio
/// cache key (D-043). Each of these was checked against the live catalogue on
/// 2026-09-05. A language not in this table falls back to [`DEFAULT_VOICE`],
/// which is the behaviour every release before this one had.
///
/// One voice per language, and where a language has several countries the most
/// widely spoken is taken. An operator who wants another one names it — that is
/// what `--voice` and `tts.voice` are for, and both still win outright.
///
/// **Punjabi, Odia and Armenian are recognised by the script detector and are
/// deliberately not here**: Edge has no voice for any of them — checked, the
/// catalogue holds no `pa-`, `or-` or `hy-` row at all. Naming one anyway would
/// turn "no audio" into "invalid voice", which is a different wrong answer, not
/// a better one. `edge_live.rs` asserts every row below is really in the
/// catalogue, because a table of names in a file nothing checks is a table that
/// rots (`make tts-live`).
const DEFAULT_VOICES: &[(&str, &str)] = &[
    ("hi", "hi-IN-MadhurNeural"),
    ("bn", "bn-IN-BashkarNeural"),
    ("gu", "gu-IN-NiranjanNeural"),
    ("ta", "ta-IN-ValluvarNeural"),
    ("te", "te-IN-MohanNeural"),
    ("kn", "kn-IN-GaganNeural"),
    ("ml", "ml-IN-MidhunNeural"),
    ("si", "si-LK-SameeraNeural"),
    ("el", "el-GR-NestorasNeural"),
    ("ru", "ru-RU-DmitryNeural"),
    ("he", "he-IL-AvriNeural"),
    ("ar", "ar-EG-ShakirNeural"),
    ("th", "th-TH-NiwatNeural"),
    ("lo", "lo-LA-ChanthavongNeural"),
    ("ja", "ja-JP-KeitaNeural"),
    ("my", "my-MM-ThihaNeural"),
    ("ka", "ka-GE-GiorgiNeural"),
    ("am", "am-ET-AmehaNeural"),
    ("km", "km-KH-PisethNeural"),
    ("ko", "ko-KR-InJoonNeural"),
    ("zh", "zh-CN-YunxiNeural"),
];

/// Why a voice returned no audio, when the reason is that it cannot read this
/// script (D-158).
///
/// `None` when the line is Latin, or when the voice's own language already
/// matches it — in which case the caller's existing sentence about an
/// unspeakable line is the right one.
///
/// The comparison is on the **primary subtag**, so `hi-IN-MadhurNeural` reads
/// Hindi and `en-GB-RyanNeural` does not, without this needing a table of which
/// country speaks what.
fn wrong_script(text: &str, voice: &str) -> Option<String> {
    let language = spoonstill_core::language::of(text)?;
    if voice.starts_with(&format!("{language}-")) {
        return None;
    }
    // Phrased without an article before either code: "a hi voice" and "an en
    // voice" need different ones, and a sentence that has to pick is a
    // sentence that gets it wrong for some language.
    let spoken_by = voice.split('-').next().unwrap_or(voice);
    Some(
        match DEFAULT_VOICES.iter().find(|(id, _)| *id == language) {
            Some((_, suggestion)) => format!(
                "this line is written in {language}; {voice} speaks {spoken_by} and cannot read \
             it. Name no voice at all — no `--voice`, no `tts.voice` — and the script \
             chooses one, or render with `--voice {suggestion}`."
            ),
            None => format!(
                "this line is written in {language}; {voice} speaks {spoken_by} and cannot read \
             it — and this provider offers no {language} voice at all. \
             `still voices {language}` lists what it does have."
            ),
        },
    )
}

/// The voice this line would be spoken in if nobody chose one.
///
/// Pure, and a function of the text alone, so the audio cache key — which
/// hashes the text and the *requested* voice — still names exactly one
/// artifact (D-043).
#[must_use]
pub fn default_voice_for(text: &str) -> &'static str {
    spoonstill_core::language::of(text)
        .and_then(|language| {
            DEFAULT_VOICES
                .iter()
                .find(|(id, _)| *id == language)
                .map(|(_, voice)| *voice)
        })
        .unwrap_or(DEFAULT_VOICE)
}

/// Whether one failure is worth trying again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Fault {
    /// The socket, the service or the machine was momentarily busy.
    Transient,
    /// Nothing about waiting will change the answer.
    Permanent,
}

/// What one attempt left behind.
enum Failure {
    /// Report this, now. The error is already shaped for the operator.
    Permanent(TtsError),
    /// Worth another attempt. The string is what the last one said, kept so
    /// that giving up can quote it.
    Transient(String),
}

/// How many times a line is attempted, and how long the pauses grow.
///
/// Three attempts rather than five: the failures worth retrying are a dropped
/// websocket and a rate limit, and both clear in seconds or not at all. Beyond
/// three, a batch is spending minutes proving something it already knows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Retry {
    /// Total attempts, including the first. One means never retry.
    pub attempts: u32,
    /// The pause before the second attempt; tripled for each one after.
    pub backoff: Duration,
}

impl Default for Retry {
    fn default() -> Self {
        Retry {
            attempts: 3,
            backoff: Duration::from_millis(500),
        }
    }
}

impl Retry {
    /// Never retry — what a test uses, and what a caller that has its own
    /// supervision would ask for.
    #[must_use]
    pub const fn once() -> Self {
        Retry {
            attempts: 1,
            backoff: Duration::ZERO,
        }
    }

    /// The pause before attempt number `attempt` (1-based, so attempt 1 has
    /// none). Deliberately deterministic: a jittered backoff would make the
    /// slowest failing render un-reproducible for no gain at this scale, where
    /// the pool is four workers and not four hundred.
    fn pause_before(self, attempt: u32) -> Duration {
        if attempt <= 1 {
            return Duration::ZERO;
        }
        self.backoff
            .checked_mul(3u32.saturating_pow(attempt - 2))
            .unwrap_or(self.backoff)
    }
}

/// Run `attempt` until it succeeds, fails permanently, or runs out of tries.
///
/// Separated from the process boundary on purpose: retry logic that can only be
/// exercised by unplugging a network cable is retry logic nobody tests, and
/// this is the code that runs when everything else has already gone wrong.
/// `rest` is the sleep, injected so a test costs nothing.
fn persevere<T>(
    policy: Retry,
    mut attempt: impl FnMut(u32) -> Result<T, Failure>,
    mut rest: impl FnMut(Duration),
) -> Result<T, (u32, Failure)> {
    let total = policy.attempts.max(1);
    let mut last = String::new();
    for number in 1..=total {
        let pause = policy.pause_before(number);
        if !pause.is_zero() {
            rest(pause);
        }
        match attempt(number) {
            Ok(value) => return Ok(value),
            Err(Failure::Permanent(error)) => return Err((number, Failure::Permanent(error))),
            Err(Failure::Transient(reason)) => last = reason,
        }
    }
    Err((total, Failure::Transient(last)))
}

/// [`persevere`], round after round, while the service is turning this
/// machine away and `keep_waiting` says the streak is still worth waiting
/// through (D-199). Returns the outcome, with attempts counted across every
/// round, and whether any round was waited through.
///
/// The pause that makes the next round worth starting is not in here: each
/// attempt enters the gate, which holds it for the cool-down a refusal began.
/// Only a failure `waits_for` accepts starts another round — a refusal, and
/// since D-212 a lost network once this process has spoken. A permanent
/// failure, an ordinary transient one, and a cancellation all end it exactly
/// as `persevere` does.
fn endure<T>(
    policy: Retry,
    mut attempt: impl FnMut(u32) -> Result<T, Failure>,
    mut rest: impl FnMut(Duration),
    waits_for: impl Fn(&str) -> bool,
    mut keep_waiting: impl FnMut() -> bool,
) -> (Result<T, (u32, Failure)>, bool) {
    let mut before = 0u32;
    let mut waited = false;
    loop {
        match persevere(policy, &mut attempt, &mut rest) {
            Err((attempts, Failure::Transient(reason))) if waits_for(&reason) && keep_waiting() => {
                before = before.saturating_add(attempts);
                waited = true;
            }
            Err((attempts, failure)) => {
                return (Err((before.saturating_add(attempts), failure)), waited);
            }
            Ok(value) => return (Ok(value), waited),
        }
    }
}

/// [`endure`], again, for a line the service keeps answering with nothing
/// (D-215).
///
/// `round` is one whole [`endure`]. When it ends on an [`unanswered`] failure
/// the line rests — `first_pause`, doubled each time — and is asked for again,
/// up to `rounds` more times. Anything else ends it exactly as `endure` left
/// it. Attempts are counted across every round, so the sentence an operator
/// reads says how many requests the line really cost.
///
/// Separate from `endure` rather than folded into it, because the two waits
/// are different things: that one is the whole machine standing back from a
/// service that is turning it away, and its pause lives in the gate; this one
/// is a single line trying its luck again while the rest carry on.
fn outlast<T>(
    rounds: u32,
    first_pause: Duration,
    mut round: impl FnMut() -> (Result<T, (u32, Failure)>, bool),
    mut rest: impl FnMut(Duration),
    stopped: impl Fn() -> bool,
) -> (Result<T, (u32, Failure)>, bool) {
    let mut before = 0u32;
    let mut waited = false;
    let mut asked_again = 0u32;
    loop {
        let (outcome, waited_in_round) = round();
        waited |= waited_in_round;
        match outcome {
            Err((attempts, Failure::Transient(reason)))
                if unanswered(&reason) && asked_again < rounds && !stopped() =>
            {
                before = before.saturating_add(attempts);
                rest(
                    first_pause
                        .checked_mul(2u32.saturating_pow(asked_again))
                        .unwrap_or(first_pause),
                );
                asked_again += 1;
                waited = true;
            }
            Err((attempts, failure)) => {
                return (Err((before.saturating_add(attempts), failure)), waited);
            }
            Ok(value) => return (Ok(value), waited),
        }
    }
}

/// How much shorter than the service's own timings a take may be and still be
/// the whole line, in seconds (D-215).
///
/// **Measured 2026-11-29** on 213 takes of the author's own lines and seven
/// chosen to be awkward — one word, digits only, mixed scripts, symbols: the
/// audio ended between 0.051 s *before* the end of the last sentence boundary
/// and 0.96 s after it. This is about three times the worst shortfall seen.
const CUT_SHORT_SLACK: f64 = 0.15;

/// A take with no timings at all and less audio than this, in seconds, never
/// got as far as its first sentence boundary. In the one stream whose message
/// order was watched (same day, three sentences), the first boundary arrived
/// after 0.72 s of audio.
const BARELY_STARTED: f64 = 0.75;

/// How many letters and digits a line needs before "under a second of audio"
/// is certainly not all of it. A greeting is under a second, whole.
const A_REAL_LINE: usize = 40;

/// Whether this take stops before its line does — and how it shows (D-215).
///
/// The evidence is the service's own: with every line it sends where each
/// sentence starts and ends, and `account` is that, as `edge-tts` wrote it.
/// A whole take is as long as the last of those boundaries says. One that is
/// shorter was cut — the connection closed while the audio was still coming,
/// which `edge-tts` before 7.4 reports as success (proved against a stand-in
/// service: half the audio, exit 0).
///
/// `None` means *no evidence of a cut*, and three things give it that are not
/// the same as a whole take, on purpose:
///
/// - **No account** — the tool wrote none. Nothing to hold the take to.
/// - **Not the format the arithmetic is true of** — the length is read off
///   the byte count, which is exact for the constant 48 kbit/s MPEG-2 the
///   service sends (`edge-tts` relies on the same sum) and wrong for anything
///   else. A take that starts any other way is not judged.
/// - **Longer than its account** — a short line is padded with up to a second
///   of silence, so only a shortfall means anything.
///
/// It cannot see a cut that falls in the breath between two sentences while
/// the next boundary has not arrived: the audio then ends where the account
/// does. `edge-tts` 7.4 closes that gap properly, by refusing any stream that
/// did not finish — which is why [`classify`] learned its two new names in the
/// same change.
fn cut_short(text: &str, bytes: u64, head: &[u8], account: Option<&str>) -> Option<String> {
    let account = account?;
    let seconds = service_seconds(bytes, head)?;
    let last = account_ends(account).into_iter().reduce(f64::max);
    match last {
        Some(last) if seconds < last - CUT_SHORT_SLACK => Some(format!(
            "it sent {seconds:.2}s of a line its own timings put at {last:.2}s"
        )),
        Some(_) => None,
        None if seconds < BARELY_STARTED
            && text.chars().filter(|c| c.is_alphanumeric()).count() >= A_REAL_LINE =>
        {
            Some(format!(
                "it sent {seconds:.2}s of audio and no timings for any of the line"
            ))
        }
        None => None,
    }
}

/// How long a take of `bytes` is, when it is in the one format whose length
/// can be read off its size: MPEG-2 Layer III at a constant 48 kbit/s, 24 kHz —
/// frames of exactly 144 bytes and 24 ms, which is what the Edge service
/// sends. `None` for anything that starts any other way.
fn service_seconds(bytes: u64, head: &[u8]) -> Option<f64> {
    match head {
        // Sync and MPEG-2 Layer III, then bitrate index 6 and sample-rate
        // index 1 in the top six bits; the low two are padding and private.
        [0xFF, 0xF3, third, ..] if third & 0xFC == 0x64 => {
            #[allow(clippy::cast_precision_loss)]
            let seconds = bytes as f64 * 8.0 / 48_000.0;
            Some(seconds)
        }
        _ => None,
    }
}

/// When each boundary in an account ends, in seconds.
///
/// Read from the `-->` lines, which SubRip and WebVTT share but for the
/// decimal mark — `edge-tts` has written both. A line that does not parse is
/// skipped rather than guessed at.
fn account_ends(account: &str) -> Vec<f64> {
    account
        .lines()
        .filter_map(|line| line.split_once("-->"))
        .filter_map(|(_, end)| clock_seconds(end.split_whitespace().next()?))
        .collect()
}

/// `HH:MM:SS,mmm` or `HH:MM:SS.mmm` as seconds.
pub(crate) fn clock_seconds(clock: &str) -> Option<f64> {
    let mut parts = clock.split(':');
    let hours: f64 = parts.next()?.parse().ok()?;
    let minutes: f64 = parts.next()?.parse().ok()?;
    let seconds: f64 = parts.next()?.replace(',', ".").parse().ok()?;
    if parts.next().is_some() || [hours, minutes, seconds].iter().any(|n| !n.is_finite()) {
        return None;
    }
    Some(hours * 3600.0 + minutes * 60.0 + seconds)
}

/// Read a failing `edge-tts` run and decide whether waiting could help.
///
/// Classified on the **last** line of stderr, which is where Python puts the
/// exception, and matched on the exception's own class name rather than on
/// prose — the sentence after the colon is written for a human and changes;
/// `edge_tts.exceptions.NoAudioReceived` is an identifier and does not.
///
/// The default is [`Fault::Permanent`]. An unrecognised failure is far more
/// likely to be a wrong argument than a flaky socket, and retrying every
/// unrecognised failure three times turns one bad project into a batch that
/// takes half an hour to tell you so.
fn classify(stderr: &str) -> Fault {
    let line = last_line(stderr);

    // Permanent first: a `NoAudioReceived` traceback can pass through network
    // code on its way out, and the outermost exception is the true one.
    const PERMANENT: &[&str] = &[
        "NoAudioReceived",
        "ValueError",
        "TypeError",
        "usage: edge-tts",
        "unrecognized arguments",
        "No such file or directory",
        "Permission denied",
        "ModuleNotFoundError",
    ];
    if PERMANENT.iter().any(|marker| line.contains(marker)) {
        return Fault::Permanent;
    }
    // Permanent too, and it has to be decided before the nets below: the line
    // carries `aiohttp`, so `TRANSIENT` would retry it three times and
    // `is_refusal` used to wait an hour on it — for a condition that only an
    // upgrade clears (D-205).
    if stale_tool(&line) {
        return Fault::Permanent;
    }

    // Everything the service and the socket can do to us. `WebSocketError`
    // covers the 403 that arrives when the anti-abuse token has moved and the
    // installed `edge-tts` has not caught up — worth one more attempt, because
    // it is also what a proxy returns when it is having a moment.
    const TRANSIENT: &[&str] = &[
        // edge-tts 7.4.0 (2026-11-29) stopped returning a cut-off line as a
        // success and stopped calling a dropped connection `NoAudioReceived`
        // (D-215). Both are the service's moment, never the line's, and
        // neither name is in the list above — so an upgrade to the release
        // that *fixed* this would have turned every one of them into a
        // permanent failure, reported with a Python class name and no retry.
        "IncompleteAudio",
        "ConnectionClosedBeforeAudio",
        "WebSocketError",
        "UnexpectedResponse",
        "UnknownResponse",
        "SkewAdjustmentError",
        "aiohttp",
        "websockets",
        "ClientConnector",
        "ServerDisconnected",
        "ConnectionResetError",
        "ConnectionRefusedError",
        "TimeoutError",
        "socket.gaierror",
        "ssl.SSLError",
        "Temporary failure in name resolution",
    ];
    if TRANSIENT.iter().any(|marker| line.contains(marker)) {
        return Fault::Transient;
    }
    // The two bare status codes are matched separately, outside the quoted
    // URL (D-205). They are not in the list above because a three-digit code
    // is the one marker a hex nonce can forge; every other entry there is a
    // class name or prose, which it cannot.
    if ["429", "503"].iter().any(|code| status_says(&line, code)) {
        return Fault::Transient;
    }

    Fault::Permanent
}

/// What to say when the service refuses this client at the handshake (D-205).
///
/// One sentence an operator can act on, with no traceback and no flags, the
/// way [`how_to_install`] reads — because the fix is the same button. The
/// second reading is named after the first, not instead of it: a 403 here was
/// measured to be a stale tool on 2026-10-15, so that is what it leads with.
const STALE_TOOL: &str = "Microsoft's voice service turned this request away before it \
                          started. The speech tool is out of date — Microsoft changed \
                          what it accepts, and a newer edge-tts is needed. Press Install \
                          in Settings to fetch the current one, or run `still voices \
                          --install`. If it \
                          is already current, the service is refusing this machine for \
                          now and will take a while to relent.";

/// What a retry loop remembers when the service answered with silence for a
/// line that has words in it (D-195).
const NO_AUDIO_AGAIN: &str = "the service returned no audio for a line with words in it";

/// What a retry loop remembers when a take ended before its line did (D-215).
const CUT_SHORT: &str = "the service stopped part-way through this line";

/// How many more times a line is asked for after the service has answered it
/// with nothing through all its ordinary attempts (D-215).
///
/// With [`Pace::unanswered`] at five seconds and doubling, four is fifteen
/// requests with eighty-five seconds of waiting between them: 5, 10, 20 and
/// 40 between the rounds, and two inside each of the five. **Measured 2026-11-29**, 280 lines
/// asked for once each, one at a time: 67 came back with no audio — 24% — in
/// runs of up to **eight in a row**, 27 seconds from the first request to the
/// last answer. The three attempts in two seconds this replaced lose a line to
/// any run of three, and that sample holds five; a 280-line render the same
/// evening stopped with eighteen lines spoken and 258 scenes never started.
const UNANSWERED_ROUNDS: u32 = 4;

/// Whether the service took the request and did not say the line: no audio at
/// all, or audio that stops before the line does (D-215).
///
/// One family, because the cause is one — the service, briefly unable to do
/// what it accepted — and so is the cure: this line waits a little and is
/// asked for again, while every other line carries on. It is **not** a
/// refusal (`is_refusal`): nothing here closes the gate, because the service
/// is answering the lines either side of this one.
///
/// The two class names are edge-tts 7.4's; the two constants are how the same
/// things look through an older one, which reports the first as
/// `NoAudioReceived` and the second as success.
fn unanswered(reason: &str) -> bool {
    reason.contains(NO_AUDIO_AGAIN)
        || reason.contains(CUT_SHORT)
        || reason.contains("ConnectionClosedBeforeAudio")
        || reason.contains("IncompleteAudio")
}

/// Whether an empty answer could be the service's momentary fault rather than
/// the line's: it has letters, and they are in a script the voice reads.
fn worth_asking_again(text: &str, voice: &str) -> bool {
    text.chars().any(char::is_alphabetic) && wrong_script(text, voice).is_none()
}

/// Whether the service turned the connection away, as opposed to the machine
/// having no route at all (D-195).
///
/// `Connect call failed` with an address in it means DNS answered and the
/// address would not take the connection — what the author's log shows after
/// 335 lines in three and a half minutes. A DNS failure is deliberately not a
/// refusal: an offline machine should be told so in seconds, not after
/// cool-downs meant for a throttle.
///
/// **A connection that times out before it opens is one too** (D-199). On
/// 2026-10-06 the same throttle arrived as `ConnectionTimeoutError: Connection
/// timeout to host wss://speech.platform.bing.com/…` after ~390 lines — the
/// address resolved and then stopped answering. That is aiohttp's *connect*
/// timeout, not a read that stalled mid-line, which stays an ordinary
/// transient failure.
fn is_refusal(reason: &str) -> bool {
    turned_away(reason) || status_says(reason, "429") || never_connected(reason)
}

/// Whether the service named a status code — looked for in the exception and
/// **not** in the request URL it quotes (D-205).
///
/// aiohttp puts the whole synthesis URL inside a `WSServerHandshakeError`, and
/// that URL carries two random nonces: `Sec-MS-GEC`, 64 hex characters, and
/// `ConnectionId`, 32. A three-digit code looked for anywhere in the line is
/// therefore also looked for inside ninety-six characters of noise.
///
/// **Measured 2026-10-15**, 400 000 trials: a random pair contains `429`
/// **2.21%** of the time, which across the twenty-four requests of one failed
/// render is **42%** — and the author's log for 2026-10-14 holds **5 of 9**
/// renders recording a throttle on a line whose only `429` was in the URL.
/// That is why those nine renders look inconsistent in `runs.csv`: whether an
/// attempt counted as a refusal was a coin flip on a nonce.
///
/// A status is reported before the URL in every shape seen here —
/// `WSServerHandshakeError: 403, message=…, url='…'` — so cutting the line at
/// `url=` keeps every real match and drops the accidental ones.
fn status_says(reason: &str, code: &str) -> bool {
    before_url(reason).contains(code)
}

/// The part of a failure line that is the exception rather than the request it
/// quotes. The whole line when it quotes none.
fn before_url(reason: &str) -> &str {
    match reason.find("url=") {
        Some(at) => &reason[..at],
        None => reason,
    }
}

/// Whether a failed line starts another round of waiting rather than giving up
/// after its three attempts (D-199, D-212): the service turned this machine
/// away — or this machine lost its network, **after** this process had spoken
/// lines, which proves the network worked a moment ago.
///
/// Before any line is spoken a lost network still fails in seconds, because an
/// offline machine should be told so (D-195). After, it is a blip until shown
/// otherwise: on 2026-10-16 a Windows render had spoken 262 lines when one
/// `getaddrinfo failed` ended it, and the 2026-10-27 stress render on the Mac
/// lost DNS for about a minute after 184 lines and failed with 237 scenes not
/// started. Every line it was waiting on spoke on the next run.
fn worth_a_round(reason: &str, spoken_any: bool) -> bool {
    is_refusal(reason) || (spoken_any && lost_network(reason))
}

/// This machine could not resolve or route to the service at all — DNS, or no
/// route (D-212). Not a proxy error: a proxy that refuses is the operator's
/// configuration, which waiting does not change.
#[must_use]
pub fn lost_network(reason: &str) -> bool {
    !reason.contains("ClientProxyConnectionError")
        && [
            "ClientConnectorDNSError",
            "socket.gaierror",
            "nodename nor servname provided",
            "Temporary failure in name resolution",
            "getaddrinfo failed",
            "Network is unreachable",
            "No route to host",
        ]
        .iter()
        .any(|marker| reason.contains(marker))
}

/// The connection was not opened in time: DNS answered, and nothing did after.
fn never_connected(reason: &str) -> bool {
    reason.contains("ConnectionTimeoutError") || reason.contains("Connection timeout to host")
}

/// The service answered the websocket upgrade and said no at the door (D-205).
///
/// Matched on the exception's own class name, in both HTTP libraries
/// `edge-tts` has shipped against: `WSServerHandshakeError` is aiohttp's and
/// `InvalidStatus` is the `websockets` package's — one marker, because
/// `InvalidStatusCode`, the older spelling, contains it.
///
/// **What to do about one depends entirely on the status it carries**, which
/// is why [`stale_tool`] exists rather than this deciding on its own. See its
/// comment for the measurement that settled it.
fn handshake_rejected(reason: &str) -> bool {
    reason.contains("WSServerHandshakeError") || reason.contains("InvalidStatus")
}

/// A refusal at the door that **waiting cannot cure**: the installed
/// `edge-tts` is too old for the anti-abuse token the service now wants
/// (D-205).
///
/// **Measured 2026-10-15, and it is the whole reason this is not treated as a
/// throttle.** The author's nine failed renders of 2026-10-14 all carried
/// `WSServerHandshakeError: 403`. On this machine the same 403 came back from
/// a **bare `edge-tts` call** with no spoonstill in the path at all — so it
/// was never about our pacing — and `edge-tts` was **7.2.8** while **7.3.1 had
/// been released on 2026-10-13, the day before those renders**. Upgrading
/// returned 13 680 bytes of audio on the first try.
///
/// So a 403 here is the signature of a stale tool, not of a rate limit, and
/// the two earlier throttles D-195 and D-199 measured arrived in different
/// shapes entirely (`Connect call failed`, then `ConnectionTimeoutError`).
/// Telling this operator to *"wait a while and render again"* is advice that
/// can never work: it is permanent until the tool is upgraded, and reporting
/// it in seconds with the upgrade named beats waiting an hour first.
///
/// `401` is included as the same class of answer — the service rejecting this
/// client's credentials at the handshake — though only `403` has been seen.
/// A `429` there is a real rate limit and stays a refusal, via `status_says`;
/// any other status stays an ordinary transient failure and is retried.
fn stale_tool(reason: &str) -> bool {
    handshake_rejected(reason) && (status_says(reason, "403") || status_says(reason, "401"))
}

/// The service's address would not take the connection. Not a DNS failure
/// (no address at all) and not a proxy that is down (the operator's own
/// network, which `ClientProxyConnectionError` names and D-141's test pins).
fn turned_away(reason: &str) -> bool {
    !reason.contains("ClientConnectorDNSError")
        && !reason.contains("ClientProxyConnectionError")
        && (reason.contains("Connect call failed") || reason.contains("ConnectionRefusedError"))
}

/// A sentence an operator can act on, for the reason `classify` already
/// decided was worth retrying (D-141).
///
/// `classify` answers "should this run again"; this answers "what does the
/// operator do while it does". A dropped websocket and a machine with no route
/// to `speech.platform.bing.com` are both `Transient`, but they call for
/// different action, and "the voice service failed 3 times: aiohttp.client_
/// exceptions.ClientConnectorDNSError: ... ssl:<ssl.SSLContext object at
/// 0x102ca4c40> [nodename nor servname provided, or not known]" — real stderr
/// from an operator's machine — tells a non-Python-reading person neither.
///
/// Grouped on the same markers `classify`'s `TRANSIENT` list already matches,
/// so a reason this misses was never going to be retried either. Anything
/// that reaches the fallback is shown with no invented cause, which is the
/// same restraint `classify`'s own default takes — guessing wrong here would
/// send someone to check their Wi-Fi for a rate limit.
///
/// This build targets macOS and Windows both (D-071), and `edge-tts` is the
/// same Python package on either — `ClientConnectorDNSError` and
/// `socket.gaierror` are the exception's class name, unchanged by platform.
/// Only the OS text *inside* `gaierror` differs (macOS: `nodename nor servname
/// provided, or not known`; Windows: `getaddrinfo failed`), so both are listed
/// as a second net under the class-name markers rather than the only signal.
fn network_hint(reason: &str) -> &'static str {
    // Never got a socket open: the DNS lookup failed, the route was refused,
    // or there was nothing to route to. This is the bucket the reported
    // failure above sits in, and the one "check your connection" actually
    // answers.
    const NO_ROUTE: &[&str] = &[
        "ClientConnector",
        "ClientProxyConnectionError",
        "socket.gaierror",
        "nodename nor servname provided",
        "Temporary failure in name resolution",
        "getaddrinfo failed",
        "ConnectionRefusedError",
    ];
    // A socket opened and then stopped answering — a VPN or a captive portal
    // changing its mind mid-request, not an address that was never reachable.
    const DROPPED: &[&str] = &[
        "ServerDisconnected",
        "ConnectionResetError",
        "WebSocketError",
        "ssl.SSLError",
        "websockets",
    ];
    const SLOW: &[&str] = &["TimeoutError"];
    // The service answered and said no for now — a rate limit, or the
    // anti-abuse token this module's own header comment says moves.
    const BUSY: &[&str] = &[
        "429",
        "503",
        "SkewAdjustmentError",
        "UnexpectedResponse",
        "UnknownResponse",
    ];

    // Checked first: a refusal also carries `ClientConnector`, and sending
    // the operator to their Wi-Fi over a throttle is the wrong instruction
    // (D-195).
    if turned_away(reason) {
        "Microsoft's voice service stopped accepting connections from this \
         machine, which it does after many lines in a short time. Every line \
         already spoken is kept — wait a while (it has taken up to an hour) \
         and render again"
    } else if never_connected(reason) {
        // D-199: what the same throttle looked like on 2026-10-06. It is also
        // what a firewall that drops the service looks like, so both readings
        // are given, the throttle first because it is the one seen in logs.
        "Microsoft's voice service stopped answering this machine, which it \
         does after a few hundred lines. Every line already spoken is kept — \
         wait a while and render again. If this happens before any line is \
         spoken, check your internet connection, VPN or firewall"
    } else if handshake_rejected(reason) {
        // D-205. A handshake rejection only reaches here when it is *not* a
        // 403 or 401 — `stale_tool` takes those out as permanent before any
        // retry — so what is left is the service saying "not now": a 429, or
        // its own trouble. Checked before DROPPED and BUSY all the same,
        // because neither of those lists matches a handshake status, which is
        // how this fell through to "could not be reached" nine times in an
        // hour.
        "Microsoft's voice service refused this machine at the door and did \
         not say it was the tool — so it is turning this machine away for \
         now. Every line already spoken is kept; wait a while and render again"
    } else if NO_ROUTE.iter().any(|marker| reason.contains(marker)) {
        "this machine could not reach Microsoft's voice service — check your \
         internet connection, then any VPN or firewall, and try again"
    } else if DROPPED.iter().any(|marker| reason.contains(marker)) {
        "the connection to the voice service dropped partway through — check \
         your internet connection and try again"
    } else if SLOW.iter().any(|marker| reason.contains(marker)) {
        "the voice service did not answer in time — check your internet \
         connection and try again"
    } else if reason.contains(CUT_SHORT) || reason.contains("IncompleteAudio") {
        "the voice service kept stopping part-way through this line — it does \
         that when it is overloaded, and a line cut off like that is not kept. \
         Render again; every line already spoken is"
    } else if reason.contains(NO_AUDIO_AGAIN) || reason.contains("ConnectionClosedBeforeAudio") {
        "the voice service answered with silence for this line several times \
         in a row — it has always spoken such a line on a later try, so render \
         again; every line already spoken is kept"
    } else if BUSY.iter().any(|marker| status_says(reason, marker)) {
        "the voice service turned this request down for now — waiting a \
         moment and trying again usually clears this"
    } else {
        "the voice service could not be reached"
    }
}

/// Turn one failed run into a shaped error, or into a reason to try again.
///
/// The shaped errors are the point. `ValueError: Invalid voice 'en-GB-Ryan'.`
/// with twenty lines of Python above it is a stack trace; "en-GB-Ryan is not
/// one of this provider's voices — run `still voices`" is an instruction.
fn interpret(error: spoonstill_media::MediaError, voice: &str, text: &str) -> Failure {
    use spoonstill_media::MediaError;

    match error {
        // The tool is not there. Nothing to wait for, and the sentence is the
        // same one the pre-flight check and the window print.
        MediaError::BinaryMissing { ref tried, .. } => Failure::Permanent(TtsError::Unavailable {
            provider: ID.to_owned(),
            detail: how_to_install(tried).to_string(),
        }),
        // We killed it. Either the line is enormous or the socket is wedged;
        // both are worth one more go with a fresh connection.
        MediaError::Timeout { waited, .. } => Failure::Transient(format!(
            "it did not finish within {:.0}s",
            waited.as_secs_f64()
        )),
        // Spawning failed for a reason other than "not found" — under a worker
        // pool that is a resource limit, which passes.
        MediaError::Spawn { ref source, .. } => {
            Failure::Transient(format!("could not start it: {source}"))
        }
        MediaError::Exit { ref stderr, .. } => {
            let said = last_line(stderr);
            match classify(stderr) {
                Fault::Transient => Failure::Transient(said),
                // D-205: the service refused this client at the handshake.
                // `Unavailable` rather than `NoAudio`, because nothing is
                // wrong with the line — the provider cannot run until it is
                // upgraded, which is exactly what that variant is for.
                Fault::Permanent if stale_tool(&said) => {
                    Failure::Permanent(TtsError::Unavailable {
                        provider: ID.to_owned(),
                        detail: STALE_TOOL.to_owned(),
                    })
                }
                Fault::Permanent if said.contains("Invalid voice") => {
                    Failure::Permanent(TtsError::BadRequest {
                        provider: ID.to_owned(),
                        detail: format!(
                            "{voice:?} is not one of this provider's voices — \
                             run `still voices` to see the ones that are"
                        ),
                    })
                }
                // `NoAudioReceived` means two different things depending on
                // how much was asked for, and the author's own `setuptts`
                // learned the difference in production: it retries no-audio at
                // full size once and then re-splits smaller.
                //
                // On a line short enough to read at a glance, it is the truth
                // — there is nothing in it to say. On a long one it is also
                // what the service does when a payload does not suit it, and a
                // second request can succeed where the first did not.
                Fault::Permanent if said.contains("NoAudioReceived") => {
                    // D-195: an ordinary sentence the voice can read is not
                    // the line's fault. Twelve of these in the author's log
                    // all spoke on the next render, unchanged — so it is
                    // asked again, and only a line with no words in it, or
                    // in a script the voice cannot read, is refused at once.
                    if text.chars().count() <= EXAMINABLE_CHARS && worth_asking_again(text, voice) {
                        Failure::Transient(NO_AUDIO_AGAIN.to_owned())
                    } else if text.chars().count() <= EXAMINABLE_CHARS {
                        Failure::Permanent(TtsError::NoAudio {
                            provider: ID.to_owned(),
                            text: opening(text),
                            later: false,
                            // The line being empty of words is one cause and
                            // was the only one named. A voice that cannot read
                            // the script is the other, it is the likelier one
                            // the moment the line is not in Latin, and blaming
                            // the operator's perfectly good sentence for it
                            // sent them looking in the wrong place (D-158).
                            detail: wrong_script(text, voice).unwrap_or_else(|| {
                                format!(
                                    "the service accepted the request for {voice} and returned \
                                     no audio. A line with no speakable words in it — only \
                                     punctuation, digits or symbols — does this."
                                )
                            }),
                        })
                    } else {
                        Failure::Transient(format!(
                            "the service returned no audio for {} characters",
                            text.chars().count()
                        ))
                    }
                }
                Fault::Permanent => Failure::Permanent(TtsError::NoAudio {
                    provider: ID.to_owned(),
                    text: opening(text),
                    detail: said,
                    later: false,
                }),
            }
        }
        other => Failure::Transient(other.to_string()),
    }
}

/// Whether these bytes could be an audio file at all.
///
/// `edge-tts` writes an MP3 today. This does not require one: it refuses only
/// what is not any container we could hand to FFmpeg — an HTML error page, a
/// JSON refusal, a fragment of a Python traceback. A truncated MP3 still passes
/// here and is caught downstream, where duration is measured (D-021); the point
/// of this check is to name the *provider* when the provider is what went
/// wrong, instead of surfacing it two steps later as "FFmpeg could not read
/// the narration".
fn looks_like_audio(head: &[u8]) -> bool {
    match head {
        [] => false,
        // MPEG frame sync, in the two shapes a bare MP3 starts with.
        [0xFF, b, ..] if b & 0xE0 == 0xE0 => true,
        _ => {
            const CONTAINERS: &[&[u8]] = &[
                b"ID3",              // MP3 with a tag
                b"RIFF",             // WAV
                b"OggS",             // Ogg / Opus
                b"fLaC",             // FLAC
                b"\x1A\x45\xDF\xA3", // Matroska / WebM
                b"\x00\x00\x00",     // ISO-BMFF: a box length, then `ftyp`
            ];
            CONTAINERS.iter().any(|magic| head.starts_with(magic))
        }
    }
}

/// The three files one attempt at one line works with, all of them
/// temporaries beside the destination.
#[derive(Clone, Copy)]
struct Attempt<'a> {
    /// The words, for `--file` (D-016: never an argument).
    script: &'a Path,
    /// Where the audio lands.
    audio: &'a Path,
    /// Where the service's own timings for the line land (D-215).
    account: &'a Path,
    /// How long it may take.
    limit: Duration,
}

/// Microsoft's neural voices, via `edge-tts`.
#[derive(Debug, Clone)]
pub struct Edge {
    program: PathBuf,
    retry: Retry,
    pace: Pace,
}

impl Edge {
    /// Use whichever binary the environment names, else the one this machine
    /// has.
    ///
    /// The override wins and is taken verbatim; otherwise
    /// [`spoonstill_media::tools::locate`] resolves it to an absolute path.
    /// **`PATH` alone is not enough** — D-103 for FFmpeg, D-104 for this: a
    /// macOS app launched from Finder gets launchd's
    /// `/usr/bin:/bin:/usr/sbin:/sbin`, and `pipx` and `brew` put `edge-tts`
    /// on neither. The window reported the voice service as missing on a
    /// machine that had it installed, and pressing Install did not help,
    /// because the installers were reached by bare name too.
    #[must_use]
    pub fn from_env() -> Self {
        Edge {
            program: std::env::var_os(EDGE_TTS_ENV).map_or_else(default_program, PathBuf::from),
            retry: Retry::default(),
            pace: Pace::service(),
        }
    }

    /// Use an explicitly located binary — what a packaged build does, and what
    /// a test does.
    #[must_use]
    pub fn at(program: impl Into<PathBuf>) -> Self {
        Edge {
            program: program.into(),
            retry: Retry::default(),
            pace: Pace::service(),
        }
    }

    /// Change how hard this provider tries before it gives up.
    #[must_use]
    pub const fn with_retry(mut self, retry: Retry) -> Self {
        self.retry = retry;
        self
    }

    /// Change how this provider spaces its requests (D-195). A test against
    /// a stand-in tool asks for [`Pace::unpaced`]; nothing else should.
    #[must_use]
    pub const fn with_pace(mut self, pace: Pace) -> Self {
        self.pace = pace;
        self
    }

    /// The binary this provider will run.
    #[must_use]
    pub fn program(&self) -> &Path {
        &self.program
    }

    /// One attempt at one line, at its turn: every request waits on the
    /// machine-wide gate (D-195), because a throttled service is one this
    /// whole process shares, not one render's. `None` for a run stopped before
    /// it was sent.
    fn ask(
        &self,
        voice: &str,
        text: &str,
        knobs: &Knobs,
        files: &Attempt<'_>,
        cancel: &Cancel,
    ) -> Option<Result<Taken, Failure>> {
        if cancel.is_requested() {
            return None;
        }
        let gate = Gate::shared();
        let slot = gate.enter(self.pace, cancel)?;
        let outcome = self.attempt_speak(voice, text, knobs, files, cancel);
        drop(slot);
        match &outcome {
            Ok(_) => gate.spoke(self.pace),
            Err(Failure::Transient(reason)) if worth_a_round(reason, gate.has_spoken()) => {
                gate.refused(self.pace, reason);
            }
            Err(_) => {}
        }
        Some(outcome)
    }

    /// One attempt at one line: run the tool, then check what it wrote.
    ///
    /// The audio lands on `audio`, a temporary beside the destination. Moving
    /// it into place is the caller's last act, after the last thing that can
    /// fail has not.
    fn attempt_speak(
        &self,
        voice: &str,
        text: &str,
        knobs: &Knobs,
        files: &Attempt<'_>,
        cancel: &Cancel,
    ) -> Result<Taken, Failure> {
        let Attempt {
            script,
            audio,
            account,
            limit,
        } = *files;
        // Never read an earlier attempt's account as this one's.
        let _ = std::fs::remove_file(account);

        let mut command = FfmpegCommand::new(&self.program);
        command
            .arg("--voice")
            .arg(voice)
            .arg("--rate")
            .arg(&knobs.rate)
            .arg("--volume")
            .arg(&knobs.volume)
            .arg("--pitch")
            .arg(&knobs.pitch)
            .arg("--file")
            .arg(script)
            .arg("--write-media")
            .arg(audio)
            // The service's own timings for the line, kept only long enough
            // to check the audio against them (D-215). Sentence boundaries:
            // no word the operator wrote is in the *command*, which is what
            // D-016 logs, and the file is gone before this call returns.
            .arg("--write-subtitles")
            .arg(account);

        let how = command.display();
        let outcome = command
            .spawn()
            .and_then(|child| {
                // The same wait the join and the scene render use (D-186).
                // A line can take a minute; before this, Stop meant waiting
                // for it. No grace (D-206): the `q` that asks FFmpeg to finish
                // is a byte `edge-tts` never reads, so the two seconds it buys
                // FFmpeg were two seconds of nothing after every Stop. What it
                // wrote is a partial file this attempt removes either way.
                child.wait_until_cancellable_with(limit, cancel, Duration::ZERO)
            })
            .and_then(spoonstill_media::Finished::ok);

        // Whatever happened, a failed attempt leaves no half-file for the next
        // one to append to or for the caller to mistake for output.
        let finished = match outcome {
            Ok(finished) => finished,
            Err(e) => {
                let _ = std::fs::remove_file(audio);
                return Err(interpret(e, voice, text));
            }
        };

        // `edge-tts` reports some refusals by exiting zero and writing nothing
        // — the failure mode a bare exit-status check calls success.
        let bytes = std::fs::metadata(audio).map(|m| m.len()).unwrap_or(0);
        if bytes == 0 {
            let _ = std::fs::remove_file(audio);
            if worth_asking_again(text, voice) {
                return Err(Failure::Transient(NO_AUDIO_AGAIN.to_owned()));
            }
            return Err(Failure::Permanent(TtsError::NoAudio {
                provider: ID.to_owned(),
                text: opening(text),
                later: false,
                detail: if finished.stderr.trim().is_empty() {
                    format!("the service accepted the request for {voice} and returned no audio")
                } else {
                    last_line(&finished.stderr)
                },
            }));
        }

        let head = head_of(audio).unwrap_or_default();
        if !looks_like_audio(&head) {
            let _ = std::fs::remove_file(audio);
            return Err(Failure::Transient(format!(
                "it wrote {bytes} bytes that are not an audio file"
            )));
        }

        // Exit zero and an audio file is not yet a line (D-215): an `edge-tts`
        // older than 7.4 returns both when the service closes the connection
        // half-way through, and the half it got is then kept for ever, because
        // the speech cache never asks twice (D-084).
        let said = std::fs::read_to_string(account).ok();
        let _ = std::fs::remove_file(account);
        if let Some(why) = cut_short(text, bytes, &head, said.as_deref()) {
            let _ = std::fs::remove_file(audio);
            return Err(Failure::Transient(format!("{CUT_SHORT} — {why}")));
        }

        Ok(Taken {
            spoken: Spoken {
                bytes,
                how,
                voice: voice.to_owned(),
                attempts: 1,
            },
            account: said.unwrap_or_default(),
        })
    }

    /// One piece of a line: write it, say it, retry it if the service faltered.
    fn say_one(
        &self,
        voice: &str,
        text: &str,
        knobs: &Knobs,
        destination: &Path,
        audio: &Path,
        cancel: &Cancel,
    ) -> Result<Spoken, TtsError> {
        let script = atomic::partial_path(&destination.with_extension("txt"));
        write_script(&script, text)?;
        let account = atomic::partial_path(&destination.with_extension("srt"));
        // Every request this line costs, across every round, for the log.
        let asked = std::cell::Cell::new(0u32);
        let files = Attempt {
            script: &script,
            audio,
            account: &account,
            limit: speak_timeout(text.chars().count()),
        };

        // Retries reuse the script — the words have not changed, and rewriting
        // them would be the one part of this loop that can fail for a reason
        // that has nothing to do with the service.
        //
        // **`persevere` itself is untouched by D-186**, and that is the point
        // of it taking its two halves as closures: a cancellation is a
        // `Permanent` failure — there is no version of "try again" that helps
        // — so the retry rule already knew what to do with one. What changed
        // is that the attempt asks before spending a request, and the pause
        // between attempts can be interrupted. D-094's backoff reaches
        // seconds, and a pause nothing can break into is a pause the operator
        // waits out after pressing Stop.
        //
        // **And a throttle is waited through (D-199).** `persevere`'s three
        // attempts are for a flaky socket; a service turning this machine away
        // after a few hundred lines answers again in minutes, so a line that
        // ran out of attempts that way starts another round — each one waits
        // out the gate's growing cool-down first — until the streak outlasts
        // the pace's patience. Everything else gives up exactly as before.
        let gate = Gate::shared();
        let started = std::time::Instant::now();
        let mut round = || {
            endure(
                self.retry,
                |_attempt| {
                    let Some(outcome) = self.ask(voice, text, knobs, &files, cancel) else {
                        return Err(Failure::Permanent(TtsError::Cancelled {
                            provider: ID.to_owned(),
                        }));
                    };
                    asked.set(asked.get().saturating_add(1));
                    outcome.map(|taken| taken.spoken)
                },
                |pause| cancel.sleep(pause),
                |reason| worth_a_round(reason, gate.has_spoken()),
                // Two clocks. The streak's says the service is still turning this
                // machine away; the line's own bounds the whole wait, because a
                // service that lets one line through every few minutes resets the
                // streak each time — measured on the author's 431 scenes on
                // 2026-10-07 — and without it a render could wait for hours.
                //
                // **And the line's clock yields to a service that is answering
                // (D-209).** On 2026-10-12 a Windows render waited out a throttle
                // for 61 minutes and gave up on scene 489 at 06:26:50 — while seven
                // other lines had been spoken in the 22 seconds before it. One
                // unlucky line failed the render and 181 scenes never started,
                // just as the service came back.
                || {
                    still_worth_waiting(
                        cancel.is_requested(),
                        gate.keep_waiting(self.pace),
                        gate.answered_within(ANSWERING),
                        started.elapsed(),
                        self.pace,
                    )
                },
            )
        };
        // **And a line the service answers with nothing is asked for again
        // (D-215)** — after a wait that is this line's alone. That is the
        // difference from the throttle above: the gate stays open, because
        // the service is speaking the lines either side of this one.
        let (outcome, waited_through) = outlast(
            UNANSWERED_ROUNDS,
            self.pace.unanswered,
            &mut round,
            |pause| {
                cancel.sleep(pause);
            },
            || cancel.is_requested(),
        );

        // The script is the operator's words on our disk. It goes away whether
        // the run worked or not, and before the error is even shaped. So does
        // the service's account of them.
        let _ = std::fs::remove_file(&script);
        let _ = std::fs::remove_file(&account);

        match outcome {
            Ok(spoken) => Ok(Spoken {
                attempts: asked.get().max(1),
                ..spoken
            }),
            Err((_, Failure::Permanent(error))) => Err(error),
            Err((attempts, Failure::Transient(reason))) => Err(gave_up(
                text,
                attempts,
                &reason,
                waited_through.then(|| started.elapsed()),
            )),
        }
    }
}

/// What a line that ran out of attempts is reported as.
///
/// Everything that ends here is the service's moment, never the line's:
/// `interpret` sends anything about the line or the tool down the permanent
/// arm instead. So it is worth asking for again once the rest of the film has
/// had its turn (D-231). `waited` is how long the line waited out a throttle,
/// when it did.
fn gave_up(text: &str, attempts: u32, reason: &str, waited: Option<Duration>) -> TtsError {
    TtsError::NoAudio {
        provider: ID.to_owned(),
        text: opening(text),
        later: true,
        detail: format!(
            "{} — it failed {attempts} time{}{}. The last attempt said: {reason}",
            network_hint(reason),
            if attempts == 1 { "" } else { "s" },
            waited.map_or_else(|| " in a row".to_owned(), waited_for),
        ),
    }
}

/// How recently some line must have been spoken for the service to count as
/// answering this machine (D-209). The gate's longest cool-down is two
/// minutes, so a service that is letting lines through speaks one well inside
/// this; one that is still refusing does not.
const ANSWERING: Duration = Duration::from_secs(5 * 60);

/// How many patiences a single line may wait in all, however often the
/// service answers others (D-209). A refusal is about the connection, not the
/// words, so a line refused while others are spoken is unlucky rather than
/// doomed — but nothing here waits for ever.
const LINE_CEILING: u32 = 3;

/// Whether a line the service turned away starts another round (D-199): not
/// cancelled, the streak is young enough by the gate's clock, and this line has
/// not waited a whole patience by its own — or it has, but the service is
/// answering other lines right now and the line is inside its ceiling (D-209).
fn still_worth_waiting(
    cancelled: bool,
    streak_is_young: bool,
    service_answering: bool,
    this_line_waited: Duration,
    pace: Pace,
) -> bool {
    let own_clock = if service_answering {
        pace.patience.saturating_mul(LINE_CEILING)
    } else {
        pace.patience
    };
    !cancelled && streak_is_young && this_line_waited < own_clock
}

/// How long a line waited out a throttle before it gave up, as the tail of
/// "it failed N times" (D-199).
fn waited_for(waited: Duration) -> String {
    let minutes = waited.as_secs() / 60;
    if minutes == 0 {
        format!(
            " over {} seconds of waiting for it",
            waited.as_secs().max(1)
        )
    } else {
        format!(
            " over {minutes} minute{} of waiting for it",
            if minutes == 1 { "" } else { "s" }
        )
    }
}

/// The first few bytes of a file, or nothing if it cannot be read.
fn head_of(path: &Path) -> Option<Vec<u8>> {
    use std::io::Read;
    let mut file = std::fs::File::open(path).ok()?;
    let mut head = [0u8; 8];
    let read = file.read(&mut head).ok()?;
    Some(head[..read].to_vec())
}

/// The three knobs, already validated into the forms `edge-tts` accepts.
struct Knobs {
    rate: String,
    volume: String,
    pitch: String,
}

impl Knobs {
    fn of(request: &Request<'_>) -> Result<Self, TtsError> {
        Ok(Knobs {
            rate: percent(request.setting("rate"), "rate")?,
            volume: percent(request.setting("volume"), "volume")?,
            pitch: hertz(request.setting("pitch"))?,
        })
    }
}

/// A take on disk, and the service's own timings for it.
struct Taken {
    spoken: Spoken,
    account: String,
}

impl Default for Edge {
    fn default() -> Self {
        Self::from_env()
    }
}

impl Provider for Edge {
    fn id(&self) -> &str {
        ID
    }

    fn availability(&self) -> Availability {
        availability_of(&self.program)
    }

    fn default_voice(&self) -> &str {
        DEFAULT_VOICE
    }

    /// Fetch `edge-tts` through whichever package manager this machine has.
    ///
    /// Told to run `pip install edge-tts`, an operator on a Homebrew Python
    /// meets `error: externally-managed-environment` and stops. So the
    /// candidates are tried in the order that works most often, and the first
    /// one that both exists and succeeds wins. Nothing is downloaded from us
    /// (D-062, D-012): every candidate is the platform's own package manager,
    /// run because a button that says install was pressed.
    ///
    /// **Install is also Update** (D-207). It used to return "already
    /// installed" whenever the tool would start — so on the day Microsoft
    /// began refusing `edge-tts` 7.2.7, the button D-205's message pointed at
    /// did nothing and said it had succeeded. It now makes or refreshes this
    /// application's own copy from PyPI first, which is current whatever
    /// Homebrew's formula says, and only falls back to a package manager when
    /// there is no Python to make it with and no working tool at all.
    fn install(&self) -> Result<String, TtsError> {
        let mut tried: Vec<String> = Vec::new();

        if let Some(root) = private_root() {
            match install_private(&root) {
                Ok(shown) => {
                    let installed = in_venv(&root, PROGRAM);
                    match availability_of(&installed) {
                        Availability::Ready => return Ok(shown),
                        Availability::Missing(remedy) => tried.push(format!(
                            "`{shown}` succeeded but {} will not run: {}",
                            installed.display(),
                            remedy.detail
                        )),
                    }
                }
                Err(why) => tried.push(why),
            }
        }

        // A working copy and no way to update it: running a package manager's
        // `install` over it changes nothing, so say what failed instead.
        if self.availability() == Availability::Ready {
            return Err(TtsError::Unavailable {
                provider: ID.to_owned(),
                detail: format!(
                    "{} works but could not be updated. {}",
                    self.program.display(),
                    tried.join("; ")
                ),
            });
        }

        for (program, args) in INSTALLERS {
            // Located, not named. A package manager is exactly as invisible to
            // a Finder-launched window as the tool it installs (D-104), so an
            // Install button reached by bare name reports "`pipx` is not on
            // this machine" on a machine that has all three of them.
            let mut command = FfmpegCommand::new(locate(program));
            command.args(*args);
            let shown = command.display();

            match command.spawn().and_then(|c| c.wait_until(INSTALL_TIMEOUT)) {
                Ok(finished) if finished.status.success() => {
                    // Present is not the same as runnable, and the path this
                    // provider was built with is stale by construction: the
                    // binary did not exist when `from_env` looked. Locate it
                    // again, and only then claim success.
                    let installed = locate(PROGRAM);
                    return match availability_of(&installed) {
                        Availability::Ready => Ok(shown),
                        Availability::Missing(detail) => Err(TtsError::Unavailable {
                            provider: ID.to_owned(),
                            detail: format!(
                                "`{shown}` succeeded but {PROGRAM} still cannot be run \
                                 — it landed somewhere this application does not look. \
                                 {detail}"
                            ),
                        }),
                    };
                }
                Ok(finished) => tried.push(format!(
                    "`{shown}` exited {}: {}",
                    finished.status.code().unwrap_or(-1),
                    last_line(&finished.stderr)
                )),
                // Not installed on this machine — the next candidate is the
                // point of having a list. But only `BinaryMissing` means that:
                // a `pip install` that outlived the ceiling ran, and telling
                // that operator their Python "is not on this machine" sends
                // them to install the one they have (D-123, D-192).
                Err(error) => tried.push(describe_failure(program, &error)),
            }
        }

        Err(TtsError::Unavailable {
            provider: ID.to_owned(),
            detail: format!("could not install it. {}", tried.join("; ")),
        })
    }

    /// The whole catalogue, over the same network as a line of speech — so it
    /// is retried on the same terms, and an unreadable answer is an error
    /// rather than an empty list.
    ///
    /// An empty list is the worst possible outcome here: the window would draw
    /// three hundred voices as none, with nothing wrong on screen and nothing
    /// in the log. If `edge-tts` printed something this build cannot parse, the
    /// operator is told exactly that, and shown the line we could not read.
    fn voices(&self) -> Result<Vec<Voice>, TtsError> {
        let list = |_attempt: u32| -> Result<Vec<Voice>, Failure> {
            let mut command = FfmpegCommand::new(&self.program);
            command.arg("--list-voices");
            let finished = command
                .spawn()
                .and_then(|c| c.wait_until(LIST_TIMEOUT))
                .and_then(spoonstill_media::Finished::ok)
                .map_err(|e| interpret(e, "", ""))?;

            let table = String::from_utf8_lossy(&finished.stdout);
            let voices = parse_voices(&table);
            if voices.is_empty() {
                let first = table.lines().find(|l| !l.trim().is_empty()).unwrap_or("");
                return Err(Failure::Permanent(TtsError::Unavailable {
                    provider: ID.to_owned(),
                    detail: if first.is_empty() {
                        format!("`{} --list-voices` printed nothing", self.program.display())
                    } else {
                        format!(
                            "`{} --list-voices` printed a table this build cannot read, \
                             beginning {first:?}. A newer edge-tts may have changed its \
                             output.",
                            self.program.display()
                        )
                    },
                }));
            }
            Ok(voices)
        };

        match persevere(self.retry, list, std::thread::sleep) {
            Ok(voices) => Ok(voices),
            Err((_, Failure::Permanent(error))) => Err(error),
            Err((attempts, Failure::Transient(reason))) => Err(TtsError::Unavailable {
                provider: ID.to_owned(),
                detail: format!(
                    "{} — could not list its voices after {attempts} attempt{}: {reason}",
                    network_hint(&reason),
                    if attempts == 1 { "" } else { "s" }
                ),
            }),
        }
    }

    fn speak(
        &self,
        request: &Request<'_>,
        destination: &Path,
        cancel: &Cancel,
    ) -> Result<Spoken, TtsError> {
        if request.text.trim().is_empty() {
            return Err(TtsError::BadRequest {
                provider: ID.to_owned(),
                detail: "the line is empty".to_owned(),
            });
        }

        let voice = voice_for(request);

        // A line no scene could hold is refused before the first request
        // rather than after the last one (D-095). Speaking it would take
        // minutes, normalizing it two FFmpeg passes, and the measured duration
        // would refuse it anyway.
        let characters = request.text.chars().count();
        let limit = max_line_chars();
        if characters > limit {
            return Err(TtsError::BadRequest {
                provider: ID.to_owned(),
                detail: format!(
                    "this line is {characters} characters — about {:.0} minutes of speech, \
                     and one scene holds at most {:.0} (D-021). Split it across scenes.",
                    characters as f64 / SPEECH_CHARS_PER_SECOND / 60.0,
                    spoonstill_core::project::MAX_SCENE_SECONDS / 60.0,
                ),
            });
        }

        // Every knob is validated before anything is spawned or written: a
        // typo in `project.yaml` should not cost a process, a temporary file
        // and a network round trip to discover, five hundred times.
        let knobs = Knobs::of(request)?;

        // One piece for every normal line; several for long-form, so that one
        // dropped connection costs a minute rather than the whole narration.
        let pieces = split_line(request.text, CHUNK_CHARS);
        if pieces.is_empty() {
            return Err(TtsError::BadRequest {
                provider: ID.to_owned(),
                detail: "the line is empty".to_owned(),
            });
        }

        // The temporary lives beside the destination: a rename within one
        // filesystem is atomic, one across two is a copy (D-042).
        let audio = atomic::partial_path(destination);
        // Every temporary this call makes, removed however it ends (D-123).
        // The cleanup used to be a loop *after* `join_mp3(..)?`, so a failed
        // join returned past it and left the parts in the audio cache — which
        // nothing sweeps, unlike the segment directory (D-115).
        let mut scratch = Scratch::default();
        scratch.0.push(audio.clone());
        let mut parts: Vec<PathBuf> = Vec::new();
        let mut spoken = Spoken {
            bytes: 0,
            how: String::new(),
            voice: voice.to_owned(),
            attempts: 0,
        };

        for (index, piece) in pieces.iter().enumerate() {
            let part = if pieces.len() == 1 {
                audio.clone()
            } else {
                atomic::partial_path(&destination.with_extension(format!("part{index}.mp3")))
            };
            match self.say_one(voice, piece, &knobs, destination, &part, cancel) {
                Ok(said) => {
                    spoken.bytes += said.bytes;
                    spoken.attempts = spoken.attempts.saturating_add(said.attempts);
                    // The command of the first piece, which is the one an
                    // operator would paste. The others differ only in which
                    // temporary file held the words.
                    if spoken.how.is_empty() {
                        spoken.how = said.how;
                    }
                    scratch.0.push(part.clone());
                    parts.push(part);
                }
                Err(error) => {
                    // `scratch` removes every part, and this one, on the way
                    // out — including the ones this arm used to miss.
                    scratch.0.push(part);
                    return Err(match error {
                        // Name the piece, or an operator reading "no audio for
                        // 'The harbour…'" cannot tell which of eleven requests
                        // failed.
                        TtsError::NoAudio {
                            provider,
                            text,
                            detail,
                            later,
                        } if pieces.len() > 1 => TtsError::NoAudio {
                            provider,
                            text,
                            detail: format!("{detail} (part {} of {})", index + 1, pieces.len()),
                            later,
                        },
                        other => other,
                    });
                }
            }
        }

        if pieces.len() > 1 {
            join_mp3(&parts, &audio)?;
            spoken.bytes = std::fs::metadata(&audio)
                .map(|m| m.len())
                .unwrap_or(spoken.bytes);
            spoken.how = format!("{} (and {} more parts)", spoken.how, pieces.len() - 1);
        }

        atomic::move_into_place(&audio, destination)?;
        Ok(spoken)
    }

    /// Neighbours that one voice reads, with words in them it can read.
    fn fit_together(&self, lines: &[Request<'_>]) -> usize {
        let Some(first) = lines.first() else {
            return 0;
        };
        let voice = voice_for(first);
        let mut bytes = 0;
        lines
            .iter()
            .take(SHARED_LINES)
            .take_while(|line| {
                bytes += line.text.len() + PARAGRAPH.len();
                bytes <= SHARED_BYTES
                    && voice_for(line) == voice
                    && line.settings == first.settings
                    && worth_asking_again(line.text, voice)
            })
            .count()
            .max(1)
    }

    fn speak_together(
        &self,
        lines: &[(Request<'_>, &Path)],
        ffmpeg: &Path,
        cancel: &Cancel,
    ) -> Result<Spoken, TtsError> {
        let Some((first, destination)) = lines.first() else {
            return Err(TtsError::BadRequest {
                provider: ID.to_owned(),
                detail: "there are no lines".to_owned(),
            });
        };
        let failed = |later, detail| TtsError::NoAudio {
            provider: ID.to_owned(),
            text: opening(first.text),
            detail,
            later,
        };
        let voice = voice_for(first);
        let knobs = Knobs::of(first)?;
        let words: Vec<&str> = lines.iter().map(|(line, _)| line.text.trim()).collect();
        let text = words.join(PARAGRAPH);

        // Named after the first line's take, so a render that is killed leaves
        // nothing the next one does not know how to remove (D-232).
        let script = atomic::partial_path(&destination.with_extension("txt"));
        let account = atomic::partial_path(&destination.with_extension("srt"));
        let audio = atomic::partial_path(destination);
        let samples = atomic::partial_path(&destination.with_extension("pcm"));
        let mut scratch = Scratch(vec![
            script.clone(),
            account.clone(),
            audio.clone(),
            samples.clone(),
        ]);
        write_script(&script, &text)?;
        let files = Attempt {
            script: &script,
            audio: &audio,
            account: &account,
            // Not a line's allowance: a `Multilingual` voice sent takes of 47 s
            // in 121, and a slower `rate` makes them longer. A connection that
            // goes silent is not what this waits for; `edge-tts` gives up on
            // one after a minute.
            limit: SPEAK_CEILING,
        };
        // Asked once, but a service turning this machine away is waited out as
        // a single line waits it out (D-199): giving up on the share there
        // would end the wait with eight requests in place of one.
        let gate = Gate::shared();
        let started = std::time::Instant::now();
        let mut attempts = 0u32;
        let taken = loop {
            attempts = attempts.saturating_add(1);
            match self.ask(voice, &text, &knobs, &files, cancel) {
                None => {
                    return Err(TtsError::Cancelled {
                        provider: ID.to_owned(),
                    });
                }
                Some(Ok(taken)) => break taken,
                Some(Err(Failure::Permanent(error))) => return Err(error),
                Some(Err(Failure::Transient(reason))) => {
                    let wait = worth_a_round(&reason, gate.has_spoken())
                        && still_worth_waiting(
                            cancel.is_requested(),
                            gate.keep_waiting(self.pace),
                            gate.answered_within(ANSWERING),
                            started.elapsed(),
                            self.pace,
                        );
                    if !wait {
                        return Err(failed(true, reason));
                    }
                }
            }
        };

        let io = |path: &Path| {
            let path = path.to_path_buf();
            move |source| TtsError::Io { path, source }
        };
        let mut decode = FfmpegCommand::new(ffmpeg);
        decode
            .args(["-hide_banner", "-loglevel", "error", "-nostdin", "-y"])
            .args(["-f", "mp3", "-i"])
            .arg(&audio)
            .args(["-f", "s16le", "-ac", "1", "-ar", "24000"])
            .arg(&samples);
        decode
            .spawn()
            .and_then(|child| child.wait_until_cancellable(SPEAK_BASE, cancel))
            .and_then(spoonstill_media::Finished::ok)?;
        let take = std::fs::read(&audio).map_err(io(&audio))?;
        let quiet = together::quiet(&std::fs::read(&samples).map_err(io(&samples))?);
        let pieces = together::cut(&take, &quiet, &words, &taken.account)
            .map_err(|why| failed(false, format!("the lines could not be told apart: {why}")))?;
        // All of them written before the first is moved into place.
        let mut ready = Vec::with_capacity(lines.len());
        for ((_, destination), piece) in lines.iter().zip(pieces) {
            let partial = atomic::partial_path(destination);
            scratch.0.push(partial.clone());
            std::fs::write(&partial, &take[piece]).map_err(io(&partial))?;
            ready.push((partial, *destination));
        }
        for (partial, destination) in ready {
            atomic::move_into_place(&partial, destination)?;
        }
        Ok(Spoken {
            attempts,
            ..taken.spoken
        })
    }
}

/// What the lines of a shared request are kept apart by.
const PARAGRAPH: &str = "\n\n";

/// The voice that reads a line. One the operator named is obeyed whatever the
/// line says; only the *absence* of a choice is filled in from the script
/// (D-158).
fn voice_for<'a>(request: &Request<'a>) -> &'a str {
    if request.voice.is_empty() || request.voice == "default" {
        default_voice_for(request.text)
    } else {
        request.voice
    }
}

/// Temporary files that go away however the call that made them ends (D-123).
///
/// A `Drop` rather than a cleanup loop, because a cleanup loop is only reached
/// on the paths somebody remembered. `join_mp3(..)?` was one nobody did, and
/// the parts it left behind live in the audio cache, which — unlike the segment
/// directory — has nothing that sweeps it.
///
/// The finished audio is registered too. On success it has already been renamed
/// into place, so removing it is a no-op; on a failed rename it is exactly what
/// wants removing.
#[derive(Default)]
struct Scratch(Vec<PathBuf>);

impl Drop for Scratch {
    fn drop(&mut self) {
        for path in &self.0 {
            let _ = std::fs::remove_file(path);
        }
    }
}

/// Join the pieces of one line into a single MP3, in order.
///
/// **By concatenating the bytes**, which for MPEG audio is a real join: the
/// format is a stream of self-describing frames with no container around them
/// and no index to fix up, which is why `cat a.mp3 b.mp3` has always worked.
/// No FFmpeg process, no transcode, no second copy of the audio in memory.
///
/// The one artifact is that each piece after the first begins with its
/// encoder's info frame, which decodes as about 26 ms of silence. Measured
/// against a seam in a sentence, that is a breath; against the alternative —
/// re-encoding an hour of speech to remove it — it is not worth paying for.
/// Nothing downstream is misled by it either, because the duration that
/// reaches the renderer is *measured* on the normalized artifact and never
/// added up from parts (D-021).
fn join_mp3(parts: &[PathBuf], out: &Path) -> Result<(), TtsError> {
    use std::io::{BufWriter, copy};

    let file = std::fs::File::create(out).map_err(|source| TtsError::Io {
        path: out.to_path_buf(),
        source,
    })?;
    let mut writer = BufWriter::new(file);
    for part in parts {
        let mut reader = std::fs::File::open(part).map_err(|source| TtsError::Io {
            path: part.clone(),
            source,
        })?;
        copy(&mut reader, &mut writer).map_err(|source| TtsError::Io {
            path: out.to_path_buf(),
            source,
        })?;
    }
    writer.flush().map_err(|source| TtsError::Io {
        path: out.to_path_buf(),
        source,
    })?;
    Ok(())
}

/// Put the line in a file for `edge-tts --file` to read.
///
/// Not `sync_all`: this file is deleted before the function that made it
/// returns, so durability across a power cut is a guarantee nobody needs, and
/// at n=500 it is five hundred fsyncs bought for nothing. Closing the handle
/// before the child opens it is the part that matters, and that is what
/// dropping it does.
fn write_script(path: &Path, text: &str) -> Result<(), TtsError> {
    let attempt = || -> std::io::Result<()> {
        let mut file = std::fs::File::create(path)?;
        file.write_all(text.as_bytes())?;
        file.flush()
    };
    attempt().map_err(|source| {
        // A half-written script is worse than none: `edge-tts` would speak it.
        let _ = std::fs::remove_file(path);
        TtsError::Io {
            path: path.to_path_buf(),
            source,
        }
    })
}

/// Validate a percentage knob into the `+N%` form `edge-tts` requires.
///
/// Absent means `+0%`. A value the tool would reject is caught here, with the
/// knob's name attached, rather than as a stderr line from a subprocess in the
/// middle of a 500-line batch.
fn percent(value: Option<&str>, knob: &str) -> Result<String, TtsError> {
    let Some(raw) = value.map(str::trim).filter(|v| !v.is_empty()) else {
        return Ok("+0%".to_owned());
    };
    let number = raw.trim_end_matches('%');
    let parsed: i32 = number.parse().map_err(|_| TtsError::BadRequest {
        provider: ID.to_owned(),
        detail: format!("{knob} {raw:?} is not a percentage like -10% or +25%"),
    })?;
    if !(-100..=200).contains(&parsed) {
        return Err(TtsError::BadRequest {
            provider: ID.to_owned(),
            detail: format!("{knob} {parsed}% is outside the range -100% to +200%"),
        });
    }
    Ok(format!("{parsed:+}%"))
}

/// The same, for pitch, which Edge states in hertz.
fn hertz(value: Option<&str>) -> Result<String, TtsError> {
    let Some(raw) = value.map(str::trim).filter(|v| !v.is_empty()) else {
        return Ok("+0Hz".to_owned());
    };
    let number = raw
        .trim_end_matches(|c: char| c.eq_ignore_ascii_case(&'z') || c.eq_ignore_ascii_case(&'h'));
    let parsed: i32 = number.trim().parse().map_err(|_| TtsError::BadRequest {
        provider: ID.to_owned(),
        detail: format!("pitch {raw:?} is not a shift like -20Hz or +50Hz"),
    })?;
    if !(-100..=100).contains(&parsed) {
        return Err(TtsError::BadRequest {
            provider: ID.to_owned(),
            detail: format!("pitch {parsed}Hz is outside the range -100Hz to +100Hz"),
        });
    }
    Ok(format!("{parsed:+}Hz"))
}

/// The locale part of a voice id, as a tag the platform can name (D-086).
///
/// Microsoft spells a voice `<locale>-<Name>Neural`, and for 316 of the 322
/// voices in the recorded catalogue the locale is the first two segments. The
/// other six are why this is a function:
///
/// - `iu-Cans-CA-SiqiniqNeural` — language, **script**, region. Taking two
///   segments gives `iu-Cans`, which is not a locale, which the window's
///   `Intl.DisplayNames` cannot name, and which leaves the voice listed as
///   "CA-Siqiniq".
/// - `zh-CN-liaoning-XiaobeiNeural` — language, region, and a **dialect** that
///   is not a BCP-47 subtag at all. Taking three segments gives `zh-CN-liaoning`,
///   which is equally unnameable.
///
/// So the segments are read positionally — language, then an optional
/// four-letter script, then an optional region — and anything that does not fit
/// one of those slots ends the tag rather than joining it.
fn locale_of(id: &str) -> String {
    let parts: Vec<&str> = id.split('-').collect();
    // The last segment is the voice's own name, never part of the locale.
    let Some((_, head)) = parts.split_last() else {
        return String::new();
    };
    let mut out: Vec<&str> = Vec::new();
    let mut segments = head.iter();

    // Language: two or three letters, and required.
    match segments.next() {
        Some(part) if (2..=3).contains(&part.len()) && part.chars().all(char::is_alphabetic) => {
            out.push(part);
        }
        _ => return String::new(),
    }

    let mut next = segments.next();
    // Script: exactly four letters, optional.
    if let Some(part) = next
        && part.len() == 4
        && part.chars().all(char::is_alphabetic)
    {
        out.push(part);
        next = segments.next();
    }
    // Region: two letters or three digits, optional.
    if let Some(part) = next
        && (part.len() == 2 && part.chars().all(char::is_alphabetic)
            || part.len() == 3 && part.chars().all(|c| c.is_ascii_digit()))
    {
        out.push(part);
    }

    out.join("-")
}

/// Read `edge-tts --list-voices`, which prints a fixed-width table.
///
/// Parsed by splitting on runs of two or more spaces rather than by column
/// offset: the widths follow the longest value in each column, so they differ
/// between releases and between locales. A row that does not have at least a
/// name is skipped rather than guessed at.
///
/// The `----` rule is found rather than assumed. A table with no rule — which
/// is what a future `edge-tts` that drops it would print — falls back to
/// skipping a header line whose first word is `Name`, so that a cosmetic
/// change to the tool costs an operator nothing.
fn parse_voices(table: &str) -> Vec<Voice> {
    let lines: Vec<&str> = table.lines().collect();
    let body = match lines.iter().position(|line| line.starts_with("---")) {
        Some(rule) => &lines[rule + 1..],
        None => match lines.first() {
            Some(first) if first.trim_start().starts_with("Name") => &lines[1..],
            _ => &lines[..],
        },
    };

    body.iter()
        .filter_map(|line| {
            let mut columns = line.split("  ").filter(|c| !c.trim().is_empty());
            let id = columns.next()?.trim().to_owned();
            // A name with a space in it is a wrapped line or a message, not a
            // voice — Microsoft's ids have never contained one.
            if id.is_empty() || id.contains(char::is_whitespace) {
                return None;
            }
            let locale = locale_of(&id);
            Some(Voice {
                id,
                locale,
                gender: columns.next().unwrap_or_default().trim().to_owned(),
                note: columns
                    .map(|c| c.trim())
                    .filter(|c| !c.is_empty())
                    .collect::<Vec<_>>()
                    .join(" · "),
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// D-207: this application's own `edge-tts` is preferred only while it can
    /// start. A venv whose interpreter has gone must lose to the package
    /// manager's working copy, or one Python upgrade silences every render.
    #[test]
    fn the_private_copy_is_used_only_while_its_python_exists() {
        let root = std::env::temp_dir().join(format!(
            "spoonstill-private-edge-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        let bin = in_venv(&root, PROGRAM);
        std::fs::create_dir_all(bin.parent().expect("a venv has a bin folder")).expect("mkdir");

        assert_eq!(usable_private_copy(&root), None, "nothing there yet");

        std::fs::write(&bin, b"").expect("write edge-tts");
        assert_eq!(usable_private_copy(&root), None, "no interpreter beside it");

        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(root.join("gone/python3.12"), in_venv(&root, "python"))
                .expect("symlink");
            assert_eq!(
                usable_private_copy(&root),
                None,
                "an interpreter link that leads nowhere is a copy that cannot start"
            );
            std::fs::remove_file(in_venv(&root, "python")).expect("rm link");
        }

        std::fs::write(in_venv(&root, "python"), b"").expect("write python");
        assert_eq!(usable_private_copy(&root), Some(bin));
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The private copy lives beside `runs.csv`, in the one folder machine
    /// state has (D-168), so `with_machine_state` in the gates redirects it too.
    #[test]
    fn the_private_copy_lives_with_the_rest_of_machine_state() {
        assert_eq!(
            private_root(),
            spoonstill_state::runs::config_dir().map(|d| d.join("edge-tts"))
        );
    }

    /// D-195: silence for an ordinary English sentence is asked again; a line
    /// of punctuation, or Hindi to an English voice, is still refused at once.
    #[test]
    fn silence_for_a_real_sentence_is_worth_asking_again() {
        assert!(worth_asking_again(
            "Marcus doesn't ask a single question, just pulls the file.",
            "en-US-AndrewMultilingualNeural"
        ));
        assert!(!worth_asking_again("... !!! 42", "en-US-AvaNeural"));
        assert!(!worth_asking_again("नमस्ते दुनिया", "en-GB-RyanNeural"));
        assert!(network_hint(NO_AUDIO_AGAIN).contains("render again"));
    }

    /// D-195: what the author's log said when the service stopped taking
    /// connections is a refusal; a machine with no DNS is not.
    #[test]
    fn a_connection_that_never_opened_is_a_throttle_and_says_so() {
        // Verbatim from the author's runs.csv, 2026-10-06, v0.1.19.
        let reason = "aiohttp.client_exceptions.ConnectionTimeoutError: Connection timeout \
                      to host wss://speech.platform.bing.com/consumer/speech/synthesize/\
                      readaloud/edge/v1?TrustedClientToken=[redacted]";
        assert!(
            is_refusal(reason),
            "D-199: this is how the throttle arrived"
        );
        assert_eq!(classify(reason), Fault::Transient);
        let hint = network_hint(reason);
        assert!(hint.contains("stopped answering"), "{hint}");
        assert!(hint.contains("already spoken is kept"), "{hint}");
        // A read that stalled once the line was under way is still ordinary.
        assert!(!is_refusal("asyncio.exceptions.TimeoutError"));
        assert!(!is_refusal("it did not finish within 60s"));
    }

    /// Verbatim from the author's runs.csv, 2026-10-14 — nine renders in one
    /// hour, each of them this (D-205).
    const REFUSED_AT_DOOR: &str = "aiohttp.client_exceptions.WSServerHandshakeError: 403, \
                                   message='Invalid response status', \
                                   url='wss://speech.platform.bing.com/consumer/speech/\
                                   synthesize/readaloud/edge/v1?TrustedClientToken=[redacted]'";

    /// D-205: whether an attempt counted as a refusal must not depend on a
    /// random nonce. This is why the author's nine renders on 2026-10-14 look
    /// inconsistent in `runs.csv` — 5 of them recorded a throttle, 4 did not,
    /// on the same failure.
    #[test]
    fn a_status_code_is_read_from_the_exception_and_not_from_the_url() {
        // A dropped socket, which D-195 is explicit is *not* a refusal — with
        // `429` sitting in the Sec-MS-GEC nonce, as it does about one request
        // in forty-five.
        let nonce_429 = "aiohttp.client_exceptions.ServerDisconnectedError: Server \
                         disconnected, url='wss://speech.platform.bing.com/consumer/speech/\
                         synthesize/readaloud/edge/v1?TrustedClientToken=6A5AA1D4EAFF4E9F\
                         &Sec-MS-GEC=1B7F429ACD3E55180A6C2F9D4E8B13A7&ConnectionId=9f2c\'";
        assert!(
            nonce_429.contains("429"),
            "the fixture has to carry the collision it is about"
        );
        assert!(
            !is_refusal(nonce_429),
            "a nonce is not a status code: this started a throttle cool-down on a \
             dropped socket"
        );
        assert!(
            !network_hint(nonce_429).contains("turned this request down"),
            "and it is not reported as a rate limit either"
        );

        // A real one still is, wherever the service puts it.
        assert!(is_refusal(
            "aiohttp.client_exceptions.WSServerHandshakeError: 429, message='Too Many \
             Requests', url='wss://speech.platform.bing.com/…'"
        ));
        assert!(is_refusal("edge_tts.exceptions.UnexpectedResponse: 429"));

        // And an unrecognised failure is not retried just because its URL
        // happens to read like a rate limit.
        let permanent = "SomeUnknownError: boom, url='wss://host/v1?Sec-MS-GEC=429ABCDE'";
        assert_eq!(classify(permanent), Fault::Permanent);
        assert_eq!(
            classify("edge_tts.exceptions.UnexpectedResponse: 503"),
            Fault::Transient
        );
    }

    /// D-205: a 403 at the door is a stale tool, and waiting cannot cure it.
    ///
    /// Measured 2026-10-15: the same 403 came back from a bare `edge-tts`
    /// call with no spoonstill in the path, `edge-tts` was 7.2.8 against
    /// 7.3.1 released the day before those renders, and upgrading returned
    /// audio on the first try.
    #[test]
    fn a_403_at_the_door_is_a_stale_tool_and_is_not_waited_out() {
        assert_eq!(
            classify(REFUSED_AT_DOOR),
            Fault::Permanent,
            "the line carries `aiohttp`, so the transient net would have retried it"
        );
        assert!(
            !is_refusal(REFUSED_AT_DOOR),
            "waiting an hour cannot cure a tool the service has stopped accepting"
        );
        assert!(stale_tool(REFUSED_AT_DOOR));

        // The same answer under the other library `edge-tts` has shipped
        // against. `InvalidStatusCode` is the older spelling of `InvalidStatus`.
        for other in [
            "websockets.exceptions.InvalidStatusCode: server rejected WebSocket \
             connection: HTTP 403",
            "websockets.exceptions.InvalidStatus: server rejected WebSocket \
             connection: HTTP 401",
        ] {
            assert!(stale_tool(other), "{other}");
            assert_eq!(classify(other), Fault::Permanent, "{other}");
        }

        // And the sentence an operator reads names the fix, not the traceback.
        assert!(STALE_TOOL.contains("out of date"));
        assert!(STALE_TOOL.contains("Press Install"));
        assert!(
            STALE_TOOL.contains("refusing this machine"),
            "the second reading is named after the first, not instead of it"
        );
        assert!(
            !STALE_TOOL.contains("aiohttp"),
            "no Python in a sentence written for an operator (D-105)"
        );
    }

    /// The other half of the same status line: a 429 at the door **is** a rate
    /// limit, and that one is still waited out (D-205).
    #[test]
    fn a_429_at_the_door_is_a_throttle_and_is_waited_out() {
        let busy = "aiohttp.client_exceptions.WSServerHandshakeError: 429, message='Too \
                    Many Requests', url='wss://speech.platform.bing.com/consumer/speech/\
                    synthesize/readaloud/edge/v1?TrustedClientToken=6A5AA1D4EAFF4E9F'";
        assert!(!stale_tool(busy), "429 is not the tool's fault");
        assert_eq!(classify(busy), Fault::Transient);
        assert!(is_refusal(busy), "a rate limit is what waiting is for");

        let mut calls = 0;
        let (outcome, waited) = endure(
            Retry {
                attempts: 3,
                backoff: Duration::ZERO,
            },
            |_| {
                calls += 1;
                if calls <= 7 {
                    Err(Failure::Transient(busy.to_owned()))
                } else {
                    Ok("spoken")
                }
            },
            |_| {},
            is_refusal,
            || true,
        );
        assert!(matches!(outcome, Ok("spoken")));
        assert!(waited, "the streak has to be waited through");
        assert_eq!(calls, 8, "three rounds of three, the third speaking");

        // A handshake failure that is neither is an ordinary transient: worth
        // three attempts, not worth an hour.
        let flaky = "aiohttp.client_exceptions.WSServerHandshakeError: 503, message='Service \
                     Unavailable', url='wss://speech.platform.bing.com/x'";
        assert_eq!(classify(flaky), Fault::Transient);
        assert!(!is_refusal(flaky));
        assert!(
            network_hint(flaky).contains("refused this machine at the door"),
            "{}",
            network_hint(flaky)
        );
    }

    const THROTTLED: &str = "aiohttp.client_exceptions.ConnectionTimeoutError: \
                             Connection timeout to host wss://speech.platform.bing.com";

    /// D-199, the defect itself: eight lines used their three attempts inside
    /// one throttle and failed the render. Now a refused round is followed by
    /// another while the streak is young, and the line speaks when it lifts.
    #[test]
    fn a_line_waits_through_a_throttle_and_speaks_when_it_lifts() {
        let mut calls = 0;
        let (outcome, waited) = endure(
            Retry {
                attempts: 3,
                backoff: Duration::ZERO,
            },
            |_| {
                calls += 1;
                if calls <= 7 {
                    Err(Failure::Transient(THROTTLED.to_owned()))
                } else {
                    Ok("spoken")
                }
            },
            |_| {},
            is_refusal,
            || true,
        );
        assert!(matches!(outcome, Ok("spoken")));
        assert!(waited);
        assert_eq!(calls, 8, "three rounds of three, the third speaking");
    }

    #[test]
    fn a_throttle_that_outlasts_the_patience_reports_every_attempt() {
        let mut rounds_allowed = 2;
        let (outcome, waited) = endure::<()>(
            Retry {
                attempts: 3,
                backoff: Duration::ZERO,
            },
            |_| Err(Failure::Transient(THROTTLED.to_owned())),
            |_| {},
            is_refusal,
            || {
                rounds_allowed -= 1;
                rounds_allowed >= 0
            },
        );
        match outcome {
            Err((attempts, Failure::Transient(reason))) => {
                assert_eq!(attempts, 9, "three rounds of three");
                assert!(reason.contains("ConnectionTimeoutError"));
            }
            _ => panic!("expected the throttle to be reported"),
        }
        assert!(waited);
    }

    /// Only a refusal earns another round. A dropped socket and a permanent
    /// failure end exactly where D-094 always ended them, whatever the gate
    /// says, so an offline machine is still told in seconds.
    /// D-199, found by watching the real render: a service that lets one line
    /// through every few minutes resets the streak each time, so the streak's
    /// clock alone would let a render wait for hours. The line's own clock
    /// bounds it.
    #[test]
    fn a_line_stops_waiting_after_its_own_patience_even_if_the_streak_is_young() {
        let pace = Pace::service();
        let minute = Duration::from_secs(60);
        assert!(still_worth_waiting(false, true, false, 59 * minute, pace));
        assert!(
            !still_worth_waiting(false, true, false, 60 * minute, pace),
            "the line's own clock"
        );
        assert!(
            !still_worth_waiting(false, false, false, minute, pace),
            "the streak's clock"
        );
        assert!(
            !still_worth_waiting(true, true, false, minute, pace),
            "Stop"
        );
    }

    /// D-209, the render in the Windows log of 2026-10-12: scene 489 had
    /// waited 61 minutes, and seven other lines had just been spoken. It must
    /// try again rather than fail the render — and still give up eventually,
    /// and still obey Stop and the streak's own clock.
    #[test]
    fn a_line_that_waited_its_patience_keeps_going_while_the_service_answers_others() {
        let pace = Pace::service();
        let minute = Duration::from_secs(60);
        assert!(
            still_worth_waiting(false, true, true, 61 * minute, pace),
            "the service is answering: this line was unlucky, not doomed"
        );
        assert!(
            !still_worth_waiting(false, true, true, 180 * minute, pace),
            "the ceiling"
        );
        assert!(
            !still_worth_waiting(true, true, true, 61 * minute, pace),
            "Stop"
        );
        assert!(
            !still_worth_waiting(false, false, true, 61 * minute, pace),
            "the streak's clock still applies"
        );
    }

    /// D-212: a lost network is waited out once this process has spoken —
    /// the network worked a moment ago — and still fails in seconds before,
    /// because a machine that is simply offline should be told so (D-195).
    #[test]
    fn a_lost_network_is_waited_out_only_once_lines_have_been_spoken() {
        let mac = "aiohttp.client_exceptions.ClientConnectorDNSError: Cannot connect to host \
                   speech.platform.bing.com:443 ssl:<ssl.SSLContext object at 0x10965ca10> \
                   [nodename nor servname provided, or not known]";
        let windows = "aiohttp.client_exceptions.ClientConnectorDNSError: Cannot connect to \
                       host speech.platform.bing.com:443 ssl:<ssl.SSLContext object at \
                       0x000002DD17FACA50> [getaddrinfo failed]";
        for reason in [mac, windows] {
            assert!(lost_network(reason), "{reason}");
            assert!(!worth_a_round(reason, false), "cold: say so in seconds");
            assert!(worth_a_round(reason, true), "warm: a blip, wait for it");

            let mut calls = 0;
            let (outcome, waited) = endure(
                Retry {
                    attempts: 3,
                    backoff: Duration::ZERO,
                },
                |_| {
                    calls += 1;
                    if calls <= 4 {
                        Err(Failure::Transient(reason.to_owned()))
                    } else {
                        Ok("spoken")
                    }
                },
                |_| {},
                |r| worth_a_round(r, true),
                || true,
            );
            assert!(matches!(outcome, Ok("spoken")), "{reason}");
            assert!(waited);
            assert_eq!(calls, 5);
        }
        let proxy = "aiohttp.client_exceptions.ClientProxyConnectionError: Cannot connect \
                     to host proxy:8080 [getaddrinfo failed]";
        assert!(!lost_network(proxy), "a proxy is configuration, not a blip");
        assert!(!worth_a_round("ServerDisconnected", true));
    }

    #[test]
    fn only_a_refusal_is_waited_through() {
        for reason in [
            "ServerDisconnected",
            "ClientConnectorDNSError: no such host",
        ] {
            let mut calls = 0;
            let (outcome, waited) = endure::<()>(
                Retry {
                    attempts: 3,
                    backoff: Duration::ZERO,
                },
                |_| {
                    calls += 1;
                    Err(Failure::Transient(reason.to_owned()))
                },
                |_| {},
                is_refusal,
                || true,
            );
            assert!(
                matches!(outcome, Err((3, Failure::Transient(_)))),
                "{reason}"
            );
            assert!(!waited, "{reason}");
            assert_eq!(calls, 3, "{reason}");
        }
        let mut calls = 0;
        let (outcome, _) = endure::<()>(
            Retry::default(),
            |_| {
                calls += 1;
                Err(Failure::Permanent(TtsError::Cancelled {
                    provider: ID.to_owned(),
                }))
            },
            |_| {},
            is_refusal,
            || true,
        );
        assert!(matches!(outcome, Err((1, Failure::Permanent(_)))));
        assert_eq!(calls, 1);
    }

    #[test]
    fn a_turned_away_connection_is_told_apart_from_no_network() {
        assert!(is_refusal(
            "aiohttp.client_exceptions.ClientConnectorError: Cannot connect to host \
             speech.platform.bing.com:443 ssl:<ssl.SSLContext object at 0x10ad30e40> \
             [Connect call failed ('150.171.27.10', 443)]"
        ));
        assert!(!is_refusal(
            "aiohttp.client_exceptions.ClientConnectorDNSError: Cannot connect to host \
             speech.platform.bing.com:443 ssl:default [nodename nor servname provided, or not known]"
        ));
        assert!(!is_refusal("ServerDisconnected"));
        assert!(
            !is_refusal(NO_NETWORK),
            "a dead local proxy is the operator's network"
        );
        assert!(
            network_hint(
                "aiohttp.client_exceptions.ClientConnectorError: Cannot connect to host \
                 speech.platform.bing.com:443 [Connect call failed ('150.171.27.10', 443)]"
            )
            .contains("stopped accepting connections"),
            "a throttle must not send the operator to their Wi-Fi"
        );
    }

    /// The real output of `edge-tts --list-voices` on this machine, 2026-08-26,
    /// `edge-tts 7.2.8` — 322 voices, captured rather than typed. plan.md §M2
    /// asks for a recorded fixture from the first commit, and the reason is
    /// this file: a change in the tool's output is a test failure here instead
    /// of an empty voice list in the window with nothing wrong on screen.
    const CATALOGUE: &str = include_str!("../fixtures/edge-list-voices-7.2.8.txt");

    /// The first rows of that same capture, kept inline because most tests want
    /// four voices rather than three hundred.
    const RECORDED: &str = "\
Name                               Gender    ContentCategories      VoicePersonalities
---------------------------------  --------  ---------------------  --------------------------------------
af-ZA-AdriNeural                   Female    General                Friendly, Positive
af-ZA-WillemNeural                 Male      General                Friendly, Positive
en-US-AvaNeural                    Female    Conversation, Copilot  Expressive, Caring, Pleasant, Friendly
en-GB-RyanNeural                   Male      General                Friendly, Positive
";

    #[test]
    fn the_recorded_voice_table_parses_into_voices() {
        let voices = parse_voices(RECORDED);

        assert_eq!(voices.len(), 4);
        assert_eq!(voices[2].id, "en-US-AvaNeural");
        assert_eq!(voices[2].locale, "en-US");
        assert_eq!(voices[2].gender, "Female");
        assert!(voices[2].note.contains("Expressive"));
        assert!(
            voices.iter().any(|v| v.id == DEFAULT_VOICE),
            "the voice we default to must exist in the service's own list"
        );
    }

    /// Every row of the real catalogue, not a hand-picked four. A parser that
    /// drops one row in three hundred passes a four-row test and loses a voice
    /// an operator was using.
    #[test]
    fn every_voice_in_the_recorded_catalogue_parses() {
        let voices = parse_voices(CATALOGUE);
        let rows = CATALOGUE.lines().count() - 2; // header, rule

        assert_eq!(voices.len(), rows, "every row is a voice");
        assert!(
            voices
                .iter()
                .all(|v| !v.id.is_empty() && !v.gender.is_empty()),
            "no row loses its name or its gender"
        );
        assert!(
            voices.iter().all(|v| !v.locale.is_empty()),
            "every voice can be filed under a language: {:?}",
            voices
                .iter()
                .filter(|v| v.locale.is_empty())
                .map(|v| &v.id)
                .collect::<Vec<_>>()
        );
        assert!(
            voices.iter().all(|v| v.id.starts_with(&v.locale)),
            "a locale that is not the head of its own id is a parse, not a fact"
        );
    }

    /// The six voices in the catalogue whose ids are not `xx-YY-Name`. These
    /// are the whole reason `locale_of` exists; if a future catalogue drops
    /// them the rule still has to be right for the next odd shape.
    #[test]
    fn a_script_subtag_stays_and_a_dialect_does_not() {
        assert_eq!(locale_of("af-ZA-AdriNeural"), "af-ZA");
        assert_eq!(locale_of("en-US-AvaNeural"), "en-US");
        // Language, script, region: the script belongs to the locale.
        assert_eq!(locale_of("iu-Cans-CA-SiqiniqNeural"), "iu-Cans-CA");
        assert_eq!(locale_of("iu-Latn-CA-TaqqiqNeural"), "iu-Latn-CA");
        // Language, region, dialect: the dialect is not a BCP-47 subtag, so it
        // is not smuggled into one.
        assert_eq!(locale_of("zh-CN-liaoning-XiaobeiNeural"), "zh-CN");
        assert_eq!(locale_of("zh-CN-shaanxi-XiaoniNeural"), "zh-CN");
        // Nonsense keeps an empty locale rather than a wrong one.
        assert_eq!(locale_of("Nonsense"), "");
        assert_eq!(locale_of(""), "");
    }

    #[test]
    fn a_table_with_no_rows_is_empty_rather_than_a_row_of_dashes() {
        let header = RECORDED.lines().take(2).collect::<Vec<_>>().join("\n");
        assert!(parse_voices(&header).is_empty());
        assert!(parse_voices("").is_empty());
    }

    /// A future `edge-tts` that stops printing the rule must not silently
    /// produce zero voices — that is the failure that looks like nothing.
    #[test]
    fn a_table_without_its_rule_still_parses() {
        let ruleless: String = RECORDED
            .lines()
            .filter(|line| !line.starts_with("---"))
            .collect::<Vec<_>>()
            .join("\n");
        let voices = parse_voices(&ruleless);
        assert_eq!(voices.len(), 4, "{voices:?}");
        assert_eq!(voices[0].id, "af-ZA-AdriNeural");
    }

    #[test]
    fn knobs_default_to_no_change_and_normalize_their_sign() {
        assert_eq!(percent(None, "rate").expect("absent is fine"), "+0%");
        assert_eq!(percent(Some(""), "rate").expect("blank is absent"), "+0%");
        assert_eq!(percent(Some("10"), "rate").expect("bare number"), "+10%");
        assert_eq!(
            percent(Some("+10%"), "rate").expect("already signed"),
            "+10%"
        );
        assert_eq!(percent(Some("-25%"), "rate").expect("negative"), "-25%");
        assert_eq!(hertz(None).expect("absent is fine"), "+0Hz");
        assert_eq!(hertz(Some("-20Hz")).expect("negative"), "-20Hz");
        assert_eq!(hertz(Some("5")).expect("bare number"), "+5Hz");
    }

    #[test]
    fn a_knob_that_is_not_a_number_is_refused_before_the_process_starts() {
        let error = percent(Some("fast"), "rate").expect_err("not a percentage");
        assert!(error.to_string().contains("fast"), "{error}");
        assert!(
            error.to_string().contains("rate"),
            "the knob is named: {error}"
        );
        assert!(percent(Some("400%"), "rate").is_err(), "outside the range");
        assert!(hertz(Some("+900Hz")).is_err(), "outside the range");
    }

    #[test]
    fn an_empty_line_is_refused_without_spawning_anything() {
        // The program name is deliberately nonsense: reaching the process
        // boundary at all would fail this test rather than pass it slowly.
        let edge = Edge::at("/nonexistent/edge-tts").with_pace(Pace::unpaced());
        let error = edge
            .speak(
                &Request {
                    text: "   ",
                    voice: "en-US-AvaNeural",
                    settings: &[],
                },
                Path::new("/nonexistent/out.mp3"),
                &Cancel::new(),
            )
            .expect_err("an empty line");
        assert!(matches!(error, TtsError::BadRequest { .. }), "{error}");
    }

    /// A bad knob must be caught before a file is created, not after — the
    /// temporary would be left behind on a path this function never returns to.
    #[test]
    fn a_bad_knob_is_refused_before_the_script_is_written() {
        let directory = std::env::temp_dir().join(format!(
            "spoonstill-edge-knob-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        std::fs::create_dir_all(&directory).expect("a temporary directory");

        let settings = vec![("rate".to_owned(), "quickly".to_owned())];
        let error = Edge::at("/nonexistent/edge-tts")
            .with_pace(Pace::unpaced())
            .speak(
                &Request {
                    text: "A line worth saying.",
                    voice: "en-US-AvaNeural",
                    settings: &settings,
                },
                &directory.join("out.mp3"),
                &Cancel::new(),
            )
            .expect_err("a knob that is not a number");

        assert!(matches!(error, TtsError::BadRequest { .. }), "{error}");
        let left = std::fs::read_dir(&directory)
            .expect("readable")
            .filter_map(Result::ok)
            .map(|e| e.file_name())
            .collect::<Vec<_>>();
        assert!(left.is_empty(), "nothing is left behind: {left:?}");
        let _ = std::fs::remove_dir_all(&directory);
    }

    /// D-105. What the operator reads is a sentence; what the window presses
    /// is `install`; what the bundle keeps is `detail`. The old version of
    /// this test asserted that the operator's sentence contained
    /// `pip install edge-tts` and an environment variable, which is precisely
    /// the message that made D-105 necessary — so it asserts the opposite now.
    #[test]
    fn a_missing_binary_reports_a_remedy_and_not_a_command_line() {
        let edge = Edge::at("/nonexistent/edge-tts").with_pace(Pace::unpaced());
        match edge.availability() {
            Availability::Missing(remedy) => {
                assert_eq!(
                    remedy.install.as_deref(),
                    Some(ID),
                    "without this the window has no button to draw"
                );
                assert!(remedy.need.contains("edge-tts"), "{}", remedy.need);
                assert!(
                    !remedy.need.contains("pip install"),
                    "an operator without a terminal cannot run this: {}",
                    remedy.need
                );
                assert!(
                    !remedy.need.contains(EDGE_TTS_ENV),
                    "an environment variable is not an instruction: {}",
                    remedy.need
                );
                // Neither is lost — both moved to the half nobody has to read.
                assert!(
                    remedy.detail.contains("/nonexistent/edge-tts"),
                    "{}",
                    remedy.detail
                );
                assert!(remedy.detail.contains(EDGE_TTS_ENV), "{}", remedy.detail);
            }
            Availability::Ready => panic!("a binary that is not there cannot be ready"),
        }
    }

    /// A missing binary in the middle of a render says the same sentence the
    /// pre-flight check does — and says it once, without three attempts and
    /// six seconds of pauses first.
    #[test]
    fn a_missing_binary_is_not_retried_and_names_the_fix() {
        let directory = std::env::temp_dir().join(format!(
            "spoonstill-edge-missing-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        std::fs::create_dir_all(&directory).expect("a temporary directory");

        let started = std::time::Instant::now();
        let error = Edge::at("/nonexistent/edge-tts")
            .with_pace(Pace::unpaced())
            .speak(
                &Request {
                    text: "A line worth saying.",
                    voice: "en-US-AvaNeural",
                    settings: &[],
                },
                &directory.join("out.mp3"),
                &Cancel::new(),
            )
            .expect_err("no binary");

        assert!(matches!(error, TtsError::Unavailable { .. }), "{error}");
        // The same words as the pre-flight check and the window, which is the
        // whole point of `how_to_install` being one constructor — asserted
        // against that constructor rather than against a copy of its text, so
        // rewording the sentence cannot make the two drift apart (D-105).
        let expected = how_to_install(std::path::Path::new("/nonexistent/edge-tts"));
        assert!(error.to_string().contains(&expected.need), "{error}");
        assert!(error.to_string().contains(&expected.detail), "{error}");
        assert!(
            started.elapsed() < Duration::from_secs(1),
            "a permanent failure must not sit through the backoff"
        );

        let left = std::fs::read_dir(&directory)
            .expect("readable")
            .filter_map(Result::ok)
            .map(|e| e.file_name())
            .collect::<Vec<_>>();
        assert!(left.is_empty(), "the script is removed too: {left:?}");
        let _ = std::fs::remove_dir_all(&directory);
    }

    // ---- classification -------------------------------------------------
    //
    // Every string below is real stderr from `edge-tts 7.2.8`, captured on
    // this machine on 2026-08-26. Described failures are the ones a classifier
    // gets wrong.

    /// A line of only punctuation. The service accepts the request, sends no
    /// audio, and the tool raises. Saying it again will do the same thing.
    const NO_AUDIO: &str = "\
Traceback (most recent call last):
  File \"/opt/homebrew/lib/python3.14/site-packages/edge_tts/communicate.py\", line 562, in __stream
    raise NoAudioReceived(
        \"No audio was received. Please verify that your parameters are correct.\"
    )
edge_tts.exceptions.NoAudioReceived: No audio was received. Please verify that your parameters are correct.
";

    /// A voice that does not exist. Caught by the tool before any network.
    const BAD_VOICE: &str = "\
  File \"/opt/homebrew/lib/python3.14/site-packages/edge_tts/data_classes.py\", line 40, in validate_string_param
    raise ValueError(f\"Invalid {param_name} '{param_value}'.\")
ValueError: Invalid voice 'not-a-voice'.
";

    /// The network is not there. Captured through an unreachable proxy, which
    /// is the same exception a dropped connection raises.
    const NO_NETWORK: &str = "\
  File \"/opt/homebrew/lib/python3.14/site-packages/aiohttp/connector.py\", line 1321, in _wrap_create_connection
    raise client_error(req.connection_key, exc) from exc
aiohttp.client_exceptions.ClientProxyConnectionError: Cannot connect to host 127.0.0.1:9 ssl:<ssl.SSLContext object at 0x10b01b790> [Connect call failed ('127.0.0.1', 9)]
";

    /// A machine with no route to the service at all — real stderr reported
    /// from an operator's Mac on 2026-08-31 (D-141). `--list-voices` never got
    /// a socket open, so this is what an offline or DNS-blocked machine
    /// produces, not what a dropped mid-render connection produces.
    const DNS_UNREACHABLE: &str = "\
aiohttp.client_exceptions.ClientConnectorDNSError: Cannot connect to host speech.platform.bing.com:443 ssl:<ssl.SSLContext object at 0x102ca4c40> [nodename nor servname provided, or not known]
";

    #[test]
    fn a_failure_the_service_will_repeat_is_not_retried() {
        assert_eq!(classify(NO_AUDIO), Fault::Permanent);
        assert_eq!(classify(BAD_VOICE), Fault::Permanent);
        assert_eq!(
            classify(""),
            Fault::Permanent,
            "an unrecognised failure is not retried three times at n=500"
        );
    }

    #[test]
    fn a_failure_the_network_caused_is_retried() {
        assert_eq!(classify(NO_NETWORK), Fault::Transient);
        assert_eq!(
            classify("edge_tts.exceptions.WebSocketError: Received 403"),
            Fault::Transient,
            "the token moved, or a proxy is having a moment"
        );
        assert_eq!(
            classify("edge_tts.exceptions.UnknownResponse: unexpected message"),
            Fault::Transient
        );
        assert_eq!(
            classify(DNS_UNREACHABLE),
            Fault::Transient,
            "a machine offline right now may not be offline on the next attempt"
        );
    }

    /// D-141: the reason a retry loop gives up is shown to an operator, not
    /// only logged for one — so it has to say something a non-Python-reader
    /// can act on, and it must not claim a cause the reason does not support.
    #[test]
    fn network_hint_names_a_cause_worth_acting_on() {
        assert!(
            network_hint(DNS_UNREACHABLE).contains("internet connection"),
            "the exact failure this decision was written about"
        );
        assert!(
            network_hint(NO_NETWORK).contains("internet connection"),
            "a refused connection is the same bucket as a DNS failure — \
             neither ever opened a socket"
        );
        assert!(
            network_hint("edge_tts.exceptions.WebSocketError: Received 403")
                .contains("dropped partway"),
            "403 here means the anti-abuse token moved mid-session, not that \
             the machine has no route"
        );
        assert!(network_hint("a TimeoutError occurred").contains("did not answer in time"));
        assert!(network_hint("HTTP 429 Too Many Requests").contains("turned this request down"));
        assert!(
            network_hint(
                "aiohttp.client_exceptions.ClientConnectorDNSError: Cannot connect to host \
                 speech.platform.bing.com:443 ssl:None [getaddrinfo failed]"
            )
            .contains("internet connection"),
            "D-071: this build targets Windows too, whose gaierror text \
             differs from macOS's — the class name and the Windows text both \
             have to reach the same bucket"
        );
        assert_eq!(
            network_hint("something this build has never seen"),
            "the voice service could not be reached",
            "an unrecognised reason gets the honest generic sentence, never a \
             guessed cause"
        );
    }

    /// The trap this classifier is shaped around: a permanent failure whose
    /// traceback passes through the network stack on its way out. The
    /// outermost exception is the true one, and it is on the last line.
    #[test]
    fn a_permanent_failure_wrapped_in_network_frames_is_still_permanent() {
        let mixed = format!(
            "  File \"aiohttp/client.py\", line 1, in request\n{}",
            NO_AUDIO
        );
        assert_eq!(classify(&mixed), Fault::Permanent);
    }

    #[test]
    fn a_bad_voice_is_reported_as_a_bad_voice_and_not_as_a_traceback() {
        let error = spoonstill_media::MediaError::Exit {
            program: "edge-tts".to_owned(),
            command: "edge-tts".to_owned(),
            code: Some(1),
            stderr: BAD_VOICE.to_owned(),
        };
        match interpret(error, "not-a-voice", "A line.") {
            Failure::Permanent(TtsError::BadRequest { detail, .. }) => {
                assert!(detail.contains("not-a-voice"), "{detail}");
                assert!(
                    detail.contains("still voices"),
                    "names the way out: {detail}"
                );
                assert!(!detail.contains("Traceback"), "{detail}");
            }
            Failure::Permanent(other) => panic!("wrong error: {other}"),
            Failure::Transient(reason) => panic!("a bad voice is not transient: {reason}"),
        }
    }

    #[test]
    fn a_line_with_nothing_speakable_in_it_names_the_line_and_the_cause() {
        let error = spoonstill_media::MediaError::Exit {
            program: "edge-tts".to_owned(),
            command: "edge-tts".to_owned(),
            code: Some(1),
            stderr: NO_AUDIO.to_owned(),
        };
        match interpret(error, "en-US-AvaNeural", "...") {
            Failure::Permanent(error @ TtsError::NoAudio { .. }) => {
                // The same answer however often it is asked, so a render does
                // not ask again later (D-231).
                assert!(!error.worth_asking_later(), "{error}");
                let TtsError::NoAudio { text, detail, .. } = error else {
                    unreachable!()
                };
                assert_eq!(text, "...");
                assert!(detail.contains("punctuation"), "{detail}");
            }
            Failure::Permanent(other) => panic!("wrong error: {other}"),
            Failure::Transient(reason) => panic!("this one repeats: {reason}"),
        }
    }

    /// D-231: an `edge-tts` older than 7.4 is said to be, with the fix named;
    /// a current one, and an answer with no version in it, say nothing.
    #[test]
    fn an_edge_tts_older_than_7_4_is_said_to_be() {
        let old = outdated_from("edge-tts 7.3.1\n").expect("7.3.1 is older");
        assert!(old.starts_with(OUTDATED_OPENING), "{old}");
        assert!(old.contains("7.3.1"), "{old}");
        assert!(old.contains("still voices --install"), "{old}");
        assert!(outdated_from("edge-tts 6.1.19").is_some());
        assert_eq!(outdated_from("edge-tts 7.4.0"), None);
        assert_eq!(outdated_from("edge-tts 7.4.2"), None);
        assert_eq!(outdated_from("edge-tts 8.0.0"), None);
        assert_eq!(
            outdated_from("edge-tts 7.4.0rc1"),
            None,
            "a pre-release is its release"
        );
        assert_eq!(outdated_from("edge-tts"), None, "no number, no claim");
        assert_eq!(outdated_from(""), None);
        assert_eq!(version_in("edge-tts 7.3.1"), Some((7, 3, 1)));
        assert_eq!(version_in("usage: edge-tts [-h]"), None);
    }

    /// The check before a render already ran `--version`; `outdated` uses
    /// that answer rather than starting Python again, uses it once, and only
    /// for the program that gave it (D-231).
    #[test]
    fn the_version_the_check_read_is_used_once_and_only_for_its_program() {
        // Neither is ever made, so any answer here came from what was kept.
        let dir = std::env::temp_dir().join(format!("spoonstill-version-{}", std::process::id()));
        let checked = dir.join("checked-edge-tts");
        let other = dir.join("other-edge-tts");

        keep_version(&checked, "edge-tts 7.3.1\n ".to_owned());
        assert_eq!(
            outdated(&other),
            None,
            "another program's answer is not this one's"
        );
        keep_version(&checked, "edge-tts 7.3.1\n ".to_owned());
        let said = outdated(&checked).expect("the kept answer, without a spawn");
        assert!(said.contains("7.3.1"), "{said}");
        assert_eq!(
            outdated(&checked),
            None,
            "taken: asked again, it runs the program, which here does not exist"
        );
    }

    /// A line that ran out of attempts is the service's moment, so the render
    /// asks for it again after the rest (D-231) — and the sentence an operator
    /// reads is the one it always was.
    #[test]
    fn a_line_that_ran_out_of_attempts_is_worth_asking_for_later() {
        let silence = gave_up(
            "Everyone went out. Fast.",
            15,
            NO_AUDIO_AGAIN,
            Some(Duration::from_secs(5 * 60)),
        );
        assert!(silence.worth_asking_later(), "{silence}");
        let said = silence.to_string();
        assert!(said.contains("answered with silence"), "{said}");
        assert!(
            said.contains("it failed 15 times over 5 minutes of waiting for it"),
            "{said}"
        );

        let dropped = gave_up(
            "A line.",
            3,
            "aiohttp.client_exceptions.ServerDisconnected",
            None,
        );
        assert!(dropped.worth_asking_later(), "{dropped}");
        assert!(
            dropped.to_string().contains("3 times in a row"),
            "{dropped}"
        );

        // And what is the line's or the tool's never is.
        let error = spoonstill_media::MediaError::Exit {
            program: "edge-tts".to_owned(),
            command: "edge-tts".to_owned(),
            code: Some(1),
            stderr: BAD_VOICE.to_owned(),
        };
        let Failure::Permanent(bad_voice) = interpret(error, "not-a-voice", "A line.") else {
            panic!("a bad voice is permanent");
        };
        assert!(!bad_voice.worth_asking_later(), "{bad_voice}");
    }

    /// Our own timeout is always worth another go: a wedged socket and a very
    /// long line look identical from here, and the second attempt gets a fresh
    /// connection.
    #[test]
    fn a_timeout_is_transient() {
        let error = spoonstill_media::MediaError::Timeout {
            command: "edge-tts".to_owned(),
            waited: Duration::from_secs(90),
        };
        match interpret(error, "en-US-AvaNeural", "A line.") {
            Failure::Transient(reason) => assert!(reason.contains("90"), "{reason}"),
            Failure::Permanent(error) => panic!("a timeout is worth retrying: {error}"),
        }
    }

    // ---- long form (D-095) ----------------------------------------------

    /// The normal case, and the one that must not change: a line that fits is
    /// one request, unsplit, exactly as it was written.
    #[test]
    fn a_line_that_fits_is_never_split() {
        let line = "The harbour was empty by the time we arrived.";
        assert_eq!(split_line(line, CHUNK_CHARS), vec![line]);
        assert_eq!(split_line("  padded  ", CHUNK_CHARS), vec!["padded"]);
        assert!(split_line("   ", CHUNK_CHARS).is_empty());
    }

    /// A seam between two requests is a seam in the speech, so it goes where a
    /// reader would have paused: a paragraph break first, then a sentence end.
    #[test]
    fn a_long_line_is_cut_where_a_reader_would_pause() {
        let a = "First sentence here. Second sentence here. Third one here.";
        let pieces = split_line(a, 30);
        assert!(
            pieces.iter().all(|p| p.ends_with('.')),
            "every cut landed on a sentence end: {pieces:?}"
        );
        assert_eq!(pieces.concat().replace(' ', ""), a.replace(' ', ""));

        let paragraphs = "One two three.\n\nFour five six.";
        assert_eq!(
            split_line(paragraphs, 20),
            vec!["One two three.", "Four five six."],
            "a paragraph break is the first choice"
        );
    }

    /// No piece may exceed the limit, whatever the text is made of — that is
    /// the whole contract, and a sentence longer than a chunk is the case that
    /// breaks a naive splitter.
    #[test]
    fn no_piece_is_ever_longer_than_the_limit() {
        let unbroken = "word ".repeat(4_000);
        let no_spaces = "x".repeat(5_000);
        let mixed = format!("Short. {unbroken} Also short.\n\n{no_spaces}");

        for (name, text) in [
            ("unbroken", unbroken.as_str()),
            ("no spaces", no_spaces.as_str()),
            ("mixed", mixed.as_str()),
        ] {
            for limit in [50, 500, 9_000] {
                let pieces = split_line(text, limit);
                assert!(
                    pieces.iter().all(|p| p.chars().count() <= limit),
                    "{name} at limit {limit}: {:?}",
                    pieces
                        .iter()
                        .map(|p| p.chars().count())
                        .filter(|n| *n > limit)
                        .collect::<Vec<_>>()
                );
                assert!(
                    !pieces.is_empty(),
                    "{name} at limit {limit} produced nothing"
                );
            }
        }
    }

    /// Nothing may be dropped and nothing invented. Whitespace at the seams is
    /// the provider's to normalize; the words are not.
    #[test]
    fn splitting_loses_no_words() {
        let text = "Alpha bravo charlie. Delta echo foxtrot! Golf hotel india? Juliet.";
        for limit in [10, 25, 40, 1_000] {
            let pieces = split_line(text, limit);
            let rejoined: String = pieces
                .iter()
                .flat_map(|p| p.split_whitespace())
                .collect::<Vec<_>>()
                .join(" ");
            assert_eq!(
                rejoined,
                text.split_whitespace().collect::<Vec<_>>().join(" "),
                "limit {limit} lost or invented words: {pieces:?}"
            );
        }
    }

    /// An hour of narration — the most a scene can hold — becomes a handful of
    /// requests rather than one seven-minute bet.
    #[test]
    fn an_hour_of_narration_becomes_several_requests() {
        let hour = "The harbour was empty by the time we arrived. ".repeat(1_400);
        assert!(
            hour.chars().count() > 60_000,
            "{} characters",
            hour.chars().count()
        );

        let pieces = split_line(&hour, CHUNK_CHARS);
        assert!(
            (5..=12).contains(&pieces.len()),
            "an hour is a handful of requests, not {} of them",
            pieces.len()
        );
        for piece in &pieces {
            let ceiling = speak_timeout(piece.chars().count());
            assert!(
                ceiling < SPEAK_CEILING,
                "no piece may be big enough to need the hard ceiling: {ceiling:?}"
            );
        }
    }

    /// The bug this found: a script far longer than a scene can hold used to be
    /// spoken for eleven minutes, normalized by two FFmpeg passes, and *then*
    /// refused for its measured duration. It is refused before the first
    /// request now, and the refusal says what to do.
    #[test]
    fn a_line_no_scene_could_hold_is_refused_before_anything_is_spoken() {
        let far_too_long = "The harbour was empty by the time we arrived. ".repeat(3_000);
        assert!(far_too_long.chars().count() > max_line_chars());

        let started = std::time::Instant::now();
        let error = Edge::at("/nonexistent/edge-tts")
            .with_pace(Pace::unpaced())
            .speak(
                &Request {
                    text: &far_too_long,
                    voice: DEFAULT_VOICE,
                    settings: &[],
                },
                Path::new("/nonexistent/out.mp3"),
                &Cancel::new(),
            )
            .expect_err("longer than a scene");

        assert!(matches!(error, TtsError::BadRequest { .. }), "{error}");
        let said = error.to_string();
        assert!(said.contains("minutes of speech"), "{said}");
        assert!(said.contains("Split it"), "it says what to do: {said}");
        assert!(started.elapsed() < Duration::from_millis(500));
    }

    /// The rate this is built on is the *fastest* observed, so the limit
    /// refuses only what cannot fit at any speaking rate. Measured on this
    /// machine: 17.3 chars/s for flowing prose, 11.9 for clipped sentences.
    /// Deriving the limit from the slow end would refuse lines that fit.
    #[test]
    fn the_limit_refuses_only_what_could_never_fit() {
        const SLOWEST_SEEN: f64 = 11.9;
        // A const block, so the invariant is checked when this crate compiles
        // rather than when the test runs — both sides are constants, and
        // clippy is right that an ordinary `assert!` on two of them is a
        // runtime check of something already known.
        const {
            assert!(
                SPEECH_CHARS_PER_SECOND > SLOWEST_SEEN,
                "the limit must come from the fastest rate, or it refuses lines that would have fitted"
            )
        };

        // A line just under the limit is refusable downstream if it happens to
        // be slow prose — and that is correct, because the duration that
        // governs is the measured one (D-021).
        let cap = spoonstill_core::project::MAX_SCENE_SECONDS;
        let at_the_limit = max_line_chars() as f64;
        assert!(
            at_the_limit / SPEECH_CHARS_PER_SECOND <= cap,
            "a line at the limit fits when read quickly"
        );
        assert!(
            at_the_limit / SLOWEST_SEEN > cap,
            "and may not when read slowly — which downstream catches, not us"
        );
    }

    /// The limit is derived from the scene cap, not typed in beside it. If
    /// D-021's hour ever changes, this moves with it.
    #[test]
    fn the_line_limit_tracks_the_scene_cap() {
        let expected =
            (spoonstill_core::project::MAX_SCENE_SECONDS * SPEECH_CHARS_PER_SECOND) as usize;
        assert_eq!(max_line_chars(), expected);
        assert!(
            max_line_chars() > CHUNK_CHARS * 5,
            "a scene's worth of narration must be several chunks"
        );
    }

    /// A long line that comes back empty is worth asking again; `...` is not.
    /// Corrected from the author's own `setuptts`, which retries no-audio at
    /// full size before re-splitting.
    #[test]
    fn no_audio_is_permanent_for_a_caption_and_transient_for_a_paragraph() {
        let error = || spoonstill_media::MediaError::Exit {
            program: "edge-tts".to_owned(),
            command: "edge-tts".to_owned(),
            code: Some(1),
            stderr: NO_AUDIO.to_owned(),
        };

        assert!(
            matches!(
                interpret(error(), DEFAULT_VOICE, "..."),
                Failure::Permanent(_)
            ),
            "a caption with no words in it will never have any"
        );

        let paragraph = "The harbour was empty. ".repeat(500);
        match interpret(error(), DEFAULT_VOICE, &paragraph) {
            Failure::Transient(reason) => {
                assert!(
                    reason.contains(&paragraph.chars().count().to_string()),
                    "{reason}"
                );
            }
            Failure::Permanent(error) => {
                panic!("a long payload that returns nothing is worth one more go: {error}")
            }
        }
    }

    // ---- the retry loop itself ------------------------------------------

    #[test]
    fn a_transient_failure_is_tried_again_and_can_succeed() {
        let mut slept = Vec::new();
        let outcome = persevere(
            Retry::default(),
            |attempt| {
                if attempt < 3 {
                    Err(Failure::Transient(format!("attempt {attempt} dropped")))
                } else {
                    Ok("spoke")
                }
            },
            |pause| slept.push(pause),
        );

        assert_eq!(outcome.ok(), Some("spoke"));
        assert_eq!(
            slept,
            vec![Duration::from_millis(500), Duration::from_millis(1500)],
            "the pause grows, and there is none before the first attempt"
        );
    }

    #[test]
    fn a_permanent_failure_stops_at_the_first_attempt() {
        let mut attempts = 0;
        let mut slept = 0;
        let outcome: Result<(), _> = persevere(
            Retry::default(),
            |_| {
                attempts += 1;
                Err(Failure::Permanent(TtsError::BadRequest {
                    provider: ID.to_owned(),
                    detail: "no".to_owned(),
                }))
            },
            |_| slept += 1,
        );

        assert_eq!(attempts, 1);
        assert_eq!(slept, 0);
        assert!(matches!(outcome, Err((1, Failure::Permanent(_)))));
    }

    #[test]
    fn running_out_of_attempts_reports_the_last_thing_that_went_wrong() {
        let outcome: Result<(), _> = persevere(
            Retry::default(),
            |attempt| Err(Failure::Transient(format!("dropped on {attempt}"))),
            |_| {},
        );

        match outcome {
            Err((3, Failure::Transient(reason))) => assert_eq!(reason, "dropped on 3"),
            Err((n, _)) => panic!("three attempts, not {n}"),
            Ok(()) => panic!("nothing succeeded"),
        }
    }

    #[test]
    fn one_attempt_means_one_attempt() {
        let mut attempts = 0;
        let outcome: Result<(), _> = persevere(
            Retry::once(),
            |_| {
                attempts += 1;
                Err(Failure::Transient("dropped".to_owned()))
            },
            |_| panic!("nothing to wait for"),
        );
        assert_eq!(attempts, 1);
        assert!(outcome.is_err());
    }

    // ---- the ceiling on one line ----------------------------------------

    /// 5 980 characters took 37.6 s on this machine. The ceiling has to be
    /// above that with room for a bad connection, and the old fixed 90 s was
    /// not: it refused a paragraph twice this long on any link slower than the
    /// one it was measured on.
    #[test]
    fn a_long_line_gets_longer_than_a_short_one() {
        let short = speak_timeout(20);
        let measured = speak_timeout(5_980);

        assert!(short >= Duration::from_secs(60), "{short:?}");
        assert!(
            measured > Duration::from_secs(37 * 4),
            "37.6s measured, and a slow link is several times that: {measured:?}"
        );
        assert!(measured > short);
        assert_eq!(
            speak_timeout(usize::MAX),
            SPEAK_CEILING,
            "no line waits forever"
        );
    }

    // ---- what came back --------------------------------------------------

    #[test]
    fn the_first_bytes_of_a_real_mp3_are_recognised_as_audio() {
        // The opening of a file this provider actually produced, 2026-08-26.
        assert!(looks_like_audio(&[
            0xFF, 0xF3, 0x64, 0xC4, 0x00, 0x00, 0x00, 0x03
        ]));
        assert!(looks_like_audio(b"ID3\x04\x00\x00\x00"));
        assert!(looks_like_audio(b"RIFF\x24\x08\x00"));
        assert!(looks_like_audio(b"OggS\x00\x02\x00"));
    }

    #[test]
    fn an_error_page_written_to_the_media_file_is_not_audio() {
        assert!(!looks_like_audio(b"<!DOCTYPE html>"));
        assert!(!looks_like_audio(b"{\"error\":\"429\"}"));
        assert!(!looks_like_audio(b"Traceback (most"));
        assert!(!looks_like_audio(b""));
    }

    /// D-104. The provider is reached by absolute path, or not at all.
    ///
    /// The failure this replaces: a window launched from Finder has launchd's
    /// `PATH`, `pipx` puts `edge-tts` in `~/.local/bin`, and a bare name found
    /// neither — so the operator was told to install a tool they had already
    /// installed, and the Install button that was supposed to fix it reported
    /// that `pipx` was not on the machine either.
    ///
    /// Skipped where this machine genuinely has no `edge-tts`: then the bare
    /// name is the right answer, which is the assertion below it.
    #[test]
    fn an_installed_edge_tts_is_found_by_absolute_path() {
        // Not `Edge::from_env()`: this developer's shell may export the
        // override, and the override is deliberately verbatim.
        let found = locate(PROGRAM);
        if found == Path::new(PROGRAM) {
            return;
        }
        assert!(found.is_absolute(), "{}", found.display());
        assert_eq!(
            found.file_name().and_then(|n| n.to_str()),
            Some(if cfg!(windows) {
                "edge-tts.exe"
            } else {
                PROGRAM
            }),
            "{}",
            found.display()
        );
    }

    /// And when it really is nowhere, the name survives so every message about
    /// it — `how_to_install`, `BinaryMissing` — still says `edge-tts`.
    #[test]
    fn a_provider_that_is_nowhere_still_names_itself() {
        let nowhere = Edge::at(PROGRAM);
        let remedy = how_to_install(nowhere.program());
        assert!(remedy.need.contains(PROGRAM), "{}", remedy.need);
        assert!(remedy.detail.contains(PROGRAM), "{}", remedy.detail);
        assert!(remedy.detail.contains(EDGE_TTS_ENV), "{}", remedy.detail);
    }

    /// D-123. Temporaries go away however the call ends.
    ///
    /// The cleanup used to be a loop placed *after* `join_mp3(..)?`, so a
    /// failed join returned past it and left the parts behind — in the audio
    /// cache, which nothing sweeps (D-115 only tidies the segment directory).
    /// A `Drop` cannot be returned past.
    #[test]
    fn every_temporary_is_removed_however_the_call_ends() {
        let dir = std::env::temp_dir().join(format!("spoonstill-scratch-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("scratch");

        let made: Vec<PathBuf> = (0..3).map(|n| dir.join(format!("part{n}.mp3"))).collect();
        for path in &made {
            std::fs::write(path, b"a piece of a line").expect("write");
        }

        // The shape of the failing path: a guard holding every temporary, and
        // an early return out of the scope that owns it.
        fn a_join_that_fails(temporaries: &[PathBuf]) -> Result<(), &'static str> {
            let mut scratch = Scratch::default();
            scratch.0.extend(temporaries.iter().cloned());
            Err("the join failed")
        }

        assert!(a_join_that_fails(&made).is_err());
        for path in &made {
            assert!(!path.exists(), "{} survived a failed join", path.display());
        }

        // A file that was renamed away before the guard ran is simply not
        // there, which must not be an error — that is the success path.
        let gone = dir.join("already-moved.mp3");
        drop({
            let mut scratch = Scratch::default();
            scratch.0.push(gone.clone());
            scratch
        });
        assert!(!gone.exists());

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// D-126. `MAX_SCRIPT_BYTES` is derived from the limit below, and the two
    /// live in crates that cannot see each other — core depends on nothing, so
    /// it cannot import this measurement. Only a test can stop them drifting.
    ///
    /// If they do drift the failure is quiet in the worse direction: a cap
    /// *below* the speakable limit would refuse a script the provider would
    /// happily have spoken.
    #[test]
    fn the_script_size_cap_is_above_every_line_that_could_be_spoken() {
        let speakable = max_line_chars();
        let cap = spoonstill_core::project::MAX_SCRIPT_BYTES;

        // Four bytes is the most UTF-8 spends on one character, so this is the
        // largest a speakable line can be on disk.
        let widest = speakable as u64 * 4;
        assert!(
            cap >= widest,
            "the script cap is {cap} bytes but a speakable line can be {widest} — \
             a valid narration would be refused before anyone tried to speak it"
        );

        // And not absurdly above it, or the cap stops being a bound at all.
        assert!(
            cap <= widest * 2,
            "the script cap is {cap} bytes against a {widest}-byte line: that is \
             not a bound, it is a number"
        );
    }

    /// D-158. Nobody chose a voice, so the script chooses one.
    ///
    /// Before this, a Hindi project did not render at all: `en-US-AvaNeural`
    /// is accepted by the service and returns no audio, so every spoken scene
    /// failed.
    #[test]
    fn a_line_that_named_no_voice_is_spoken_in_the_language_it_is_written_in() {
        assert_eq!(default_voice_for("नमस्ते दुनिया"), "hi-IN-MadhurNeural");
        assert_eq!(default_voice_for("你好世界"), "zh-CN-YunxiNeural");
        assert_eq!(default_voice_for("こんにちは"), "ja-JP-KeitaNeural");

        // Latin is unchanged, which is the promise to every project that
        // already exists: same voice, same cache key, same audio.
        assert_eq!(default_voice_for("Chapter three."), DEFAULT_VOICE);
        assert_eq!(default_voice_for(""), DEFAULT_VOICE);

        // A script this provider has no voice for falls back rather than
        // naming one that does not exist — Edge offers no `pa-` voice at all,
        // and `Invalid voice` is not a better failure than the old one.
        assert_eq!(default_voice_for("ਸਤ ਸ੍ਰੀ ਅਕਾਲ"), DEFAULT_VOICE);
    }

    /// D-158. Every voice in the table is at least shaped like a voice, and
    /// the table agrees with itself.
    ///
    /// That the service still *offers* them is `edge_live.rs`'s job — only the
    /// service knows. What is checkable here is that each row's voice belongs
    /// to the language it is filed under, which is the mistake a hurried edit
    /// makes.
    #[test]
    fn every_default_voice_belongs_to_the_language_it_is_filed_under() {
        let mut seen: Vec<&str> = Vec::new();
        for (language, voice) in DEFAULT_VOICES {
            assert!(
                voice.starts_with(&format!("{language}-")),
                "{voice} is filed under {language}"
            );
            assert!(!seen.contains(language), "{language} is listed twice");
            seen.push(language);
        }
    }

    /// D-158. A voice that cannot read the line says so, instead of blaming
    /// the line.
    ///
    /// The old message said the line had "no speakable words in it — only
    /// punctuation, digits or symbols" over a perfectly ordinary Hindi
    /// sentence, which sent the operator to look at their text.
    #[test]
    fn a_voice_that_cannot_read_the_script_is_what_the_message_names() {
        let hindi = "नमस्ते दुनिया";

        let said = wrong_script(hindi, "en-GB-RyanNeural").expect("a mismatch");
        assert!(said.contains("hi-IN-MadhurNeural"), "{said}");
        assert!(said.contains("en-GB-RyanNeural"), "{said}");

        // A voice that *can* read it gets no such explanation — then the line
        // really is the suspect, and the caller's own sentence is right.
        assert!(wrong_script(hindi, "hi-IN-SwaraNeural").is_none());

        // Latin says nothing either, so an English project's failure message
        // is exactly what it was.
        assert!(wrong_script("Chapter three.", "en-GB-RyanNeural").is_none());

        // A script with no voice anywhere says that, rather than suggesting
        // one that does not exist.
        let none = wrong_script("ਸਤ ਸ੍ਰੀ ਅਕਾਲ", "en-US-AvaNeural").expect("a mismatch");
        assert!(none.contains("no pa voice at all"), "{none}");
    }

    // ------------------------------------------------------------- D-215

    /// The first eight bytes of every take the service sent on 2026-11-29 —
    /// 213 of 213 began `ff f3 64 c4`.
    const SERVICE_HEAD: &[u8] = &[0xFF, 0xF3, 0x64, 0xC4, 0x00, 0x00, 0x00, 0x03];

    /// The service's account of the author's scene 003, exactly as `edge-tts
    /// 7.3.1 --write-subtitles` wrote it. The take that came with it was
    /// 25 488 bytes: 4.248 s, against a last boundary ending at 4.250 s.
    const ACCOUNT_003: &str = "1\n00:00:00,100 --> 00:00:01,725\nKai, you're awake?\n\n\
                               2\n00:00:01,675 --> 00:00:04,250\n\
                               You jerk, do you know how bad you scared me?\n\n";
    const LINE_003: &str = "\"Kai, you're awake? You jerk, do you know how bad you scared me?\"";

    #[test]
    fn a_whole_take_is_as_long_as_the_service_says_the_line_is() {
        assert_eq!(
            cut_short(LINE_003, 25_488, SERVICE_HEAD, Some(ACCOUNT_003)),
            None
        );
    }

    /// The defect itself. `edge-tts` 7.3.1, run against a stand-in service
    /// that closed the socket half-way, wrote 11 520 bytes of a 23 760-byte
    /// line and exited 0 with nothing on stderr. Half of this line is the same
    /// shape: every byte a valid MP3 frame, and 2.1 s of it missing.
    #[test]
    fn a_take_that_stops_before_its_own_timings_was_cut() {
        let why = cut_short(LINE_003, 12_744, SERVICE_HEAD, Some(ACCOUNT_003))
            .expect("2.12 s of a 4.25 s line is not the line");
        assert!(why.contains("2.12s") && why.contains("4.25s"), "{why}");

        // Right at the slack: 0.14 s short is a whole take, 0.17 s is not.
        // Frames are 144 bytes and 24 ms, so these are 4.104 s and 4.080 s.
        assert_eq!(
            cut_short(LINE_003, 24_624, SERVICE_HEAD, Some(ACCOUNT_003)),
            None
        );
        assert!(cut_short(LINE_003, 24_480, SERVICE_HEAD, Some(ACCOUNT_003)).is_some());
    }

    /// The four takes that would have been refused by a rule that looked
    /// reasonable on 213 ordinary lines, all measured: a short line is padded
    /// with silence, so its audio runs *past* its timings — "Wait." by 0.96 s.
    /// Only a shortfall is evidence.
    #[test]
    fn a_short_line_padded_with_silence_is_not_a_cut() {
        let one = |end: &str| format!("1\n00:00:00,100 --> {end}\nx\n\n");
        for (text, bytes, end) in [
            ("Wait.", 11_232, "00:00:00,912"),
            ("Hi", 5_040, "00:00:00,875"),
            ("128", 11_232, "00:00:01,737"),
            (
                "He trains at the 武道館 hall every day.",
                11_808,
                "00:00:02,012",
            ),
        ] {
            assert_eq!(
                cut_short(text, bytes, SERVICE_HEAD, Some(&one(end))),
                None,
                "{text:?}"
            );
        }
    }

    /// Nothing is judged without evidence. Every one of these used to be
    /// accepted, and still is.
    #[test]
    fn a_take_nothing_can_be_said_about_is_not_called_cut() {
        // The tool wrote no account at all.
        assert_eq!(cut_short(LINE_003, 100, SERVICE_HEAD, None), None);
        // Not the format whose length is its byte count: an ID3 tag, MPEG-1,
        // a WAV, nothing.
        for head in [
            &b"ID3\x04\x00\x00\x00\x00"[..],
            &[0xFF, 0xFB, 0x90, 0x64],
            b"RIFF",
            &[],
        ] {
            assert_eq!(
                cut_short(LINE_003, 100, head, Some(ACCOUNT_003)),
                None,
                "{head:?}"
            );
        }
        // An account nobody can read is not an account of a short line.
        assert_eq!(
            cut_short(
                LINE_003,
                12_744,
                SERVICE_HEAD,
                Some("WEBVTT\n\nnot a time --> nor this\n")
            ),
            None
        );
        // No timings and a second of audio: "Hi" is that, whole.
        assert_eq!(cut_short("Hi", 4_320, SERVICE_HEAD, Some("")), None);
    }

    /// The stream died before its first boundary: a few frames of a real
    /// sentence and no timings for any of it.
    #[test]
    fn a_real_line_with_half_a_second_of_audio_and_no_timings_was_cut() {
        assert!(cut_short(LINE_003, 2_880, SERVICE_HEAD, Some("")).is_some());
        // The same bytes are a whole take once the line is short enough to
        // have been said in them.
        assert_eq!(
            cut_short("Hello there.", 2_880, SERVICE_HEAD, Some("")),
            None
        );
    }

    /// `edge-tts` wrote WebVTT before it wrote SubRip, and the only difference
    /// that matters here is the decimal mark.
    #[test]
    fn an_account_is_read_in_either_format() {
        assert_eq!(account_ends(ACCOUNT_003), vec![1.725, 4.25]);
        assert_eq!(
            account_ends("WEBVTT\n\n00:00:00.100 --> 00:00:03.500\nA line.\n"),
            vec![3.5]
        );
        assert_eq!(
            account_ends("01:02:03,500 --> 01:02:04,000\nx\n"),
            vec![3724.0]
        );
        assert!(account_ends("no arrows here\n1 --> 2\n--> \n").is_empty());
    }

    /// The three lines `edge-tts` 7.4.1 really prints, captured from its own
    /// command line run against a stand-in service on the day it was released.
    const CUT_BY_7_4: &str = "edge_tts.exceptions.IncompleteAudio: The service closed the \
        connection before it finished sending the audio, so the audio is truncated (close \
        code 1006, received: turn.start). See \
        https://github.com/rany2/edge-tts/blob/master/TROUBLESHOOTING.md";
    const CLOSED_BY_7_4: &str = "edge_tts.exceptions.ConnectionClosedBeforeAudio: The service \
        closed the connection before sending any audio (close code 1006, received: \
        turn.start). This is usually a temporary problem with the voice on the service side, \
        or rate limiting or blocking of your IP address; try again later, or use a different \
        voice or network. See https://github.com/rany2/edge-tts/blob/master/TROUBLESHOOTING.md";
    const EMPTY_BY_7_4: &str = "edge_tts.exceptions.NoAudioReceived: The service finished the \
        request without sending any audio. The voice may not be able to speak this text (for \
        example, characters it can't pronounce) or may be unavailable. See \
        https://github.com/rany2/edge-tts/blob/master/TROUBLESHOOTING.md";

    /// Upgrading the speech tool must not make a render more fragile. Before
    /// this, neither new name was in either list, so `classify` fell through
    /// to its default — permanent — and the release that *fixed* cut-off lines
    /// would have failed a render on the first one, with no retry.
    #[test]
    fn what_edge_tts_7_4_says_about_a_dropped_connection_is_worth_asking_again() {
        for said in [CUT_BY_7_4, CLOSED_BY_7_4] {
            assert_eq!(classify(said), Fault::Transient, "{said}");
            assert!(unanswered(said), "{said}");
            // Not a refusal: the gate stays open for every other line.
            assert!(!worth_a_round(said, true), "{said}");
            assert!(!stale_tool(said), "{said}");
        }
        // A turn that *finished* with no audio keeps its old reading: for an
        // ordinary sentence, ask again; for a line with nothing to say, don't.
        assert_eq!(classify(EMPTY_BY_7_4), Fault::Permanent);
        let exit = |stderr: &str| spoonstill_media::MediaError::Exit {
            program: "edge-tts".to_owned(),
            command: "edge-tts".into(),
            code: Some(1),
            stderr: stderr.to_owned(),
        };
        assert!(matches!(
            interpret(exit(EMPTY_BY_7_4), "en-US-AvaNeural", "The harbour was empty."),
            Failure::Transient(reason) if unanswered(&reason)
        ));
        assert!(matches!(
            interpret(exit(EMPTY_BY_7_4), "en-US-AvaNeural", "..."),
            Failure::Permanent(_)
        ));
    }

    /// Each has a sentence of its own, and neither sends anybody to check
    /// their Wi-Fi.
    #[test]
    fn an_unanswered_line_is_explained_as_the_service_s_moment() {
        for said in [CUT_BY_7_4, &format!("{CUT_SHORT} — it sent 2.12s")] {
            assert!(network_hint(said).contains("stopping part-way"), "{said}");
        }
        for said in [CLOSED_BY_7_4, NO_AUDIO_AGAIN] {
            assert!(
                network_hint(said).contains("answered with silence"),
                "{said}"
            );
        }
    }

    fn quick() -> Retry {
        Retry {
            attempts: 3,
            backoff: Duration::ZERO,
        }
    }

    /// The run of eight measured on 2026-11-29, replayed: eight requests in a
    /// row answered with nothing, and the ninth speaks. Three attempts lose
    /// this line; three rounds of three, with a rest between, do not.
    #[test]
    fn a_line_answered_with_nothing_eight_times_is_spoken_on_the_ninth() {
        let mut calls = 0;
        let mut rests = Vec::new();
        let (outcome, waited) = outlast(
            UNANSWERED_ROUNDS,
            Duration::from_secs(5),
            || {
                endure(
                    quick(),
                    |_| {
                        calls += 1;
                        if calls <= 8 {
                            Err(Failure::Transient(NO_AUDIO_AGAIN.to_owned()))
                        } else {
                            Ok("spoken")
                        }
                    },
                    |_| {},
                    |reason| worth_a_round(reason, true),
                    || true,
                )
            },
            |pause| rests.push(pause),
            || false,
        );
        assert!(matches!(outcome, Ok("spoken")), "{calls} calls");
        assert_eq!(calls, 9);
        assert!(waited);
        assert_eq!(
            rests,
            vec![Duration::from_secs(5), Duration::from_secs(10)],
            "this line rests, longer each time, and nobody else waits"
        );
    }

    /// Nothing waits for ever, and the count an operator is given is every
    /// request the line cost.
    #[test]
    fn a_line_that_is_never_answered_gives_up_and_says_how_often_it_asked() {
        let mut calls = 0;
        let mut rests = Vec::new();
        let (outcome, _) = outlast(
            UNANSWERED_ROUNDS,
            Duration::from_secs(5),
            || {
                endure(
                    quick(),
                    |_| -> Result<(), Failure> {
                        calls += 1;
                        Err(Failure::Transient(CLOSED_BY_7_4.to_owned()))
                    },
                    |_| {},
                    |reason| worth_a_round(reason, true),
                    || true,
                )
            },
            |pause| rests.push(pause.as_secs()),
            || false,
        );
        assert!(matches!(outcome, Err((15, Failure::Transient(_)))));
        assert_eq!(calls, 15);
        assert_eq!(rests, vec![5, 10, 20, 40]);
    }

    /// Only this family is asked for again. A dropped socket keeps its three
    /// attempts, a bad voice its one, and a stopped run stops.
    #[test]
    fn nothing_else_is_given_extra_rounds() {
        let rounds_for = |failure: fn() -> Failure, stopped: bool| {
            let mut rounds = 0;
            let _ = outlast(
                UNANSWERED_ROUNDS,
                Duration::ZERO,
                || -> (Result<(), (u32, Failure)>, bool) {
                    rounds += 1;
                    (Err((3, failure())), false)
                },
                |_| {},
                || stopped,
            );
            rounds
        };
        assert_eq!(
            rounds_for(|| Failure::Transient(NO_AUDIO_AGAIN.to_owned()), false),
            5
        );
        assert_eq!(
            rounds_for(
                || Failure::Transient("ConnectionResetError".to_owned()),
                false
            ),
            1
        );
        assert_eq!(
            rounds_for(
                || Failure::Permanent(TtsError::Cancelled {
                    provider: ID.to_owned()
                }),
                false
            ),
            1
        );
        assert_eq!(
            rounds_for(|| Failure::Transient(NO_AUDIO_AGAIN.to_owned()), true),
            1
        );
    }
}
