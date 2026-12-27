//! Every external program this application needs, checked and installed in one
//! place (D-105).
//!
//! Two subsystems own binaries — `spoonstill_media::tools` has `ffmpeg` and
//! `ffprobe`, `spoonstill_tts` has whatever its providers shell out to — and
//! before this module a control surface had to know which was which. The
//! window knew about `install_provider` and nothing about FFmpeg, so the
//! screen reporting the *more* serious of the two problems was the one that
//! could do less about it: a missing voice service had a button, and a missing
//! FFmpeg had the string `brew install ffmpeg`.
//!
//! It lives here rather than in the window because D-010 says the shell owns
//! no business logic and may not reach `spoonstill-media` at all — and because
//! "if the CLI cannot do it, it does not exist". `still doctor` and the
//! window's Install buttons are two faces of the functions below.
//!
//! Nothing here downloads anything from us. Every install is the platform's
//! own package manager, run because somebody pressed a button that said
//! install — which is not what D-012 refuses (that is fetching a *build*
//! nobody chose, silently, at render time).

use spoonstill_core::Remedy;

/// The id of the FFmpeg pair, as it crosses into a control surface.
pub use spoonstill_media::tools::FFMPEG_TOOL as FFMPEG;

/// One external program, and whether this machine can run it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolReport {
    /// What to pass back to [`install`]. `"ffmpeg"`, or a provider id.
    pub id: String,
    /// What it is for, in the operator's terms — shown beside the id so a
    /// list of tools reads as a list of capabilities rather than of binaries.
    pub purpose: &'static str,
    /// Nothing to do.
    pub ready: bool,
    /// What is wrong and what fixes it. [`None`] exactly when `ready`.
    pub remedy: Option<Remedy>,
    /// Which build this is, when somebody has paid for the answer (D-151).
    ///
    /// `None` from [`ffmpeg`] and [`provider`] on purpose: those are a stat and
    /// are on the path of every validate, and asking a binary its version is a
    /// spawn. [`check_all`] fills it, because its two callers — `still doctor`
    /// and the window's Settings card — are a person asking *what is on this
    /// machine*, which is the one question a version answers.
    pub version: Option<String>,
}

impl ToolReport {
    /// Whether a control surface has a button to draw for this.
    #[must_use]
    pub fn is_installable(&self) -> bool {
        self.remedy.as_ref().is_some_and(Remedy::is_installable)
    }
}

/// Whether FFmpeg and ffprobe are both runnable on this machine.
///
/// A stat rather than a spawn: this is on the path of every validate, and the
/// spawn itself is still the authority (D-103).
#[must_use]
pub fn ffmpeg() -> ToolReport {
    report(
        FFMPEG,
        "turning your photos into video",
        spoonstill_media::Tools::from_env().ready(),
    )
}

/// Whether a voice provider's tooling is runnable on this machine.
///
/// A provider id this build does not have is itself a report — not ready, and
/// not installable, because the fix is to correct `project.yaml` rather than
/// to fetch anything.
#[must_use]
pub fn provider(id: &str) -> ToolReport {
    const PURPOSE: &str = "reading your written lines aloud";

    match crate::tts::provider(id) {
        Err(error) => ToolReport {
            id: id.to_owned(),
            purpose: PURPOSE,
            ready: false,
            version: None,
            remedy: Some(Remedy::manual(
                "This project asks for a voice service this version of spoonstill does \
                 not have.",
                error.to_string(),
            )),
        },
        Ok(engine) => report(
            engine.id(),
            PURPOSE,
            match engine.availability() {
                crate::tts::Availability::Ready => Ok(()),
                crate::tts::Availability::Missing(remedy) => Err(remedy),
            },
        ),
    }
}

/// Every tool at once, in the order a render needs them.
///
/// FFmpeg first because a machine without it cannot make a film at all, and
/// telling somebody their voice service is missing while the renderer is also
/// missing is answering the second question first. This is what a launch-time
/// check and `still doctor` both read.
#[must_use]
pub fn check_all() -> Vec<ToolReport> {
    let mut ffmpeg = ffmpeg();
    // Only when it runs: asking a binary that is not there for its version is
    // a spawn that can only fail, and the remedy already says what is wrong.
    if ffmpeg.ready {
        ffmpeg.version = Some(spoonstill_media::Tools::from_env().ffmpeg_version());
    }
    let mut all = vec![ffmpeg];
    all.extend(crate::tts::providers().iter().map(|p| provider(p.id())));
    all
}

/// One hardware video encoder, as a control surface sees it (D-159).
///
/// Flattened out of [`spoonstill_media::hardware::Support`] because D-010 keeps
/// the window out of `spoonstill-media` entirely, so the shape that crosses
/// into a control surface has to be owned up here.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccelReport {
    /// The FFmpeg encoder name — `h264_nvenc`.
    pub encoder: String,
    /// The hardware, in the operator's terms — `NVIDIA (NVENC)`.
    pub vendor: String,
    /// It encoded a frame on this machine. The only status that means anything.
    pub usable: bool,
    /// Whether this FFmpeg build has it compiled in at all.
    ///
    /// Separate from `usable` because the two failures need different
    /// sentences: a build without it is a build choice, and a build with it
    /// that will not run is a machine fact.
    pub present: bool,
    /// FFmpeg's own reason, when there is one. Empty when `usable`.
    pub detail: String,
}

/// What hardware encoding this machine could do, if it were asked to.
///
/// Nothing here changes what renders — the encoder is D-036's `libx264` and
/// D-144 measured why that is still right at 4K. This exists because "is it
/// using my GPU" had no answer on any surface, and because a bundle from a
/// stranger's machine should carry it (D-016).
///
/// Costs several process spawns, so it is on `still doctor` and the bundle and
/// nowhere on the render path — D-151's split.
#[must_use]
pub fn hardware() -> Vec<AccelReport> {
    use spoonstill_media::hardware::Support;

    spoonstill_media::hardware::detect(&spoonstill_media::Tools::from_env())
        .into_iter()
        .map(|one| {
            let (usable, present, detail) = match one.support {
                Support::Usable => (true, true, String::new()),
                Support::Unusable { reason } => (false, true, reason),
                Support::Absent => (false, false, String::new()),
            };
            AccelReport {
                encoder: one.candidate.encoder.to_string(),
                vendor: one.candidate.vendor.to_string(),
                usable,
                present,
                detail,
            }
        })
        .collect()
}

/// The environment variable that overrides the machine's graphics setting for
/// one process: `off` (or `0`, `no`, `cpu`) renders on the processor, `on` asks
/// the card. The gate scripts set `off`, because their byte-identity
/// assertions describe libx264 and must not change with the machine running
/// them (D-199).
pub const GRAPHICS_ENV: &str = "SPOONSTILL_GRAPHICS";

/// The encoder a render uses when nobody named one (D-199).
///
/// The graphics card, when the machine has one that **encoded a frame here**
/// (D-159's proof, never a listing) and the operator has not turned it off in
/// Settings, `still graphics off`, or [`GRAPHICS_ENV`]; otherwise D-036's
/// libx264. Detection costs a few FFmpeg spawns, so it is done once per process
/// and remembered — a window renders many times and asks once.
///
/// Called by the control surfaces, never by [`crate::film::render_project`]
/// itself: a library call that names no encoder still means libx264, so every
/// test that pins a film's bytes keeps describing the same film.
#[must_use]
pub fn default_encoder() -> spoonstill_media::hardware::VideoEncoder {
    use spoonstill_media::hardware::VideoEncoder;
    let wanted = match std::env::var(GRAPHICS_ENV)
        .ok()
        .map(|v| v.trim().to_ascii_lowercase())
        .as_deref()
    {
        Some("off" | "0" | "no" | "false" | "cpu" | "software") => false,
        Some("on" | "1" | "yes" | "true" | "gpu" | "auto") => true,
        _ => crate::machine::load().uses_graphics(),
    };
    if !wanted {
        return VideoEncoder::Software;
    }
    best_graphics().unwrap_or(VideoEncoder::Software)
}

/// The best hardware encoder this machine can run, found once per process.
#[must_use]
pub fn best_graphics() -> Option<spoonstill_media::hardware::VideoEncoder> {
    static BEST: std::sync::OnceLock<Option<spoonstill_media::hardware::VideoEncoder>> =
        std::sync::OnceLock::new();
    BEST.get_or_init(|| {
        let tools = spoonstill_media::Tools::from_env();
        if !tools.ffmpeg().is_file() {
            return None;
        }
        spoonstill_media::hardware::best_hardware(&spoonstill_media::hardware::detect(&tools))
    })
    .clone()
}

/// An encoder in the operator's terms: `NVIDIA (NVENC)`, or the processor.
#[must_use]
pub fn encoder_label(encoder: &spoonstill_media::hardware::VideoEncoder) -> String {
    if encoder.is_software() {
        return "the processor (libx264)".to_owned();
    }
    spoonstill_media::hardware::candidates()
        .iter()
        .find(|candidate| candidate.encoder == encoder.name())
        .map_or_else(
            || encoder.name().to_owned(),
            |candidate| format!("the graphics card, {}", candidate.vendor),
        )
}

/// Fetch one tool through this machine's own package manager.
///
/// # Errors
///
/// A [`Remedy`] naming every candidate that was tried and what each said.
/// Deliberately not installable: pressing again would do the same thing, and
/// what the operator needs at that point is the detail.
pub fn install(tool: &str) -> Result<String, Remedy> {
    if tool == FFMPEG {
        return spoonstill_media::tools::install();
    }
    crate::tts::provider(tool)
        .map_err(|error| {
            Remedy::manual(
                "There is nothing to install for that — spoonstill does not have a voice \
                 service by that name.",
                error.to_string(),
            )
        })?
        .install()
        .map_err(|error| {
            Remedy::manual(
                "Spoonstill could not install the voice service for you. Installing it \
                 yourself, then pressing Check again, is the usual fix.",
                error.to_string(),
            )
        })
}

/// Build a report from whatever the owning subsystem answered.
fn report(id: &str, purpose: &'static str, checked: Result<(), Remedy>) -> ToolReport {
    ToolReport {
        id: id.to_owned(),
        purpose,
        ready: checked.is_ok(),
        remedy: checked.err(),
        version: None,
    }
}

/// The voices-on-this-computer kit (D-226): whether it speaks, and whether it
/// also holds the models the Recap camera looks at pictures with — their mood
/// (D-223), who is in them and how far away each part is (D-225, D-254). A kit
/// installed before either speaks and is incomplete; installing again adds
/// them.
#[must_use]
pub fn voice_kit() -> (bool, bool) {
    let kit = spoonstill_tts::kokoro::Kit::from_env();
    let ready = kit
        .as_ref()
        .is_some_and(spoonstill_tts::kokoro::Kit::is_ready);
    let complete = kit.as_ref().is_some_and(spoonstill_tts::kokoro::Kit::sees);
    (ready, complete)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The list a launch check and `still doctor` both read has FFmpeg first,
    /// because a machine that cannot render at all should not be told about
    /// voices first.
    #[test]
    fn ffmpeg_is_reported_before_any_voice_service() {
        let all = check_all();
        assert_eq!(all.first().map(|t| t.id.as_str()), Some(FFMPEG), "{all:?}");
        assert!(all.len() > 1, "there is at least one provider: {all:?}");
    }

    /// Ready and "has a remedy" are the same fact said twice, and they must
    /// never disagree — a ready tool with a remedy would draw an Install
    /// button over a working installation, which is the bug D-104 fixed.
    #[test]
    fn a_ready_tool_has_nothing_to_report() {
        for tool in check_all() {
            assert_eq!(
                tool.ready,
                tool.remedy.is_none(),
                "{} says ready={} and remedy={:?}",
                tool.id,
                tool.ready,
                tool.remedy
            );
            assert!(!tool.purpose.is_empty(), "{} has no purpose", tool.id);
        }
    }

    /// A provider id nothing implements is a report rather than a panic, and
    /// it offers no button — the fix is to correct `project.yaml`, and a
    /// package manager cannot do that.
    #[test]
    fn an_unknown_provider_is_reported_and_not_installable() {
        let unknown = provider("no-such-provider-9d2f1");
        assert!(!unknown.ready);
        assert!(
            !unknown.is_installable(),
            "there is no package manager for a typo: {unknown:?}"
        );
        assert!(
            install("no-such-provider-9d2f1").is_err(),
            "and installing it is refused rather than attempted"
        );
    }
}
