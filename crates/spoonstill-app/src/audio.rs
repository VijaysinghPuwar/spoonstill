//! Resolving an [`AudioSource`] to `(normalized path, measured duration)`
//! (D-020, D-021, D-043).
//!
//! This is the join between the domain's three audio sources and the one shape
//! the renderer accepts. Every source ends at the same place:
//!
//! ```text
//! AudioSource::File   -> normalize the operator's recording into the cache
//! AudioSource::Silent -> generate a silent track of an exact sample count
//! AudioSource::Tts    -> synthesize with a provider, then normalize
//!         all three -> ffprobe the artifact -> (path, duration)
//! ```
//!
//! The renderer never learns which branch a scene took. That is D-020's actual
//! test — "adding a fourth source must not touch the renderer" — and slice 4
//! is the proof: speaking a line was added here, and nothing downstream of
//! `(path, duration)` was touched to make it work.
//!
//! ## The cache is content-addressed, and that is a correctness requirement
//!
//! D-043: never key on a path. A file that moves must keep its cache entry,
//! and two scenes pointing at the same recording must share one — with BYOK a
//! cache miss costs the operator money, and at M2 it already costs them a
//! re-encode per scene.
//!
//! So the key is the *content* plus the normalization profile:
//!
//! | Source | Key |
//! |---|---|
//! | `File` | `hash(file bytes, profile)` |
//! | `Silent` | `hash("silent", sample count, profile)` |
//! | `Tts` | `hash(text, provider, voice, settings, profile)` |
//!
//! The TTS key is the one that matters most: with BYOK a miss costs the
//! operator money, so it must hit for a line that has not changed even when the
//! project has been renamed, moved, or re-imported. Nothing in it is a path.
//! The provider's own raw output is kept beside the normalized artifact for the
//! same reason — re-normalizing must never mean speaking the line again.
//!
//! ## What lives here and what waits for M3
//!
//! The cache is a **directory of content-named files**, with no index. That is
//! deliberate for M2: `.spoonstill/state.db` is M3's deliverable, and a cache
//! that needs a database to be readable cannot be inspected with `ls` when
//! something goes wrong. A cache hit is still *measured* rather than trusted
//! (D-021) — the artifact is probed on every run, which is what catches a
//! half-written or hand-corrupted entry.

use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

use spoonstill_core::diagnostics::{Diagnostics, Event};
use spoonstill_core::hash::{Fnv1a, fnv1a_fields};
use spoonstill_core::project::MAX_SCENE_SECONDS;
use spoonstill_core::{AudioSource, SAMPLE_RATE, STATE_DIR};
use spoonstill_media::audio::{self, NORMALIZED_EXT, NORMALIZED_PROFILE, Shape, Trim};
use spoonstill_media::scene::Cancel;
use spoonstill_media::{MediaError, Tools};
use spoonstill_tts::TtsError;

use crate::ahead::{Ahead, Line};

/// Where normalized audio lives, under [`STATE_DIR`], one path component per
/// entry (D-188).
///
/// **Two components rather than the string `"cache/audio"`**, because
/// `Path::join` takes a separator inside its argument verbatim: on Windows
/// that produced `…\.spoonstill\cache/audio\tts-….wav` in every place this
/// program writes a path down — `runs.csv`, the project's own JSON Lines, the
/// diagnostics bundle a stranger reads, and the `scene resolved` line an
/// operator is sent to look at. Counted in this machine's real log: of
/// 25 479 rows, **15 572 carry `cache/audio` and 92 carry `cache\audio`** —
/// two spellings of one directory in one file, so a search for either misses
/// the other.
///
/// **The directory on disk does not move**, which is the whole reason this is
/// safe to change: Win32 accepts either separator, so both spellings name
/// `.spoonstill\cache\audio` and no cached narration is orphaned. Only what is
/// printed changes — which is exactly the second half of D-142's complaint,
/// one constant along.
pub const AUDIO_CACHE_DIR: [&str; 2] = ["cache", "audio"];

/// How much provider padding a spoken scene keeps, and the fact that a
/// supplied recording keeps all of its own.
///
/// This is the project's policy, resolved once and passed down, rather than a
/// constant read inside the resolver — the values are settings (`tts.trim_head`
/// and `tts.trim_tail`) and they are part of the cache key, so they have to
/// travel with the request that uses them.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AudioPolicy {
    /// Applied to synthesized speech only.
    pub trim: Trim,
}

/// Seconds of a provider's leading silence to keep (D-084).
pub const DEFAULT_TRIM_HEAD: f64 = 0.10;

/// Seconds of its trailing silence to keep.
///
/// Not zero: a cut landing on the final consonant sounds like a dropped frame.
/// A quarter of a beat reads as punctuation.
pub const DEFAULT_TRIM_TAIL: f64 = 0.25;

impl Default for AudioPolicy {
    fn default() -> Self {
        AudioPolicy {
            trim: Trim {
                head_seconds: DEFAULT_TRIM_HEAD,
                tail_seconds: DEFAULT_TRIM_TAIL,
            },
        }
    }
}

/// Extension for a provider's raw output, before normalization.
///
/// Deliberately not `.mp3`: providers differ, and FFmpeg picks a demuxer by
/// sniffing content rather than by reading an extension, so a name that claims
/// a format would be a lie with no upside.
const SPOKEN_EXT: &str = "spoken";

/// Chunk size for hashing a source file.
///
/// Big enough that the syscall overhead disappears, small enough that hashing
/// eight narrations at once is 512 KB of buffers rather than eight whole files.
const HASH_CHUNK: usize = 64 * 1024;

/// A resolved narration: the pair the renderer consumes, and nothing else.
#[derive(Debug, Clone, PartialEq)]
pub struct ResolvedAudio {
    /// The normalized artifact, in the cache.
    pub path: PathBuf,
    /// The content key of that artifact — the cache name it was stored under.
    ///
    /// This is the narration's *identity*, and it is what a segment key needs
    /// (D-107). Two recordings of the same length are not the same narration,
    /// and the duration alone cannot tell them apart.
    pub key: u64,
    /// Its duration in seconds, measured on that artifact (D-021).
    pub duration: f64,
    /// Whether the artifact was already there (D-043's whole point).
    pub reused: bool,
    /// Which source this came from, for the log and the review grid.
    pub kind: &'static str,
}

/// Why a scene's narration could not be resolved.
#[derive(Debug)]
pub enum AudioError {
    /// The line could not be spoken.
    ///
    /// A named, typed refusal rather than a panic or a silent silent-scene:
    /// substituting silence for a line somebody wrote would produce a film
    /// that looks finished and is not (D-020).
    Tts(Box<TtsError>),
    /// A `File` scene reached this layer without a resolved path. A bug, not
    /// operator error — import returns one for every `File` scene it keeps.
    NoResolvedPath,
    /// The operator stopped the run before this narration was resolved
    /// (D-186).
    Cancelled,
    /// The measured duration is not one we will render (D-021).
    DurationOutOfRange {
        /// What was measured, or declared.
        seconds: f64,
    },
    /// Anything from the process boundary.
    Media(Box<MediaError>),
    /// Reading the source in order to key the cache.
    Io {
        /// The file being read.
        path: PathBuf,
        /// The underlying error.
        source: std::io::Error,
    },
}

impl AudioError {
    /// Whether asking for this narration again later in the same run could
    /// work (D-231): only a voice service that faltered says so. A recording
    /// that will not decode, a duration out of range or a missing tool answers
    /// the same however often it is asked.
    #[must_use]
    pub fn worth_asking_later(&self) -> bool {
        matches!(self, AudioError::Tts(error) if error.worth_asking_later())
    }

    /// Whether this is the operator stopping the run rather than a narration
    /// going wrong, whichever layer noticed first (D-238).
    #[must_use]
    pub fn was_stopped(&self) -> bool {
        match self {
            AudioError::Cancelled => true,
            AudioError::Tts(error) => matches!(**error, TtsError::Cancelled { .. }),
            AudioError::Media(error) => error.was_stopped(),
            _ => false,
        }
    }
}

impl std::fmt::Display for AudioError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            AudioError::Tts(e) => write!(f, "cannot speak its line — {e}"),
            AudioError::Cancelled => {
                f.write_str("was not resolved — the run was stopped before it got there")
            }
            AudioError::NoResolvedPath => {
                f.write_str("has a supplied narration whose path was never resolved")
            }
            AudioError::DurationOutOfRange { seconds } => write!(
                f,
                "resolves to {seconds:.3}s of narration, which is not renderable — \
                 it must be above zero and at most {MAX_SCENE_SECONDS:.0}s (D-021)"
            ),
            AudioError::Media(e) => write!(f, "{e}"),
            AudioError::Io { path, source } => {
                write!(f, "could not read {}: {source}", path.display())
            }
        }
    }
}

impl std::error::Error for AudioError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            AudioError::Tts(e) => Some(e),
            AudioError::Media(e) => Some(e),
            AudioError::Io { source, .. } => Some(source),
            _ => None,
        }
    }
}

impl From<TtsError> for AudioError {
    fn from(e: TtsError) -> Self {
        AudioError::Tts(Box::new(e))
    }
}

impl From<MediaError> for AudioError {
    fn from(e: MediaError) -> Self {
        AudioError::Media(Box::new(e))
    }
}

/// The project's normalized-audio cache.
///
/// `Clone` shares the memo rather than copying it, because a clone of this is
/// the same cache: two handles on one directory that have both already asked
/// `ffprobe` the same question must not ask it twice.
#[derive(Debug, Clone)]
pub struct AudioCache {
    directory: PathBuf,
    measured: Arc<Measured>,
    ahead: Arc<Ahead>,
}

impl AudioCache {
    /// The cache belonging to a project root (D-013).
    #[must_use]
    pub fn in_project(root: &Path) -> Self {
        AudioCache {
            directory: AUDIO_CACHE_DIR
                .iter()
                .fold(root.join(STATE_DIR), |path, part| path.join(part)),
            measured: Arc::default(),
            ahead: Arc::default(),
        }
    }

    /// The same cache, told every narration this render will want in film
    /// order, so that lines beside each other can share a request (D-241).
    #[must_use]
    pub fn expecting<'a>(self, sources: impl IntoIterator<Item = &'a AudioSource>) -> Self {
        let lines = sources.into_iter().filter_map(|source| {
            let AudioSource::Tts {
                text,
                provider,
                voice,
                settings,
            } = source
            else {
                return None;
            };
            Some(Line {
                key: speech_key(source)?,
                text: text.clone(),
                provider: provider.0.clone(),
                voice: voice.0.clone(),
                settings: settings.sorted().values,
            })
        });
        let ahead = Ahead::of(lines, |key| self.spoken_path(key).exists());
        AudioCache {
            ahead: Arc::new(ahead),
            ..self
        }
    }

    /// Where the cache is, for the diagnostics bundle and for `ls`.
    #[must_use]
    pub fn directory(&self) -> &Path {
        &self.directory
    }

    /// The artifact path for one key.
    #[must_use]
    pub fn path_for(&self, kind: &str, key: u64) -> PathBuf {
        self.directory
            .join(format!("{kind}-{key:016x}.{NORMALIZED_EXT}"))
    }

    /// Where a provider's raw output lives.
    ///
    /// **Keyed on the words, not on the normalization.** This is the whole
    /// point of keeping it: changing the normalization profile, or the trim, or
    /// the loudness target must re-*normalize* every line and re-*speak* none
    /// of them. With BYOK the difference is the operator's money; with any
    /// provider it is their afternoon.
    #[must_use]
    pub fn spoken_path(&self, key: u64) -> PathBuf {
        self.directory
            .join(format!("spoken-{key:016x}.{SPOKEN_EXT}"))
    }

    /// Is this the name of a **derived** artifact — one this machine can make
    /// again from what is still on disk (D-147)?
    ///
    /// True for exactly what [`AudioCache::path_for`] writes: a source kind,
    /// a dash, sixteen hex digits, and [`NORMALIZED_EXT`]. That is the layer a
    /// sweep may take, because recreating it is one local FFmpeg pass.
    ///
    /// **False for `spoken-`**, which is a provider's raw output and therefore
    /// a network call and, under D-014, the operator's money. The extension
    /// already separates them; the prefix is refused as well, because the rule
    /// is about *what a file is*, not about how it happens to be spelled today.
    ///
    /// False for anything else, including a file an operator put here
    /// themselves: a cache is not a licence to delete a stranger's file — the
    /// same rule `is_our_segment` follows (D-109).
    #[must_use]
    pub fn is_derived_name(name: &str) -> bool {
        let Some(rest) = name.strip_suffix(&format!(".{NORMALIZED_EXT}")) else {
            return false;
        };
        let Some((kind, key)) = rest.split_once('-') else {
            return false;
        };
        kind != "spoken"
            && !kind.is_empty()
            && kind.bytes().all(|b| b.is_ascii_lowercase())
            && key.len() == 16
            && key.bytes().all(|b| b.is_ascii_hexdigit())
    }

    /// Remove the temporaries a voice provider left here when its process was
    /// killed outright, and say how many bytes that freed (D-232).
    ///
    /// Every provider writes its line and its take under a temporary name and
    /// removes or renames it when it finishes, fails or is stopped. A crash, a
    /// force quit or a power cut runs none of that: on 2026-12-19 one hard
    /// kill of a Piper render left eight scripts and six takes here, and
    /// nothing ever looked at them again. The scripts are the operator's own
    /// words, which is a second reason they should not stay.
    ///
    /// Only the exact names the providers write are taken — see
    /// [`abandoned_temporary`] — never a narration, never a derived file, never
    /// a stranger's. One this process is still writing is left alone, and so
    /// is any touched in the last minute, by the rule `sweep_partials` already
    /// follows. **Never fails**: being unable to tidy is not a reason to
    /// withhold a film.
    pub fn sweep_abandoned(&self) -> u64 {
        sweep_abandoned_settled_before(
            &self.directory,
            std::time::SystemTime::now(),
            std::process::id(),
        )
    }
}

/// How long a temporary must have sat untouched before it counts as
/// abandoned: the same minute `atomic::sweep_partials` waits.
const ABANDONED_AFTER: std::time::Duration = std::time::Duration::from_secs(60);

/// `spoken-` and sixteen hex digits, the name of a narration's raw take
/// without its extension — what every provider temporary is named after.
fn is_spoken_stem(stem: &str) -> bool {
    stem.strip_prefix("spoken-")
        .is_some_and(|key| key.len() == 16 && key.bytes().all(|b| b.is_ascii_hexdigit()))
}

/// `<digits>-<digits>`, a process id and a counter, and the process id.
fn pid_and_counter(text: &str) -> Option<u32> {
    let (pid, counter) = text.split_once('-')?;
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    (digits(pid) && digits(counter)).then(|| pid.parse().ok())?
}

/// Whether `name` is a temporary a voice provider writes in this cache, and
/// if so the process that wrote it, when the name says.
///
/// `None` is "not ours, leave it". `Some(None)` is ours with no process in
/// its name. The shapes, each the exact one its writer produces:
///
/// - `atomic::partial_path` of a narration or of a file beside one —
///   `.spoken-<key>.spoken.partial-<pid>-<n>.spoken`, and `.txt`, `.srt` and
///   `.partN.mp3` beside it: Edge's and Piper's;
/// - `spoken-<key>.text-<pid>-<n>`: the line Kokoro speaks from;
/// - `spoken-<key>.spoken.partial`: the take Kokoro's helper writes;
/// - `<kind>-<key>.align-<pid>-<n>.txt` and `.tsv`: a word timing's caption
///   and answer, beside the narration it times.
fn abandoned_temporary(name: &str) -> Option<Option<u32>> {
    if let Some(dotted) = name.strip_prefix('.') {
        let (destination, after) = dotted.split_once(".partial-")?;
        let (stem, _) = destination.split_once('.')?;
        if !is_spoken_stem(stem) || !spoonstill_media::atomic::is_partial_of(name, destination) {
            return None;
        }
        let ids = after.rsplit_once('.').map_or(after, |(ids, _)| ids);
        return Some(Some(pid_and_counter(ids)?));
    }
    let (stem, rest) = name.split_once('.')?;
    if is_spoken_stem(stem) {
        if rest == format!("{SPOKEN_EXT}.partial") {
            return Some(None);
        }
        return Some(Some(pid_and_counter(rest.strip_prefix("text-")?)?));
    }
    let (kind, key) = stem.split_once('-')?;
    let ids = rest
        .strip_prefix("align-")?
        .strip_suffix(".txt")
        .or_else(|| rest.strip_prefix("align-")?.strip_suffix(".tsv"))?;
    let derived = !kind.is_empty()
        && kind.bytes().all(|b| b.is_ascii_lowercase())
        && key.len() == 16
        && key.bytes().all(|b| b.is_ascii_hexdigit());
    derived.then_some(())?;
    Some(Some(pid_and_counter(ids)?))
}

/// [`AudioCache::sweep_abandoned`] with the clock and the process supplied,
/// so the age rule is testable without waiting a minute.
fn sweep_abandoned_settled_before(dir: &Path, now: std::time::SystemTime, own: u32) -> u64 {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return 0;
    };
    let mut freed = 0;
    for entry in entries.flatten() {
        let Some(name) = entry.file_name().to_str().map(ToOwned::to_owned) else {
            continue;
        };
        let Some(writer) = abandoned_temporary(&name) else {
            continue;
        };
        if writer == Some(own) {
            continue;
        }
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        if !meta.is_file() {
            continue;
        }
        let recent = meta
            .modified()
            .ok()
            .and_then(|m| now.duration_since(m).ok())
            .is_none_or(|age| age < ABANDONED_AFTER);
        if recent {
            continue;
        }
        if std::fs::remove_file(entry.path()).is_ok() {
            freed += meta.len();
        }
    }
    freed
}

/// The sample line a voice audition speaks when the operator has not written
/// one of their own.
///
/// Short on purpose: an audition is a decision about timbre, and a long line
/// is a long wait for the same decision.
pub const PREVIEW_LINE: &str = "This is how this voice will read your narration.";

/// Speak one line in a voice the operator is considering, and hand back the
/// artifact to play.
///
/// This is an **audition**, not a render: nothing about the project changes,
/// `project.yaml` is not written (D-013), and no scene is bound to the voice.
/// It exists because choosing a voice by reading `en-GB-RyanNeural` off a list
/// is not choosing a voice.
///
/// It goes through the same cache and the same normalization as a real scene
/// (D-084), for two reasons. The audition sounds like the film will sound,
/// levelled and trimmed the same way — an audition at a different loudness is
/// a lie about the result. And auditioning the same voice twice costs nothing,
/// which is the difference between comparing six voices and settling for the
/// first one that works.
///
/// # Errors
///
/// [`AudioError`] — an unreachable provider, an unknown voice, an empty line.
pub fn preview(
    root: &Path,
    provider: &str,
    voice: &str,
    text: &str,
    speed: Option<f64>,
) -> Result<ResolvedAudio, AudioError> {
    // The trim is the project's, read from its own settings, so that the
    // audition is trimmed exactly as the render would trim it. A project whose
    // settings will not parse still auditions — with the defaults, and with the
    // problem left for `validate` to report, because a broken `fps` is not a
    // reason to refuse to play a voice.
    let settings = crate::import::settings::load(root)
        .map(|(settings, _)| settings)
        .unwrap_or_default();
    let policy = AudioPolicy {
        trim: Trim {
            head_seconds: settings.trim_head,
            tail_seconds: settings.trim_tail,
        },
    };

    let source = AudioSource::Tts {
        text: text.trim().to_owned(),
        provider: spoonstill_core::project::ProviderId(provider.to_owned()),
        voice: spoonstill_core::project::VoiceId(voice.to_owned()),
        settings: spoonstill_core::project::TtsSettings {
            // Heard at the pace the render will use.
            values: speed
                .map(|speed| crate::film::speed_values(provider, speed))
                .unwrap_or_default(),
        },
    };

    // The log is opened before the work, like a render's is (D-016): an
    // audition that fails is exactly as diagnosable as a scene that fails.
    // Both sinks (D-148). An audition that fails is exactly the kind of thing
    // an operator reports, and D-141 was reported from this screen.
    let journal = spoonstill_state::Journal::for_project(root);
    let sink: &dyn Diagnostics = &journal;

    resolve(
        &AudioCache::in_project(root),
        &Tools::from_env(),
        &source,
        None,
        &policy,
        // An audition is one line and the window offers no way to stop one,
        // so there is nothing to interrupt — the flag is passed unset rather
        // than the parameter being made optional, because an `Option<&Cancel>`
        // is a second thing every provider then has to remember to check.
        &Cancel::new(),
        sink,
    )
}

/// The cache key of the raw speech for a spoken source, or `None` for a source
/// that is not spoken.
///
/// Exposed so that a caller reasoning about what is already spoken — the
/// pre-flight check of D-094, a diagnostic, a future queue — asks the same
/// function [`resolve`] asks, rather than growing a second copy of the key
/// that drifts from this one on the next change to what a key contains.
#[must_use]
pub fn speech_key(source: &AudioSource) -> Option<u64> {
    match source {
        AudioSource::Tts {
            text,
            provider,
            voice,
            settings,
        } => Some(key_for_speech(
            text,
            &provider.0,
            &voice.0,
            &settings.sorted(),
        )),
        _ => None,
    }
}

/// Which provider this scene will actually have to call, if any (D-094).
///
/// `None` for a recording, for silence, and — the case that makes this worth a
/// function — for a line whose raw speech is already in the cache. A re-render
/// of a project whose lines are all spoken needs no voice service at all, and
/// must not be refused by a check that only looked at whether the scene *has*
/// a script.
///
/// The key is the same one [`resolve`] would compute, from the same function.
/// A pre-flight check that guessed at the key would be a second cache with its
/// own bugs.
#[must_use]
pub fn provider_needed<'a>(cache: &AudioCache, source: &'a AudioSource) -> Option<&'a str> {
    let AudioSource::Tts { provider, .. } = source else {
        return None;
    };
    let key = speech_key(source)?;
    if cache.spoken_path(key).exists() {
        return None;
    }
    Some(&provider.0)
}

/// Resolve one scene's narration.
///
/// `file` is the canonical, contained path import produced for an
/// [`AudioSource::File`] scene (D-054); it is ignored for the other sources.
///
/// # Errors
///
/// [`AudioError`], which the caller attaches a scene id to. Nothing here
/// panics on operator input, and nothing here substitutes a working default
/// for a source it cannot produce.
pub fn resolve(
    cache: &AudioCache,
    tools: &Tools,
    source: &AudioSource,
    file: Option<&Path>,
    policy: &AudioPolicy,
    cancel: &Cancel,
    log: &dyn Diagnostics,
) -> Result<ResolvedAudio, AudioError> {
    let kind = source.kind();

    // The key and the work are decided together, before anything touches the
    // disk: an unresolvable source must fail here rather than after a cache
    // lookup that could never have hit.
    let (key, work) = match source {
        AudioSource::File { .. } => {
            let original = file.ok_or(AudioError::NoResolvedPath)?.to_path_buf();
            (key_for_file(&original)?, Work::Normalize(original))
        }
        AudioSource::Silent { seconds } => {
            let seconds = *seconds;
            if !(seconds.is_finite() && seconds > 0.0 && seconds <= MAX_SCENE_SECONDS) {
                return Err(AudioError::DurationOutOfRange { seconds });
            }
            let samples = samples_for(seconds);
            (key_for_silence(samples), Work::Silence(samples))
        }
        AudioSource::Tts {
            text,
            provider,
            voice,
            settings,
        } => {
            if text.trim().is_empty() {
                return Err(AudioError::Tts(Box::new(TtsError::BadRequest {
                    provider: provider.to_string(),
                    detail: "the line is empty".to_owned(),
                })));
            }
            // Sorted, so that two projects that spell the same settings in a
            // different order share one cache entry rather than paying twice.
            let settings = settings.sorted();
            let speech = key_for_speech(text, &provider.0, &voice.0, &settings);
            (
                // Two keys, deliberately. The words decide what is spoken; the
                // words *and* the normalization decide what is rendered.
                key_for_normalized_speech(speech, &policy.trim),
                Work::Speak {
                    speech,
                    text,
                    provider: &provider.0,
                    voice: &voice.0,
                    settings,
                },
            )
        }
    };

    let path = cache.path_for(kind, key);

    // The common case, and it takes no lock: the artifact is already there.
    // A project re-rendered after one edit answers here for every other scene.
    if let Some(hit) = cached(cache, tools, kind, key, &path, false) {
        return hit;
    }

    // A miss. From here the work is done **once per key** (D-108): the scenes
    // that share this narration queue behind whoever got here first rather
    // than each speaking the same line to the same provider.
    let lock = key_lock(key);
    let _held = lock
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);

    // Asked again, now that this thread is the only writer. Whoever held the
    // lock before us has finished, so this is the hit their work produced —
    // and it is reported as `reused`, which is true: this run did not make it.
    if let Some(hit) = cached(cache, tools, kind, key, &path, true) {
        return hit;
    }

    // Asked once the lock is held and the cache has been looked at twice:
    // everything above this line is a read, and everything below it is a
    // process, a file, or — for speech — a network call the operator pays for
    // (D-014). Checking here rather than at the top of `resolve` is
    // deliberate: a scene whose artifact is already there costs nothing and
    // may as well be counted.
    if cancel.is_requested() {
        return Err(AudioError::Cancelled);
    }

    let made = match work {
        Work::Normalize(original) => {
            // `as_supplied`: the operator's own recording keeps its own ends.
            // Trimming it would be the "we fixed this for you" behaviour
            // plan.md §M2 rules out — their padding is a decision, a
            // provider's is an artifact.
            audio::normalize(tools, &original, &path, &Shape::as_supplied(), log)?
        }
        Work::Silence(samples) => audio::silence(tools, samples, &path, log)?,
        Work::Speak {
            speech,
            text,
            provider,
            voice,
            settings,
        } => {
            let spoken = cache.spoken_path(speech);
            if !spoken.exists() {
                say(
                    cache, tools, speech, text, provider, voice, &settings, cancel, log,
                )?;
            }
            audio::normalize(tools, &spoken, &path, &Shape::spoken(policy.trim), log)?
        }
    };
    // The artifact this run just made, measured on the way out of
    // `spoonstill_media::audio`'s own `finish` — so the next scene that wants
    // it reads that measurement instead of taking one of its own (D-184).
    cache
        .measured
        .remember(kind, key, &made.path, made.duration);
    finish(kind, key, made.path, made.duration, false)
}

/// Put line `speech` in the cache: in one request with its neighbours when the
/// render said what they are and the provider can (D-241), else alone.
#[allow(clippy::too_many_arguments)]
fn say(
    cache: &AudioCache,
    tools: &Tools,
    speech: u64,
    text: &str,
    provider: &str,
    voice: &str,
    settings: &spoonstill_core::project::TtsSettings,
    cancel: &Cancel,
    log: &dyn Diagnostics,
) -> Result<(), AudioError> {
    // The provider is found before anything is written: a project that names
    // one this build does not have must say so, not create a cache directory
    // first (D-002).
    let engine = spoonstill_tts::provider(provider)?;
    std::fs::create_dir_all(cache.directory()).map_err(|source| AudioError::Io {
        path: cache.directory().to_path_buf(),
        source,
    })?;

    let path = |key| cache.spoken_path(key);
    let there = |key| path(key).exists();
    // Held to the end of this function: nobody else asks for the line.
    let _alone = loop {
        let Some(claim) = cache.ahead.claim(speech, &*engine, there, cancel) else {
            // Spoken in some shared request, or the run was stopped.
            return if there(speech) {
                Ok(())
            } else {
                Err(AudioError::Cancelled)
            };
        };
        let lines = claim.shared();
        if lines == 0 {
            break claim;
        }
        let event = match claim.speak(&*engine, path, tools.ffmpeg(), cancel) {
            Ok(said) => Event::info("tts", "spoke lines in one request")
                .with("provider", provider)
                .with("lines", lines.to_string())
                .with("voice", said.voice)
                .with("bytes", said.bytes.to_string())
                .with("attempts", said.attempts.to_string())
                .with("command", said.how),
            Err(_) if cancel.is_requested() => return Err(AudioError::Cancelled),
            Err(error) => Event::info("tts", "lines not spoken in one request")
                .with("provider", provider)
                .with("lines", lines.to_string())
                .with("detail", error.to_string()),
        };
        log.record(&event);
    };

    let request = spoonstill_tts::Request {
        text,
        voice,
        settings: &settings.values,
    };
    let said = engine.speak(&request, &path(speech), cancel)?;
    log.record(
        &Event::info("tts", "spoke one line")
            .with("provider", provider)
            // The voice that spoke, not the one asked for: D-086 already ruled
            // that `default` is not a voice, and the log was the last surface
            // still saying it (D-151).
            .with("voice", said.voice.clone())
            .with("bytes", said.bytes.to_string())
            // How many requests the line took (D-215): the only trace of a
            // service that answered on the fourth try.
            .with("attempts", said.attempts.to_string())
            // The command, not the words: the script is the operator's content
            // and never enters a bundle (D-016).
            .with("command", said.how),
    );
    Ok(())
}

/// What resolving this source will take, once the cache has been asked.
///
/// Borrowed from the [`AudioSource`] rather than cloned: at n=500 the lines are
/// already in memory once and there is no reason for them to be there twice.
enum Work<'a> {
    /// Normalize the operator's own recording (D-021).
    Normalize(PathBuf),
    /// Generate this many samples of silence (D-020).
    Silence(u64),
    /// Say a line, then normalize what came back (D-023).
    Speak {
        /// Key of the raw output, which depends on the words and nothing else.
        speech: u64,
        /// The words.
        text: &'a str,
        /// Which provider says them.
        provider: &'a str,
        /// In which voice.
        voice: &'a str,
        /// The provider's knobs, already in canonical order.
        settings: spoonstill_core::project::TtsSettings,
    },
}

/// One lock per cache key, so identical work is done once (D-108).
///
/// The audio pool runs `audio_jobs` scenes at a time and a project routinely
/// has many scenes resolving to **one** cache entry — the same recording used
/// throughout, or one line repeated. Every one of those workers used to run
/// `path.exists()`, see nothing, and do the whole job: at `--audio-jobs 8`,
/// sixteen scenes sharing one line called the provider **eight times** for one
/// artifact. That is eight times the network today and, once a metered
/// provider lands (D-014), eight times the money.
///
/// In-process is the right scope. An [`AudioCache`] lives under one project's
/// `.spoonstill/` and two renders of one project are already refused by
/// `render.lock`, so the only writers that can collide are threads of this
/// process.
fn key_lock(key: u64) -> Arc<Mutex<()>> {
    static LOCKS: OnceLock<Mutex<HashMap<u64, Arc<Mutex<()>>>>> = OnceLock::new();
    let locks = LOCKS.get_or_init(|| Mutex::new(HashMap::new()));

    // Poisoning is recovered from rather than propagated: the guarded value is
    // `()`. There is no in-memory invariant a panicking worker could have left
    // broken — the disk is re-checked under the lock by whoever gets it next.
    let mut map = locks
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);

    // Bounded: entries nobody is holding are dropped once the map is large
    // enough to be worth sweeping. At n=500 this never fires; over a long
    // desktop session across many projects it keeps the map the size of the
    // work actually in flight.
    if map.len() > 1024 {
        map.retain(|_, held| Arc::strong_count(held) > 1);
    }

    Arc::clone(map.entry(key).or_insert_with(|| Arc::new(Mutex::new(()))))
}

/// What this run has already measured, so it measures each artifact once
/// (D-184).
///
/// **A fully cached 500-scene render spawned 1,501 `ffprobe` processes** — 500
/// images, 500 segments, the film, and **500 probes of one silence file**,
/// because many scenes resolving to one artifact is the ordinary case here
/// (D-108's own observation, one layer along). At ~15 ms each that is ~22 s of
/// `ffprobe` CPU behind a 4.7 s wall clock: a warm re-render is, to within
/// noise, nothing but process spawns.
///
/// ## What it is not
///
/// **Not a trust cache.** It lives on one [`AudioCache`], which is built once
/// per render, so it remembers nothing across runs and nothing across
/// projects. Every artifact is still measured — once — by the same
/// [`audio::measure`] that re-asserts the normalization profile, so a
/// truncated or hand-corrupted entry is still caught. D-110 records exactly
/// what reusing something on weaker evidence than a fresh check costs, and
/// this reuses the evidence of a check made seconds ago in this process, by
/// this process, on a file only this process may write: two renders of one
/// project are refused by `render.lock` (D-113).
///
/// ## Keyed on the kind as well as the key
///
/// [`key_lock`] keys on the `u64` alone and is right to: a collision there
/// costs two unrelated artifacts a needless queue and nothing else. A
/// collision **here** would hand one scene another's path and duration, so
/// the kind goes in the key — the same pair that names the file on disk.
///
/// ## Single-flight, the shape D-108 and D-173 already use
///
/// Two locks, and the order between them is the design: the **map** lock is
/// held only long enough to claim a cell, and the **cell** lock is held across
/// the probe. Two workers wanting one artifact queue behind each other and
/// share the one answer; two wanting different artifacts never meet, which is
/// what keeps D-108's promise that the fast path does not serialize the run.
/// One artifact's measurement: where it is, and how long it turned out to be.
type Measurement = (PathBuf, f64);

/// The cell one artifact's answer lives in — empty until somebody measures it.
type Cell = Arc<Mutex<Option<Measurement>>>;

#[derive(Debug, Default)]
struct Measured {
    entries: Mutex<HashMap<(&'static str, u64), Cell>>,
}

impl Measured {
    /// The cell one artifact's answer lives in, making it if nobody has.
    fn cell_for(&self, kind: &'static str, key: u64) -> Cell {
        let mut map = self
            .entries
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        Arc::clone(map.entry((kind, key)).or_default())
    }

    /// This artifact's measurement, taking one if nobody has yet.
    ///
    /// `measure` is a parameter rather than a call so a test can **count**
    /// them (D-144's shape, D-173's precedent): what this type exists for is
    /// how many times `ffprobe` is spawned, and nothing observable from
    /// outside can show that.
    ///
    /// A measurement that came back `None` is not remembered. That covers two
    /// cases and both want the same answer — the artifact is not there yet,
    /// and the artifact is there and unusable. Neither is a fact about this
    /// run that will still be true in a second; the same judgement `evict`
    /// makes at the call site.
    fn once(
        &self,
        kind: &'static str,
        key: u64,
        measure: impl FnOnce() -> Option<Measurement>,
    ) -> Option<Measurement> {
        let cell = self.cell_for(kind, key);
        let mut answer = cell
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(known) = answer.as_ref() {
            return Some(known.clone());
        }
        let taken = measure()?;
        *answer = Some(taken.clone());
        Some(taken)
    }

    /// Remember what an artifact measured, wherever the measurement came from.
    ///
    /// The producer's own measurement counts: `spoonstill_media::audio`'s
    /// `finish` probes the temporary before renaming it, so the number a miss
    /// hands back is a measurement of the same bytes a reader would probe —
    /// not a computed length. Without this the scene that *made* the artifact
    /// would leave the next one to probe it anyway.
    fn remember(&self, kind: &'static str, key: u64, path: &Path, duration: f64) {
        self.once(kind, key, || Some((path.to_path_buf(), duration)));
    }
}

/// The cache entry for `key`, if there is a usable one.
///
/// A hit is measured, not assumed. `measure` re-asserts the normalization
/// profile too, so an artifact from an older profile — or a truncated one — is
/// reported as a miss rather than believed.
///
/// `evict` is false for the unlocked look and true for the one under the key's
/// lock, and the difference matters: an unmeasurable file may be one another
/// worker is in the middle of writing, and deleting it there would be this
/// function causing the corruption it exists to detect. Under the lock nobody
/// else is writing, so a bad entry is genuinely bad and is removed.
///
/// Measured **once per artifact per run** (D-184), under that artifact's own
/// cell lock, so the five hundredth scene sharing one narration reads the
/// answer the first one got instead of spawning the five hundredth `ffprobe`.
/// A measurement that *fails* is deliberately not remembered: the file may be
/// one another worker is mid-write, which is the same judgement `evict` is
/// making one line below.
fn cached(
    cache: &AudioCache,
    tools: &Tools,
    kind: &'static str,
    key: u64,
    path: &Path,
    evict: bool,
) -> Option<Result<ResolvedAudio, AudioError>> {
    let (found, duration) = cache.measured.once(kind, key, || {
        if !path.exists() {
            return None;
        }
        match audio::measure(tools, path) {
            Ok(measured) => Some((measured.path, measured.duration)),
            Err(_) => {
                if evict {
                    // The operator does not need to know that a cache entry
                    // was bad, only that their scene rendered.
                    let _ = std::fs::remove_file(path);
                }
                None
            }
        }
    })?;
    Some(finish(kind, key, found, duration, true))
}

fn finish(
    kind: &'static str,
    key: u64,
    path: PathBuf,
    duration: f64,
    reused: bool,
) -> Result<ResolvedAudio, AudioError> {
    if !(duration.is_finite() && duration > 0.0 && duration <= MAX_SCENE_SECONDS) {
        return Err(AudioError::DurationOutOfRange { seconds: duration });
    }
    Ok(ResolvedAudio {
        path,
        key,
        duration,
        reused,
        kind,
    })
}

/// Samples for a declared duration, rounded to the nearest one.
///
/// Rounding rather than truncating: 3.0 s at 48 kHz is 144000 samples exactly,
/// and floating point is entitled to hand back 143999.99999999997.
#[must_use]
pub fn samples_for(seconds: f64) -> u64 {
    (seconds * f64::from(SAMPLE_RATE)).round().max(0.0) as u64
}

/// `hash(file bytes, normalization profile)` (D-043).
fn key_for_file(path: &Path) -> Result<u64, AudioError> {
    let mut file = std::fs::File::open(path).map_err(|source| AudioError::Io {
        path: path.to_path_buf(),
        source,
    })?;

    // Streamed rather than read whole: a narration can be hundreds of
    // megabytes, and eight workers reading eight of them into memory to
    // compute a 64-bit number is not a trade worth making.
    let mut hash = Fnv1a::new();
    let mut buffer = vec![0_u8; HASH_CHUNK];
    loop {
        let read = file.read(&mut buffer).map_err(|source| AudioError::Io {
            path: path.to_path_buf(),
            source,
        })?;
        if read == 0 {
            break;
        }
        hash.write(&buffer[..read]);
    }

    // The profile is mixed in with a separator, so that two files whose bytes
    // differ only where the profile string sits cannot collide.
    Ok(fnv1a_fields(&[
        &hash.finish().to_be_bytes(),
        NORMALIZED_PROFILE.as_bytes(),
    ]))
}

/// `hash("silent", samples, profile)` (D-043).
fn key_for_silence(samples: u64) -> u64 {
    fnv1a_fields(&[
        b"silent",
        &samples.to_be_bytes(),
        NORMALIZED_PROFILE.as_bytes(),
    ])
}

/// `hash(text, provider, voice, settings, profile)` (D-043).
///
/// Every field that changes the audio is in it and nothing else is — no path,
/// no scene id, no project name. Two scenes with the same line in the same
/// voice are one cache entry, in one project or in twenty.
///
/// The fields are length-prefixed rather than concatenated: without that,
/// `voice="ab", text="c"` and `voice="a", text="bc"` would hash alike, and the
/// second render would quietly reuse the first one's audio.
fn key_for_speech(
    text: &str,
    provider: &str,
    voice: &str,
    settings: &spoonstill_core::project::TtsSettings,
) -> u64 {
    let mut hash = Fnv1a::new();
    let mut field = |bytes: &[u8]| {
        hash.write(&(bytes.len() as u64).to_be_bytes());
        hash.write(bytes);
    };
    field(b"tts");
    field(text.as_bytes());
    field(provider.as_bytes());
    field(voice.as_bytes());
    for (name, value) in &settings.values {
        field(name.as_bytes());
        field(value.as_bytes());
    }
    // A provider that has learnt to read this line better says so, and only
    // then does its key move (D-236): every other line keeps its audio.
    if let Some(reading) = spoonstill_tts::reading_of(provider, text) {
        field(b"reading");
        field(reading.as_bytes());
    }
    hash.finish()
}

/// The normalized artifact's key: the speech, plus everything done to it after.
///
/// Separate from [`key_for_speech`] so that a change to the normalization —
/// the profile, the loudness target, the trim — misses this cache and hits the
/// other one. That is the property the raw file exists for.
fn key_for_normalized_speech(speech: u64, trim: &Trim) -> u64 {
    fnv1a_fields(&[
        b"tts-normalized",
        &speech.to_be_bytes(),
        &trim.head_seconds.to_bits().to_be_bytes(),
        &trim.tail_seconds.to_bits().to_be_bytes(),
        NORMALIZED_PROFILE.as_bytes(),
    ])
}

#[cfg(test)]
mod tests {
    use super::*;
    use spoonstill_core::project::{ProviderId, TtsSettings, VoiceId};

    fn tools() -> Tools {
        // Never executed by these tests: every one of them stops before a
        // process would be spawned.
        Tools::at("/nonexistent/ffmpeg", "/nonexistent/ffprobe")
    }

    fn cache() -> AudioCache {
        AudioCache::in_project(Path::new("/projects/demo"))
    }

    /// D-013: the cache is machine state, so it sits under the state dir and
    /// never beside the operator's files.
    #[test]
    fn the_cache_lives_under_the_state_directory() {
        let cache = cache();
        assert!(cache.directory().starts_with("/projects/demo/.spoonstill"));
        assert!(
            cache
                .path_for("file", 0x1234_5678_9abc_def0)
                .ends_with("file-123456789abcdef0.wav")
        );
    }

    /// D-188. The cache path is spelled the way the platform spells a path.
    ///
    /// Three assertions, and they do not all bite on the same machine, which
    /// is worth stating rather than leaving for the next reader to work out
    /// (D-179's rule):
    ///
    /// - the **constant** may not carry a separator of its own. This is the
    ///   one that fails everywhere, and it is the one that stops the defect
    ///   coming back as `["cache/audio"]`.
    /// - the **components** are the four they should be. Vacuous on unix,
    ///   where `/` already is the separator and `join("cache/audio")` splits
    ///   into the same two components.
    /// - the **printed** form carries no separator but this platform's. This
    ///   is the assertion that actually failed: on Windows the old spelling
    ///   displayed as `…\.spoonstill\cache/audio`, and that string is what
    ///   went into `runs.csv`, the project log and the diagnostics bundle.
    ///   Trivially true on unix.
    ///
    /// What is **not** asserted, because it is not true: that anything moved.
    /// Win32 accepts either separator, so both spellings open the same
    /// directory and every narration already cached is still found.
    #[test]
    fn the_audio_cache_path_is_spelled_the_way_this_platform_spells_one() {
        assert!(
            AUDIO_CACHE_DIR
                .iter()
                .all(|part| !part.contains('/') && !part.contains('\\')),
            "a path component may not carry a separator: {AUDIO_CACHE_DIR:?}"
        );

        let cache = AudioCache::in_project(Path::new("root"));
        let parts: Vec<String> = cache
            .directory()
            .components()
            .map(|part| part.as_os_str().to_string_lossy().into_owned())
            .collect();
        assert_eq!(parts, vec!["root", STATE_DIR, "cache", "audio"]);

        let shown = cache.directory().display().to_string();
        let foreign = if std::path::MAIN_SEPARATOR == '/' {
            '\\'
        } else {
            '/'
        };
        assert!(
            !shown.contains(foreign),
            "the cache path prints as {shown:?}, which mixes separators — that \
             string is what reaches runs.csv and the diagnostics bundle"
        );
    }

    /// The artifact name is what reaches the concat list eventually, and that
    /// list is a text format (D-052). Content-addressed names are ASCII by
    /// construction; assert it, because the alternative is discovered at
    /// render time on somebody's Unicode filename.
    #[test]
    fn cache_names_are_ascii_whatever_the_source_was_called() {
        let name = cache()
            .path_for("file", u64::MAX)
            .file_name()
            .unwrap()
            .to_string_lossy()
            .into_owned();
        assert!(name.is_ascii(), "{name}");
        assert_eq!(name, "file-ffffffffffffffff.wav");
    }

    /// D-147, the whole of it in one test: every name this cache writes for a
    /// **derived** artifact is sweepable, and the **spoken** one never is.
    ///
    /// The kinds are read off real `AudioSource` values rather than typed in,
    /// so a fourth source added tomorrow either passes this or fails it — it
    /// cannot quietly become unsweepable.
    #[test]
    fn every_derived_name_is_sweepable_and_the_spoken_one_is_not() {
        let cache = cache();
        let sources = [
            spoken("a line", "edge", "en-US-AvaNeural"),
            AudioSource::File {
                original_path: PathBuf::from("001.wav"),
            },
            AudioSource::Silent { seconds: 3.0 },
        ];
        for source in &sources {
            let name = cache
                .path_for(source.kind(), 0x1234_5678_9abc_def0)
                .file_name()
                .unwrap()
                .to_string_lossy()
                .into_owned();
            assert!(
                AudioCache::is_derived_name(&name),
                "{name} is derived and the sweep cannot see it"
            );
        }

        let spoken_name = cache
            .spoken_path(0x1234_5678_9abc_def0)
            .file_name()
            .unwrap()
            .to_string_lossy()
            .into_owned();
        assert!(
            !AudioCache::is_derived_name(&spoken_name),
            "{spoken_name} cost a network call and would have been swept"
        );
    }

    /// A cache is not a licence to delete a stranger's file (D-109's rule,
    /// applied to the other cache). Nothing here is a name this code writes.
    #[test]
    fn nothing_the_cache_did_not_write_is_sweepable() {
        for name in [
            "holiday.wav",
            "spoken-123456789abcdef0.wav",
            "spoken-123456789abcdef0.spoken",
            "file-123456789abcdef.wav",
            "file-123456789abcdef01.wav",
            "file-123456789abcdefg.wav",
            "file-123456789abcdef0.mp3",
            "FILE-123456789abcdef0.wav",
            "-123456789abcdef0.wav",
            "file123456789abcdef0.wav",
            ".file-123456789abcdef0.partial-99-0.wav",
            "notes.txt",
            "",
        ] {
            assert!(
                !AudioCache::is_derived_name(name),
                "{name:?} is not ours and the sweep would have taken it"
            );
        }
    }

    /// D-232. What a killed render leaves is swept on the next one, and
    /// nothing else is: the names are the ones the providers really write,
    /// made by the same functions, so a rename on either side fails here.
    #[test]
    fn a_killed_renders_temporaries_are_swept_and_nothing_else_is() {
        let dir =
            std::env::temp_dir().join(format!("spoonstill-sweep-abandoned-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("a folder");
        let cache = AudioCache {
            directory: dir.clone(),
            measured: Arc::default(),
            ahead: Arc::default(),
        };
        let spoken = cache.spoken_path(0x0123_4567_89ab_cdef);
        let name = |path: &Path| path.file_name().unwrap().to_string_lossy().into_owned();
        let partial = spoonstill_media::atomic::partial_path;
        // Written by another process: the pid in a partial is this one's, so
        // it is rewritten to one that is not.
        let elsewhere = |n: String| n.replace(&format!("-{}-", std::process::id()), "-1-");

        let abandoned = [
            elsewhere(name(&partial(&spoken))),
            elsewhere(name(&partial(&spoken.with_extension("txt")))),
            elsewhere(name(&partial(&spoken.with_extension("srt")))),
            elsewhere(name(&partial(&spoken.with_extension("part0.mp3")))),
            "spoken-0123456789abcdef.text-1-2".to_owned(),
            "spoken-0123456789abcdef.spoken.partial".to_owned(),
            "tts-0123456789abcdef.align-1-2.txt".to_owned(),
            "tts-0123456789abcdef.align-1-2.tsv".to_owned(),
        ];
        let kept = [
            // The narration itself, and what is derived from it.
            name(&spoken),
            name(&cache.path_for("tts", 0x0123_4567_89ab_cdef)),
            // Ours, but this process is still writing it.
            name(&partial(&spoken)),
            // Strangers and near misses.
            "notes.txt".to_owned(),
            ".spoken-0123456789abcdef.spoken.partial-backup".to_owned(),
            ".spoken-0123456789abcdeg.spoken.partial-1-2.spoken".to_owned(),
            ".holiday.wav.partial-1-2.wav".to_owned(),
            "spoken-0123456789abcdef.text-1".to_owned(),
            "spoken-0123456789abcdef.text-x-2".to_owned(),
            "tts-0123456789abcdef.align-1-2.wav".to_owned(),
            "tts-0123456789abcdef.align-1-2.txt.bak".to_owned(),
        ];
        for file in abandoned.iter().chain(&kept) {
            std::fs::write(dir.join(file), b"12345").expect("written");
        }

        // A minute has not passed: everything stays.
        let now = std::time::SystemTime::now();
        assert_eq!(
            sweep_abandoned_settled_before(&dir, now, std::process::id()),
            0
        );
        // Two minutes on, exactly the abandoned ones go.
        let later = now + std::time::Duration::from_secs(120);
        let freed = sweep_abandoned_settled_before(&dir, later, std::process::id());
        assert_eq!(freed, 5 * abandoned.len() as u64);
        let mut left: Vec<String> = std::fs::read_dir(&dir)
            .expect("listed")
            .map(|e| e.expect("entry").file_name().to_string_lossy().into_owned())
            .collect();
        left.sort();
        let mut expected = kept.to_vec();
        expected.sort();
        assert_eq!(left, expected);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The name rules on their own, including the ones a folder on Windows or
    /// macOS cannot hold side by side with their twin (a name differing only
    /// in case is the same file there).
    #[test]
    fn only_the_exact_temporary_shapes_count_as_abandoned() {
        assert_eq!(
            abandoned_temporary(".spoken-0123456789abcdef.spoken.partial-42-7.spoken"),
            Some(Some(42))
        );
        assert_eq!(
            abandoned_temporary("spoken-0123456789abcdef.spoken.partial"),
            Some(None)
        );
        assert_eq!(
            abandoned_temporary("tts-0123456789abcdef.align-9-1.tsv"),
            Some(Some(9))
        );
        for name in [
            "TTS-0123456789abcdef.align-1-2.txt",
            "spoken-0123456789ABCDEF.text-1-2x",
            "spoken-0123456789abcdef.spoken",
            "tts-0123456789abcdef.wav",
            ".spoken-0123456789abcdef.spoken.partial-1-.spoken",
            ".spoken-0123456789abcdef",
            "spoken-0123456789abcdef",
            "",
        ] {
            assert_eq!(abandoned_temporary(name), None, "{name:?}");
        }
    }

    fn spoken(text: &str, provider: &str, voice: &str) -> AudioSource {
        AudioSource::Tts {
            text: text.to_owned(),
            provider: ProviderId(provider.to_owned()),
            voice: VoiceId(voice.to_owned()),
            settings: TtsSettings::default(),
        }
    }

    /// D-020, made visible: TTS is not silently swapped for silence. A scene
    /// whose provider this build does not have must fail loudly, name the
    /// reason, and say what does exist.
    #[test]
    fn a_line_no_provider_can_speak_is_refused_by_name_rather_than_muted() {
        let error = resolve(
            &cache(),
            &tools(),
            &spoken("A line over the opening still.", "elevenlabs", "default"),
            None,
            &AudioPolicy::default(),
            &Cancel::new(),
            &spoonstill_core::diagnostics::Noop,
        )
        .expect_err("elevenlabs is not built yet");

        assert!(matches!(error, AudioError::Tts(_)), "{error}");
        let message = error.to_string();
        assert!(message.contains("elevenlabs"), "{message}");
        assert!(
            message.contains("edge"),
            "it names what does exist: {message}"
        );
    }

    /// An empty line stops here rather than becoming a zero-length artifact
    /// that the concat would then join without complaint (D-041's shape).
    #[test]
    fn an_empty_line_is_refused_before_any_provider_is_asked() {
        let error = resolve(
            &cache(),
            &tools(),
            &spoken("   \n  ", "edge", "en-US-AvaNeural"),
            None,
            &AudioPolicy::default(),
            &Cancel::new(),
            &spoonstill_core::diagnostics::Noop,
        )
        .expect_err("an empty line");
        assert!(error.to_string().contains("empty"), "{error}");
    }

    /// D-043: the key is the content and nothing else. These are the four
    /// changes that must move it, and the two that must not.
    #[test]
    fn the_tts_key_moves_with_everything_that_changes_the_audio() {
        let settings = TtsSettings::default();
        let base = key_for_speech("the words", "edge", "en-US-AvaNeural", &settings);

        for (what, key) in [
            (
                "text",
                key_for_speech("other words", "edge", "en-US-AvaNeural", &settings),
            ),
            (
                "provider",
                key_for_speech("the words", "other", "en-US-AvaNeural", &settings),
            ),
            (
                "voice",
                key_for_speech("the words", "edge", "en-GB-RyanNeural", &settings),
            ),
            (
                "settings",
                key_for_speech(
                    "the words",
                    "edge",
                    "en-US-AvaNeural",
                    &TtsSettings {
                        values: vec![("rate".to_owned(), "+10%".to_owned())],
                    },
                ),
            ),
        ] {
            assert_ne!(base, key, "changing the {what} must change the key");
        }

        // The same line asked for twice is one entry, whatever project it is
        // in — there is no path in the key.
        assert_eq!(
            base,
            key_for_speech("the words", "edge", "en-US-AvaNeural", &settings)
        );
    }

    /// D-236: a line an offline voice now reads better is spoken again, and
    /// nothing else is — not another line of the same film, and never a line
    /// spoken over the network, where asking twice is the operator's allowance.
    #[test]
    fn a_better_reading_moves_only_the_lines_it_changes() {
        // What the key was before a reading was in it, field for field.
        let before = |text: &str, provider: &str, voice: &str| {
            let mut hash = Fnv1a::new();
            for field in ["tts", text, provider, voice] {
                hash.write(&(field.len() as u64).to_be_bytes());
                hash.write(field.as_bytes());
            }
            hash.finish()
        };
        let settings = TtsSettings { values: Vec::new() };
        let key = |text: &str, provider: &str, voice: &str| {
            key_for_speech(text, provider, voice, &settings)
        };
        let hindi = "वो आया। [शक्ति: 80/100]";
        assert_ne!(
            key(hindi, "kokoro", "Meera"),
            before(hindi, "kokoro", "Meera")
        );
        for (text, provider, voice) in [
            ("He came in.", "kokoro", "Atlas"),
            (hindi, "edge", "hi-IN-SwaraNeural"),
            ("\"...\" He sighed.", "edge", "en-US-AvaNeural"),
        ] {
            assert_eq!(
                key(text, provider, voice),
                before(text, provider, voice),
                "{text}"
            );
        }
    }

    /// Fields are length-prefixed, so a boundary cannot be moved without
    /// changing the key. Without this, `voice="ab", text="c"` and
    /// `voice="a", text="bc"` would silently share one artifact.
    #[test]
    fn the_tts_key_cannot_be_confused_by_moving_a_field_boundary() {
        let settings = TtsSettings::default();
        assert_ne!(
            key_for_speech("c", "edge", "ab", &settings),
            key_for_speech("bc", "edge", "a", &settings)
        );
    }

    /// A declared duration that cannot be rendered is refused before FFmpeg is
    /// asked to generate an hour of silence from a typo.
    #[test]
    fn an_impossible_silent_duration_is_refused_before_spawning() {
        for seconds in [0.0, -3.0, f64::NAN, MAX_SCENE_SECONDS + 1.0] {
            let error = resolve(
                &cache(),
                &tools(),
                &AudioSource::Silent { seconds },
                None,
                &AudioPolicy::default(),
                &Cancel::new(),
                &spoonstill_core::diagnostics::Noop,
            )
            .expect_err("refused");
            assert!(
                matches!(error, AudioError::DurationOutOfRange { .. }),
                "{seconds} gave {error}"
            );
        }
    }

    /// D-052: a `File` scene with no resolved path is our bug, and it says so
    /// rather than reaching FFmpeg as an empty argument.
    #[test]
    fn a_supplied_scene_with_no_resolved_path_is_a_named_bug() {
        let source = AudioSource::File {
            original_path: PathBuf::from("002.wav"),
        };
        let error = resolve(
            &cache(),
            &tools(),
            &source,
            None,
            &AudioPolicy::default(),
            &Cancel::new(),
            &spoonstill_core::diagnostics::Noop,
        )
        .expect_err("no path");
        assert!(matches!(error, AudioError::NoResolvedPath), "{error}");
    }

    /// The arithmetic D-021 depends on: a declared duration becomes an exact
    /// sample count, not a rounded decimal.
    #[test]
    fn a_declared_duration_becomes_an_exact_sample_count() {
        assert_eq!(samples_for(3.0), 144_000);
        assert_eq!(samples_for(4.5), 216_000);
        assert_eq!(samples_for(0.0), 0);
        // The floating-point case this rounds for.
        assert_eq!(samples_for(0.1 + 0.2), samples_for(0.3));
    }

    /// D-043: the key changes when the normalization profile changes, so a
    /// profile bump misses the cache rather than reusing artifacts made under
    /// the old one.
    #[test]
    fn the_key_covers_the_profile_and_the_content() {
        let three = key_for_silence(samples_for(3.0));
        let four = key_for_silence(samples_for(4.0));
        assert_ne!(three, four, "different lengths must be different entries");
        assert_eq!(three, key_for_silence(samples_for(3.0)), "and stable");

        // The profile really is inside the key: recomputing with a different
        // one must not land on the same file.
        let with_other_profile = fnv1a_fields(&[
            b"silent",
            &samples_for(3.0).to_be_bytes(),
            b"pcm_s24le/96000/2/v2",
        ]);
        assert_ne!(three, with_other_profile);
    }

    /// D-043's headline: the key is the content, not the path. Two identical
    /// recordings under different names share one cache entry, and moving a
    /// file does not invalidate it.
    #[test]
    fn identical_recordings_at_different_paths_share_one_entry() {
        let dir = std::env::temp_dir().join(format!("spoonstill-audio-key-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (a, b, c) = (dir.join("a.wav"), dir.join("b.wav"), dir.join("c.wav"));
        std::fs::write(&a, b"RIFF....the same bytes").unwrap();
        std::fs::write(&b, b"RIFF....the same bytes").unwrap();
        std::fs::write(&c, b"RIFF....other bytes...").unwrap();

        assert_eq!(key_for_file(&a).unwrap(), key_for_file(&b).unwrap());
        assert_ne!(key_for_file(&a).unwrap(), key_for_file(&c).unwrap());

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A file bigger than one hash chunk must hash the same as the same bytes
    /// hashed at once — the boundary this streaming loop could get wrong.
    #[test]
    fn hashing_is_independent_of_the_chunk_boundary() {
        let dir = std::env::temp_dir().join(format!("spoonstill-audio-big-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("big.wav");
        let bytes: Vec<u8> = (0..=255u8).cycle().take(HASH_CHUNK * 2 + 137).collect();
        std::fs::write(&path, &bytes).unwrap();

        let expected = fnv1a_fields(&[
            &spoonstill_core::hash::fnv1a(&bytes).to_be_bytes(),
            NORMALIZED_PROFILE.as_bytes(),
        ]);
        assert_eq!(key_for_file(&path).unwrap(), expected);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_missing_source_file_names_itself() {
        let error = key_for_file(Path::new("/nonexistent/scene-42.wav")).unwrap_err();
        assert!(error.to_string().contains("scene-42.wav"), "{error}");
    }

    /// The message identifies a row without printing an essay into a terminal.
    /// The shortening itself now belongs to `spoonstill_tts::opening`, which
    /// tests it; this asserts that the *scene error* still uses it.
    #[test]
    fn a_long_line_is_shortened_in_the_error() {
        let long = "word ".repeat(40);
        let error = resolve(
            &cache(),
            &tools(),
            &spoken(&long, "nosuchprovider", "default"),
            None,
            &AudioPolicy::default(),
            &Cancel::new(),
            &spoonstill_core::diagnostics::Noop,
        )
        .expect_err("no such provider");
        assert!(error.to_string().len() < long.len(), "{error}");
    }

    /// D-108. The primitive itself: one lock per key, shared between threads.
    ///
    /// The gate proves the wiring end to end; this proves the thing the wiring
    /// depends on, and it is the part that would break silently if the map
    /// ever handed out a fresh lock per call.
    #[test]
    fn one_key_is_one_lock_and_two_keys_are_two() {
        let a = key_lock(0xfeed_face);
        let b = key_lock(0xfeed_face);
        let c = key_lock(0xdead_beef);

        assert!(
            Arc::ptr_eq(&a, &b),
            "the same key handed out two different locks, so two workers \
             holding 'the' lock would both be inside the critical section"
        );
        assert!(
            !Arc::ptr_eq(&a, &c),
            "two keys share one lock — unrelated narrations would serialize"
        );
    }

    /// The behaviour the provider bill depends on: N threads racing for one
    /// key run the work once. Deliberately a bare counter rather than real
    /// audio, so it runs offline and cannot be slow enough to pass by luck.
    #[test]
    fn racing_threads_do_the_work_for_one_key_once() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        let done = AtomicUsize::new(0);
        let ran = AtomicUsize::new(0);
        let key = 0x0051_971e_f117_u64;

        std::thread::scope(|scope| {
            for _ in 0..16 {
                scope.spawn(|| {
                    // The shape of `resolve`: look, and if there is nothing,
                    // take the key's lock and look again before working.
                    if done.load(Ordering::SeqCst) == 0 {
                        let lock = key_lock(key);
                        let _held = lock
                            .lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner);
                        if done.load(Ordering::SeqCst) == 0 {
                            ran.fetch_add(1, Ordering::SeqCst);
                            done.store(1, Ordering::SeqCst);
                        }
                    }
                });
            }
        });

        assert_eq!(
            ran.load(Ordering::SeqCst),
            1,
            "sixteen workers did one job {} times",
            ran.load(Ordering::SeqCst)
        );
    }

    // --- D-184: one measurement per artifact per run ----------------------

    use std::sync::atomic::{AtomicUsize, Ordering};

    /// D-184. Five hundred scenes sharing one narration measure it once.
    ///
    /// The number the memo exists for is **how many `ffprobe` processes a
    /// warm render spawns**, and that is invisible from outside — which is
    /// why the measurement is a parameter here (D-173's shape). Measured end
    /// to end on the 500-scene fixture: **1,501 spawns before, 1,002 after**,
    /// the five hundred probes of one silence file collapsing to one.
    ///
    /// Without the memo this counts 500.
    #[test]
    fn one_artifact_is_measured_once_however_many_scenes_want_it() {
        let measured = Measured::default();
        let taken = AtomicUsize::new(0);

        let answers: Vec<_> = (0..500)
            .map(|_| {
                measured
                    .once("silent", 0x51_1e_11_ce, || {
                        taken.fetch_add(1, Ordering::SeqCst);
                        Some((PathBuf::from("/cache/silent-511e11ce.wav"), 2.0))
                    })
                    .expect("the artifact measures")
            })
            .collect();

        assert_eq!(
            taken.load(Ordering::SeqCst),
            1,
            "five hundred scenes sharing one narration took that many measurements"
        );
        assert!(
            answers
                .iter()
                .all(|a| *a == (PathBuf::from("/cache/silent-511e11ce.wav"), 2.0)),
            "the scenes that read the memo did not all get the same answer"
        );
    }

    /// A measurement that could not be taken is not a fact about the run.
    ///
    /// Two cases, one answer: the artifact is not written yet, and the
    /// artifact is there and unusable. Remembering either would make the
    /// first scene to look decide for every scene after it — and the second
    /// case is the one `cached`'s `evict` exists to repair, which it cannot
    /// do if the failure is cached.
    #[test]
    fn a_measurement_that_failed_is_not_remembered() {
        let measured = Measured::default();
        let attempts = AtomicUsize::new(0);
        let take = || {
            let n = attempts.fetch_add(1, Ordering::SeqCst);
            (n > 0).then(|| (PathBuf::from("/cache/file-1.wav"), 1.5))
        };

        assert_eq!(measured.once("file", 1, take), None, "nothing there yet");
        assert_eq!(
            measured.once("file", 1, take),
            Some((PathBuf::from("/cache/file-1.wav"), 1.5)),
            "the second scene was given the first one's failure"
        );
        assert_eq!(attempts.load(Ordering::SeqCst), 2);
    }

    /// The kind is part of the key, and it has to be.
    ///
    /// `key_lock` keys on the `u64` alone and is right to: a collision there
    /// costs two unrelated artifacts a needless queue. A collision **here**
    /// would hand one scene another scene's path and duration, which is a
    /// film of the wrong length reported as correct.
    #[test]
    fn two_kinds_sharing_a_key_are_two_artifacts() {
        let measured = Measured::default();
        let silent = measured
            .once("silent", 7, || {
                Some((PathBuf::from("/cache/silent-7.wav"), 2.0))
            })
            .unwrap();
        let spoken = measured
            .once("tts", 7, || Some((PathBuf::from("/cache/tts-7.wav"), 9.5)))
            .unwrap();

        assert_eq!(silent.1, 2.0);
        assert_eq!(
            spoken.1, 9.5,
            "the second kind was given the first one's duration"
        );
    }

    /// Two artifacts do not queue behind each other, and this fails as a
    /// deadline rather than hanging (D-149).
    ///
    /// The map lock is held only long enough to claim a cell; the cell lock is
    /// held across the measurement. Holding the **map** lock across the
    /// measurement instead would serialize every artifact in the project
    /// behind whichever one is being probed — which is D-108's own complaint,
    /// and it is what this arrangement exists to avoid. With that mutation
    /// the two measurements below can never both be in flight and this fails
    /// on its deadline.
    #[test]
    fn two_artifacts_are_measured_at_the_same_time() {
        use std::sync::Condvar;
        use std::time::Duration;

        let measured = Measured::default();
        // Neither closure returns until both have started, so "at the same
        // time" is a fact rather than a race — and it is a **deadline**, not
        // a `Barrier`: under the mutation this is written against the two
        // measurements can never both be in flight, and a bare barrier would
        // hang the whole test run instead of saying why (D-149).
        let gate = (Mutex::new(0_usize), Condvar::new());
        let deadline = Duration::from_secs(10);

        std::thread::scope(|scope| {
            let handles: Vec<_> = [("silent", 1_u64), ("file", 2_u64)]
                .into_iter()
                .map(|(kind, key)| {
                    let (measured, gate) = (&measured, &gate);
                    scope.spawn(move || {
                        measured.once(kind, key, || {
                            let (lock, arrived) = gate;
                            let mut here = lock
                                .lock()
                                .unwrap_or_else(std::sync::PoisonError::into_inner);
                            *here += 1;
                            arrived.notify_all();
                            let (here, timed_out) = arrived
                                .wait_timeout_while(here, deadline, |here| *here < 2)
                                .unwrap_or_else(std::sync::PoisonError::into_inner);
                            assert!(
                                !timed_out.timed_out(),
                                "only {here} of 2 measurements were ever in flight at once — \
                                 the map lock is being held across the measurement, so every \
                                 artifact in the project queues behind whichever one is being \
                                 probed"
                            );
                            Some((PathBuf::from(format!("/cache/{kind}-{key}.wav")), 1.0))
                        })
                    })
                })
                .collect();
            for handle in handles {
                assert!(handle.join().expect("the worker finished").is_some());
            }
        });
    }

    /// D-238. Stopping a run is not a narration going wrong, whichever layer
    /// noticed the stop, and a narration that did go wrong is not a stop.
    #[test]
    fn a_stop_is_told_from_a_failure_at_every_layer() {
        let provider = || "kokoro".to_owned();
        for stop in [
            AudioError::Cancelled,
            TtsError::Cancelled {
                provider: provider(),
            }
            .into(),
            MediaError::Cancelled {
                command: "ffmpeg".to_owned(),
            }
            .into(),
        ] {
            assert!(stop.was_stopped(), "{stop}");
        }
        for failure in [
            AudioError::NoResolvedPath,
            TtsError::BadRequest {
                provider: provider(),
                detail: "no words".to_owned(),
            }
            .into(),
        ] {
            assert!(!failure.was_stopped(), "{failure}");
        }
    }

    /// D-186. A narration is not resolved for a run that has been stopped.
    ///
    /// The check sits **after** the cache has been looked at twice and before
    /// any process, file or network call — so a scene whose artifact is
    /// already there still counts, and a scene that would have cost something
    /// does not. Under D-014's bring-your-own-key that cost is the operator's
    /// money.
    ///
    /// The `Tools` names a binary that does not exist, which is what makes
    /// this discriminating rather than decorative: if the flag were read
    /// after the work began, the error would be the missing FFmpeg instead.
    #[test]
    fn a_narration_is_not_resolved_for_a_run_that_was_stopped() {
        let dir = std::env::temp_dir().join(format!("spoonstill-cancel-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("scratch");
        let cache = AudioCache::in_project(&dir);

        let cancel = Cancel::new();
        cancel.request();
        let error = resolve(
            &cache,
            &Tools::at(dir.join("no-such-ffmpeg"), dir.join("no-such-ffprobe")),
            &AudioSource::Silent { seconds: 2.0 },
            None,
            &AudioPolicy::default(),
            &cancel,
            &spoonstill_core::diagnostics::Noop,
        )
        .expect_err("a stopped run resolves nothing");

        assert!(
            matches!(error, AudioError::Cancelled),
            "expected a cancellation before anything was spawned, got: {error}"
        );
        assert!(
            !cache.directory().exists(),
            "a stopped run created the cache directory it was about to write into"
        );

        // And the sentence says what happened, not that something broke.
        let said = AudioError::Cancelled.to_string();
        assert!(said.contains("stopped"), "{said}");
        assert!(!said.contains("cannot"), "{said}");

        let _ = std::fs::remove_dir_all(&dir);
    }
}
