//! The window updating itself (D-218).
//!
//! Until this existed a new version reached an operator one way: they heard
//! about it, downloaded it, dragged it over the old one and — on a Mac — talked
//! Gatekeeper round again. The request that led here was the whole of that
//! sentence: *"everytime we have to remove the old version and install the new
//! version"*.
//!
//! ## This is the one place the shell is not a translation
//!
//! `main.rs` opens by saying every command is a call into `spoonstill-app` and
//! a view out (D-010). These are not, and the reason is what they act on: the
//! bundle this process was started from. That is the shell's own packaging,
//! not film logic — there is no question here the command line could answer
//! differently, because `still` is a different file, installed somewhere else,
//! by `install.sh`. Nothing below reads a project, and nothing in a project
//! can reach it.
//!
//! ## What the page is allowed to do
//!
//! It can ask "is there a newer version?", say "later", and say "install what
//! you found". **None of those takes an argument.** The page never names a
//! URL, a version or a file, so a page that has gone wrong can at most cause
//! the installation of the release this build's own key vouches for. The
//! plugin's own commands (`plugin:updater|check` and friends), which *do* take
//! arguments, are never granted: `capabilities/default.json` holds no
//! `updater:` permission, and `ui_contract.rs` asserts it stays that way.
//!
//! ## What is trusted, and what is only transport
//!
//! - **The signature is the trust.** Every update is a file signed with an
//!   Ed25519 key whose private half is a release-workflow secret; the public
//!   half is compiled into this binary from `tauri.conf.json`. A file that does
//!   not verify is never unpacked, let alone installed.
//! - **The signature also names the version** (`requireSignedVersion`). The
//!   list of releases is fetched over TLS but is not itself signed, so without
//!   this a tampered list could pair a new version number with the genuine,
//!   signed installer of an **old** release and walk an installation backwards.
//! - **TLS is transport.** The endpoint must be `https` — the plugin refuses
//!   anything else in a release build — but nothing here depends on GitHub
//!   being honest, only on it being reachable.
//! - **Never downwards.** A release is offered only when its version is greater
//!   than the one running.

use std::path::Path;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime};

use serde::Serialize;
use tauri::AppHandle;
use tauri_plugin_updater::{Error, Update, UpdaterExt};

/// Where a person downloads a build by hand. Opened by `open_releases`, which
/// takes no argument: this constant is the only place the page can be sent.
pub(crate) const RELEASES_PAGE: &str =
    "https://github.com/VijaysinghPuwar/spoonstill/releases/latest";

/// How long after a check that was answered before the page asks again.
///
/// The window is left open for the length of a render, and that is hours:
/// D-209's 687-scene render was still going two hours after it started and was
/// started again forty minutes after that. "At launch" alone would leave a
/// release unnoticed until the app next happened to be restarted.
const CHECK_EVERY: Duration = Duration::from_secs(6 * 60 * 60);

/// How long after a check that could **not** be made. A laptop opened before
/// its Wi-Fi has joined fails the launch check; this is what finds the release
/// a quarter of an hour later instead of six hours later.
const RETRY_AFTER: Duration = Duration::from_secs(15 * 60);

/// How long "Later" means. The dialog comes back after this, or the next time
/// the app is opened — whichever is first.
const REMIND_AFTER: Duration = Duration::from_secs(24 * 60 * 60);

/// The whole of a check, start to finish. The answer is one small JSON file.
const CHECK_TIMEOUT: Duration = Duration::from_secs(30);

/// How long a connection may take to open.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(20);

/// How long a download may go without a single byte arriving before it is
/// called stalled. Not a limit on the whole download: a slow line that is
/// still delivering is not a failure, and a total would have to guess its
/// speed.
const STALL_TIMEOUT: Duration = Duration::from_secs(60);

/// The most of a release's notes the dialog will show.
const NOTES_LIMIT: usize = 600;

/// What the shell remembers about updating, for as long as it runs.
///
/// In Rust and not in the page for the reason the render's cancel flag is
/// (plan.md §M4): a webview that reloads must not be able to forget that an
/// install is under way, or which release "install it" refers to.
#[derive(Default)]
pub(crate) struct Updates {
    /// The update the last check found. `update_install` installs **this** and
    /// nothing else, which is what lets it take no argument.
    found: Mutex<Option<Update>>,
    /// The version "Later" was said to, and when.
    later: Mutex<Option<(String, SystemTime)>>,
    /// One install at a time. Two would download the same file twice and race
    /// to move it into place.
    installing: AtomicBool,
}

impl Updates {
    /// "Later": do not raise the dialog for this version again for a day.
    pub(crate) fn later(&self) {
        let version = self
            .found
            .lock()
            .ok()
            .and_then(|found| found.as_ref().map(|update| update.version.clone()));
        if let (Some(version), Ok(mut later)) = (version, self.later.lock()) {
            *later = Some((version, SystemTime::now()));
        }
    }
}

/// A newer release, as the dialog shows it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct AvailableView {
    /// The version on offer — `0.1.31`.
    version: String,
    /// What the release says about itself, cut to [`NOTES_LIMIT`] and stripped
    /// of control characters. The page draws it as text, never as markup.
    notes: String,
}

/// The answer to "is there a newer version?".
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct UpdateView {
    /// The version that is running.
    current: String,
    /// The newer release, when there is one.
    available: Option<AvailableView>,
    /// Why the question could not be answered, in a sentence. `None` when it
    /// was — including when the answer is "you have the newest".
    problem: Option<String>,
    /// The technical half of `problem`: the error as the library worded it.
    /// For the activity log, where a report is checked against it; the page
    /// is not sent it and has nowhere to put it.
    #[serde(skip)]
    detail: String,
    /// Whether to raise the dialog now. False when "Later" was said to this
    /// version less than a day ago; the Settings screen offers it regardless.
    prompt: bool,
    /// Seconds until the page should ask again by itself.
    again_in: u64,
    /// Whether this copy can update itself at all. A development build and a
    /// binary run from outside its bundle cannot: see [`cannot_update`].
    supported: bool,
}

impl UpdateView {
    /// One line for the activity log (D-148): the outcome, or the failure.
    pub(crate) fn said(&self) -> Result<String, String> {
        match (&self.problem, &self.available) {
            (Some(problem), _) if self.detail.is_empty() => Err(problem.clone()),
            (Some(problem), _) => Err(format!("{problem} — {}", self.detail)),
            (None, Some(update)) => Ok(format!(
                "{} is available; this is {}",
                update.version, self.current
            )),
            (None, None) => Ok(format!("{} is the newest version", self.current)),
        }
    }
}

/// Progress, in the shape the dialog draws.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub(crate) enum Progress {
    /// Bytes so far, and the size when the server stated one.
    Downloading {
        /// Bytes received.
        received: u64,
        /// The whole download, when known.
        total: Option<u64>,
    },
    /// Downloaded and verified; being put in place.
    Installing,
}

/// Why an install did not happen, as the dialog shows it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct Failure {
    /// The sentence.
    pub(crate) said: String,
    /// Whether fetching the build from the downloads page is the way on.
    ///
    /// Decided here and not by the page, because for one failure it is exactly
    /// the wrong advice: a file that failed its signature came from that same
    /// page, and a button offering it beside a sentence saying not to take it
    /// would be the program contradicting itself.
    pub(crate) by_hand: bool,
}

impl Failure {
    /// A refusal that is about this moment, not about the download.
    pub(crate) fn refused(said: &str) -> Self {
        Failure {
            said: said.to_owned(),
            by_hand: false,
        }
    }
}

/// Why this copy cannot replace itself, or `None` when it can.
///
/// **This is a guard against destroying a developer's build directory, not a
/// nicety.** The updater installs over "the bundle the executable is in", and
/// for a binary that is not in one that is the folder it sits in: an update
/// accepted from `target/release/spoonstill-desktop` would swap the whole of
/// `target/release` for an application bundle. So a build that was never
/// bundled is not offered an update at all.
pub(crate) fn cannot_update(executable: &Path, debug: bool, bundled: bool) -> Option<String> {
    if debug {
        return Some(
            "This is a development build, which is not updated from here — build it again \
             from the source."
                .to_owned(),
        );
    }
    let in_app_bundle = executable
        .parent()
        .is_some_and(|dir| dir.ends_with("Contents/MacOS"))
        && executable
            .ancestors()
            .nth(3)
            .and_then(Path::extension)
            .is_some_and(|extension| extension.eq_ignore_ascii_case("app"));
    if !bundled || (cfg!(target_os = "macos") && !in_app_bundle) {
        return Some(
            "This copy was not put here by the installer, so it cannot replace itself. \
             Install spoonstill from the downloads page and it will keep itself up to date."
                .to_owned(),
        );
    }
    // Gatekeeper runs a quarantined app from a read-only copy at a random
    // path, and a disk image is read-only too. The swap would fail there with
    // "Read-only file system" after the whole download; say so before it.
    let shown = executable.to_string_lossy();
    if shown.contains("/AppTranslocation/") || shown.starts_with("/Volumes/") {
        return Some(
            "spoonstill is running from a place that cannot be written to — a disk image, or \
             a download macOS has not been told to trust. Move it to Applications, open it \
             from there, and it can update itself."
                .to_owned(),
        );
    }
    None
}

/// Whether the dialog should be raised for `version` at `now`.
///
/// "Later" silences one version for [`REMIND_AFTER`]. A **newer** release
/// than the one that was put off is news, and is raised at once. A clock that
/// has gone backwards since "Later" was pressed raises it too: the alternative
/// is a dialog that never returns.
fn should_prompt(version: &str, later: Option<&(String, SystemTime)>, now: SystemTime) -> bool {
    match later {
        Some((put_off, at)) if put_off == version => now
            .duration_since(*at)
            .map_or(true, |waited| waited >= REMIND_AFTER),
        _ => true,
    }
}

/// A release's notes, made safe to show: no control characters, runs of blank
/// lines closed up, and no longer than the dialog has room for.
///
/// The notes come from the network and are not covered by the signature, so
/// they are treated as text from a stranger. The page sets them with
/// `textContent`; this is the half that keeps a megabyte of them, or a string
/// of bell characters, out of the window.
fn tidy_notes(notes: &str) -> String {
    let mut lines: Vec<String> = Vec::new();
    for line in notes.lines() {
        let line: String = line.chars().filter(|c| !c.is_control()).collect();
        let line = line.trim_end().to_owned();
        if line.is_empty() && lines.last().is_none_or(String::is_empty) {
            continue;
        }
        lines.push(line);
    }
    let text = lines.join("\n");
    let text = text.trim();
    if text.chars().count() <= NOTES_LIMIT {
        return text.to_owned();
    }
    let mut cut: String = text.chars().take(NOTES_LIMIT).collect();
    cut.truncate(cut.trim_end().len());
    cut.push('…');
    cut
}

/// An updater error as a sentence an operator can act on, and the library's
/// own words for the log.
///
/// The cases are told apart because they have different remedies: a network
/// that is down mends itself, a release with no build for this machine does
/// not, and a file that fails its signature is the one case where the right
/// advice is **not** to try again by another route without looking.
fn explain(error: &Error) -> Explained {
    let detail = error.to_string();
    // Whether the downloads page is the way on. True only where the file is
    // sound and it is *this copy's place on the disk* that is the obstacle.
    let by_hand = match error {
        Error::PreviousAppNotRestored(_) => true,
        Error::Io(io) => io.kind() != std::io::ErrorKind::StorageFull,
        Error::Reqwest(_)
        | Error::ReleaseNotFound
        | Error::Serialization(_)
        | Error::Semver(_)
        | Error::TargetNotFound(_)
        | Error::TargetsNotFound(_)
        | Error::Minisign(_)
        | Error::Base64(_)
        | Error::SignatureUtf8(_)
        | Error::SignedVersionMismatch { .. }
        | Error::MissingSignedVersion
        | Error::Network(_) => false,
        _ => true,
    };
    let said = match error {
        Error::Reqwest(_) => "Could not reach GitHub to look for a newer version. Check the \
                              internet connection — spoonstill will look again by itself."
            .to_owned(),
        Error::ReleaseNotFound | Error::Serialization(_) | Error::Semver(_) => {
            "GitHub answered, but not with a list of versions spoonstill can read. That is \
             usually a release still being published — it will look again by itself."
                .to_owned()
        }
        Error::TargetNotFound(_) | Error::TargetsNotFound(_) => {
            "The newest release has no build for this kind of computer.".to_owned()
        }
        Error::Minisign(_)
        | Error::Base64(_)
        | Error::SignatureUtf8(_)
        | Error::SignedVersionMismatch { .. }
        | Error::MissingSignedVersion => {
            "The download is not the file spoonstill's author signed, so it was not installed \
             and nothing was changed. If this happens again, do not install it by hand \
             either — report it."
                .to_owned()
        }
        Error::Network(_) => "GitHub would not hand over the download. Nothing was changed — \
                              try again in a few minutes."
            .to_owned(),
        Error::PreviousAppNotRestored(kept) => format!(
            "The new version could not be put in place, and the version you had is now at \
             {} — move it back to where spoonstill was, or install the new one from the \
             downloads page.",
            kept.display()
        ),
        Error::Io(io) if io.kind() == std::io::ErrorKind::ReadOnlyFilesystem => {
            "spoonstill is running from a place that cannot be written to. Move it to \
             Applications, open it from there, and update again."
                .to_owned()
        }
        Error::Io(io) if io.kind() == std::io::ErrorKind::PermissionDenied => {
            "This account is not allowed to replace spoonstill where it is installed, or the \
             request for permission was declined. Nothing was changed."
                .to_owned()
        }
        Error::Io(io) if io.kind() == std::io::ErrorKind::StorageFull => {
            "There is not enough free disk space to install the new version. Nothing was \
             changed."
                .to_owned()
        }
        _ => "The new version could not be installed. Nothing was changed — the downloads \
              page has it if this keeps happening."
            .to_owned(),
    };
    Explained {
        said,
        detail,
        by_hand,
    }
}

/// An updater error, explained.
struct Explained {
    /// The sentence an operator reads.
    said: String,
    /// The library's own words, for the log.
    detail: String,
    /// See [`Failure::by_hand`].
    by_hand: bool,
}

/// The executable this process was started from, and whether it is a bundle.
fn this_copy() -> Option<String> {
    match tauri::utils::platform::current_exe() {
        Ok(executable) => cannot_update(
            &executable,
            cfg!(debug_assertions),
            tauri::utils::platform::bundle_type().is_some(),
        ),
        Err(error) => Some(format!(
            "spoonstill could not work out where it is installed ({error}), so it cannot \
             replace itself."
        )),
    }
}

/// Ask whether a newer version has been published.
///
/// Never an error: "could not ask" is an answer the page has to draw, and it
/// carries when to ask again.
pub(crate) async fn check(app: &AppHandle, updates: &Updates) -> UpdateView {
    let current = app.package_info().version.to_string();
    let answered = |available, prompt| UpdateView {
        current: current.clone(),
        available,
        problem: None,
        detail: String::new(),
        prompt,
        again_in: CHECK_EVERY.as_secs(),
        supported: true,
    };
    let failed = |problem: String, detail: String, supported| UpdateView {
        current: current.clone(),
        available: None,
        problem: Some(problem),
        detail,
        prompt: false,
        again_in: if supported {
            RETRY_AFTER.as_secs()
        } else {
            // Nothing will change while this process runs.
            CHECK_EVERY.as_secs()
        },
        supported,
    };

    if let Some(why) = this_copy() {
        return failed(why, String::new(), false);
    }

    let updater = app
        .updater_builder()
        .timeout(CHECK_TIMEOUT)
        .configure_client(|client| {
            client
                .connect_timeout(CONNECT_TIMEOUT)
                .read_timeout(STALL_TIMEOUT)
        })
        .build();
    let found = match updater {
        Ok(updater) => updater.check().await,
        Err(error) => Err(error),
    };

    match found {
        Ok(None) => {
            if let Ok(mut slot) = updates.found.lock() {
                *slot = None;
            }
            answered(None, false)
        }
        Ok(Some(update)) => {
            let prompt = should_prompt(
                &update.version,
                updates
                    .later
                    .lock()
                    .ok()
                    .as_deref()
                    .and_then(Option::as_ref),
                SystemTime::now(),
            );
            let view = AvailableView {
                version: update.version.clone(),
                notes: tidy_notes(update.body.as_deref().unwrap_or_default()),
            };
            if let Ok(mut slot) = updates.found.lock() {
                *slot = Some(update);
            }
            answered(Some(view), prompt)
        }
        Err(error) => {
            let why = explain(&error);
            failed(why.said, why.detail, true)
        }
    }
}

/// Download the update the last check found, verify it, and put it in place.
///
/// Returns once the new version is where the old one was. On Windows it does
/// not return on success at all: the installer is started and this process
/// ends, because the installer cannot replace a running program.
///
/// # Errors
///
/// A [`Failure`] for the dialog. Nothing is changed on any failure: the file
/// is verified before it is unpacked, and the swap is one rename.
pub(crate) async fn install(
    updates: &Updates,
    on_progress: impl Fn(Progress) + Send + Sync,
    record: impl Fn(&str) + Send + Sync,
) -> Result<(), Failure> {
    let update = updates
        .found
        .lock()
        .ok()
        .and_then(|found| found.clone())
        .ok_or_else(|| {
            Failure::refused("There is no newer version to install — check for updates first.")
        })?;

    if updates.installing.swap(true, Ordering::SeqCst) {
        return Err(Failure::refused(
            "The new version is already being installed.",
        ));
    }
    // Released on every way out but the one that ends the process.
    let _busy = Busy(&updates.installing);

    let mut received: u64 = 0;
    let mut shown: u64 = u64::MAX;
    let bytes = update
        .download(
            |chunk, total| {
                received += chunk as u64;
                // One message per percent, or per quarter megabyte when the
                // size is not known: a chunk is a few kilobytes and the dialog
                // does not need three thousand messages to draw one bar.
                let step = match total {
                    Some(total) if total > 0 => received.saturating_mul(100) / total,
                    _ => received / (256 * 1024),
                };
                if step != shown {
                    shown = step;
                    on_progress(Progress::Downloading { received, total });
                }
            },
            || {},
        )
        .await
        .map_err(|error| failure(&error, &record))?;

    // `download` has verified the signature by here. Written down before the
    // install rather than after it, because on Windows there is no after.
    record(&format!(
        "{} downloaded and verified ({} bytes); installing over {}",
        update.version,
        bytes.len(),
        update.current_version
    ));
    on_progress(Progress::Installing);

    update
        .install(&bytes)
        .map_err(|error| failure(&error, &record))
}

/// A failed install for the dialog, with the library's words written down.
fn failure(error: &Error, record: &impl Fn(&str)) -> Failure {
    let why = explain(error);
    record(&format!("failed: {}", why.detail));
    Failure {
        said: why.said,
        by_hand: why.by_hand,
    }
}

/// Clears the "installing" flag when an install ends without ending the
/// process (D-115's reason for a guard: an early return cannot skip it).
struct Busy<'a>(&'a AtomicBool);

impl Drop for Busy<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn view(available: Option<&str>, problem: Option<&str>) -> UpdateView {
        UpdateView {
            current: "0.1.30".to_owned(),
            available: available.map(|version| AvailableView {
                version: version.to_owned(),
                notes: String::new(),
            }),
            problem: problem.map(str::to_owned),
            detail: String::new(),
            prompt: false,
            again_in: 0,
            supported: true,
        }
    }

    /// The guard that keeps an update out of a build directory. Each line is a
    /// place a `spoonstill-desktop` binary really runs from.
    #[test]
    fn only_an_installed_bundle_is_ever_offered_an_update() {
        let installed = Path::new("/Applications/spoonstill.app/Contents/MacOS/spoonstill-desktop");
        let home =
            Path::new("/Users/a/Applications/spoonstill.app/Contents/MacOS/spoonstill-desktop");
        let built = Path::new("/Users/a/spoonstill/target/release/spoonstill-desktop");
        let disk_image =
            Path::new("/Volumes/spoonstill/spoonstill.app/Contents/MacOS/spoonstill-desktop");
        let translocated = Path::new(
            "/private/var/folders/x/T/AppTranslocation/1B2C/d/spoonstill.app/Contents/MacOS/spoonstill-desktop",
        );

        // A debug build never, wherever it is.
        assert!(cannot_update(installed, true, true).is_some());
        // Nor a binary the bundler never touched.
        assert!(cannot_update(installed, false, false).is_some());

        if cfg!(target_os = "macos") {
            assert_eq!(cannot_update(installed, false, true), None);
            assert_eq!(cannot_update(home, false, true), None);
            let why = cannot_update(built, false, true).expect("a build directory is refused");
            assert!(why.contains("installer"), "{why}");
            for read_only in [disk_image, translocated] {
                let why =
                    cannot_update(read_only, false, true).expect("refused before the download");
                assert!(why.contains("Move it to Applications"), "{why}");
            }
        }
    }

    /// "Later" is a day, for one version.
    #[test]
    fn later_silences_one_version_for_a_day_and_no_other() {
        let pressed = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000);
        let later = Some(("0.1.31".to_owned(), pressed));
        let after = |seconds| pressed + Duration::from_secs(seconds);

        assert!(should_prompt("0.1.31", None, pressed), "never put off");
        assert!(!should_prompt("0.1.31", later.as_ref(), after(60)));
        assert!(!should_prompt(
            "0.1.31",
            later.as_ref(),
            after(REMIND_AFTER.as_secs() - 1)
        ));
        assert!(should_prompt(
            "0.1.31",
            later.as_ref(),
            after(REMIND_AFTER.as_secs())
        ));
        // A newer release than the one put off is news.
        assert!(should_prompt("0.1.32", later.as_ref(), after(60)));
        // A clock set back must not leave the dialog silent for ever.
        assert!(should_prompt(
            "0.1.31",
            later.as_ref(),
            pressed - Duration::from_secs(3600)
        ));
    }

    /// The notes are a stranger's text: bounded, and with nothing in them a
    /// terminal or a text box would act on.
    #[test]
    fn release_notes_are_bounded_and_carry_no_control_characters() {
        assert_eq!(
            tidy_notes("  Faster renders.\r\n\r\n\r\n\r\nFewer crashes.\n"),
            "Faster renders.\n\nFewer crashes."
        );
        assert_eq!(tidy_notes("a\u{7}b\u{1b}[31mc\u{0}"), "ab[31mc");
        assert_eq!(tidy_notes(""), "");

        let long = "é".repeat(NOTES_LIMIT * 4);
        let cut = tidy_notes(&long);
        assert_eq!(
            cut.chars().count(),
            NOTES_LIMIT + 1,
            "the limit, and the ellipsis"
        );
        assert!(cut.ends_with('…'));
    }

    /// The one failure whose advice must not be "get it another way".
    #[test]
    fn a_file_that_fails_its_signature_is_never_described_as_a_network_problem() {
        for error in [
            Error::MissingSignedVersion,
            Error::SignedVersionMismatch {
                signed: "0.1.2".to_owned(),
                announced: "9.9.9".to_owned(),
            },
            Error::SignatureUtf8("x".to_owned()),
        ] {
            let why = explain(&error);
            let said = &why.said;
            assert!(said.contains("signed"), "{said}");
            assert!(said.contains("do not install it by hand"), "{said}");
            assert!(!said.contains("internet"), "{said}");
            assert!(!why.detail.is_empty());
            // And the dialog is not handed a button that says the opposite.
            assert!(!why.by_hand, "the downloads page is offered for: {said}");
        }

        let said = explain(&Error::ReleaseNotFound).said;
        assert!(said.contains("look again by itself"), "{said}");
        let said = explain(&Error::TargetNotFound("darwin-aarch64".to_owned())).said;
        assert!(
            said.contains("no build for this kind of computer"),
            "{said}"
        );

        // Where the file is sound and the obstacle is where this copy sits,
        // fetching it by hand is the way on — and is offered.
        for kind in [
            std::io::ErrorKind::ReadOnlyFilesystem,
            std::io::ErrorKind::PermissionDenied,
        ] {
            let why = explain(&Error::Io(std::io::Error::from(kind)));
            assert!(why.by_hand, "{}", why.said);
        }
        let read_only = explain(&Error::Io(std::io::Error::from(
            std::io::ErrorKind::ReadOnlyFilesystem,
        )));
        assert!(read_only.said.contains("Move it to"), "{}", read_only.said);
        // A full disk is not mended by downloading the same file again.
        let full = explain(&Error::Io(std::io::Error::from(
            std::io::ErrorKind::StorageFull,
        )));
        assert!(!full.by_hand, "{}", full.said);
    }

    /// What the activity log is given: a failure is an `Err`, so `journalled`
    /// writes it at the level a failure has.
    #[test]
    fn a_check_that_could_not_be_made_is_logged_as_a_failure() {
        assert_eq!(
            view(Some("0.1.31"), None).said(),
            Ok("0.1.31 is available; this is 0.1.30".to_owned())
        );
        assert_eq!(
            view(None, None).said(),
            Ok("0.1.30 is the newest version".to_owned())
        );
        assert!(view(None, Some("offline")).said().is_err());
    }
}
