//! Voices made on this computer, and the time each word is said (D-220).
//!
//! The second provider. Where [`crate::edge`] asks a service on the internet,
//! this one speaks with Kokoro-82M (Apache-2.0) in a Python environment this
//! application owns — the same arrangement D-207 made for `edge-tts`, one
//! folder beside `runs.csv`, made and updated by pressing Install. Once it is
//! installed nothing here needs a network, an account or a key.
//!
//! The voices are the author's own blends — Atlas, Kai, Nova and the rest —
//! designed for their Recap Forge and reproduced recipe for recipe in
//! `kokoro.py`, which this module writes into the environment and runs. Each
//! sentence is read for its mood (excited, shouting, tense, sad, a question,
//! calm), which sets its pace, its colour, its loudness and the breath after it.
//!
//! The same environment carries a speech recognizer, Whisper `base.en`, for one
//! job only: saying **when** each word of a caption is spoken, so a word-timed
//! subtitle can light up the word being said ([`Kit::align`]). Measured on the
//! author's own narrations before it was chosen (D-220): a word's start found
//! by sharing out the time between the pauses is off by 102 ms at the median
//! and 260 ms at the ninetieth percentile; heard by `base.en`, 40 ms and 100 ms.
//!
//! # One call, one process
//!
//! Every line and every alignment is one run of the helper, which loads its
//! model, does one thing and exits. Loading is a small part of a call —
//! measured at 0.3 s for the voice and 0.4 s for the recognizer — and a stopped
//! render then leaves nothing running. The machine is shared out by [`Slots`]:
//! half the cores' worth of calls at once, at most four, two threads each,
//! because a line spoken on two threads takes 3.1 s where one thread takes
//! 5.2 s and eight take 1.9 s (measured on a ten-core M-series machine).

use std::path::{Path, PathBuf};
use std::sync::{Condvar, Mutex, OnceLock};
use std::time::Duration;

use spoonstill_core::bubble::Reading;
use spoonstill_core::captions::SpokenWord;
use spoonstill_media::command::{Cancel, FfmpegCommand};
use spoonstill_media::tools::describe_failure;
use spoonstill_media::{Finished, MediaError};

use crate::local::{in_venv, last_line, pythons, sequence};
use crate::{Availability, Provider, Remedy, Request, Spoken, TtsError, Voice, opening};

/// The name used in `project.yaml`, on the command line and in the window.
pub const ID: &str = "kokoro";

/// The voice a line gets when nobody named one and it is written in Latin
/// letters: the warm male storyteller the author chose for their own films.
pub const DEFAULT_VOICE: &str = "Atlas";

/// The voice a Hindi line gets when nobody named one.
const HINDI_VOICE: &str = "Arjun";

/// How the helper reads a line today, for a line it used to read badly
/// (D-236): one with Hindi in it, and one that opens on a mark with nothing to
/// say — a bare `"..."` — which it voiced as noise. Every other line sounds as
/// it always did and answers `None`.
pub(crate) fn reading_of(text: &str) -> Option<&'static str> {
    let hindi = text.chars().any(|c| ('\u{0900}'..='\u{097F}').contains(&c));
    let opens_on_a_mark = text
        .split_whitespace()
        .next()
        .is_some_and(|first| !first.chars().any(char::is_alphanumeric));
    (hindi || opens_on_a_mark).then_some("2")
}

/// The helper, built into this binary and written into the environment.
const HELPER: &str = include_str!("kokoro.py");

/// What Install asks pip for. Ranges rather than pins, so a repair picks up a
/// fix; bounded above, so a release that changes what these are cannot arrive
/// on its own. These are the versions D-220 was measured with: kokoro-onnx
/// 0.6.1 and faster-whisper 1.2.1.
const PACKAGES: &[&str] = &[
    "kokoro-onnx>=0.6.1,<0.7",
    "faster-whisper>=1.2.1,<2",
    "certifi",
];

/// The model files, and the size each must have. The checksums are checked by
/// the helper when it fetches them; a size is what a cheap readiness check can
/// afford, and it is what a download cut short gets wrong.
const MODEL_FILES: &[(&str, u64)] = &[
    ("kokoro-v1.0.onnx", 325_532_387),
    ("voices-v1.0.bin", 28_214_398),
];

/// The image model the thought-bubble finder reads with, and its size
/// (D-223). Not in [`MODEL_FILES`]: a kit installed before it existed still
/// speaks, and finds no bubbles until it is installed again.
const VISION_FILE: (&str, u64) = ("vision_model_quantized.onnx", 89_117_001);

/// The depth model the living pictures read with, and its size (D-225). Like
/// [`VISION_FILE`], not needed to speak: a kit installed before it existed
/// renders still pictures until it is installed again.
const DEPTH_FILE: (&str, u64) = ("depth_anything_v2_vits.onnx", 99_373_606);

/// Where the helper puts the word-timing model, inside the models folder.
const WHISPER_DIR: &str = "whisper-base.en";

/// What a saved word timing was made with: the recognizer, and this
/// module's way of matching its words to the script. A saved answer whose
/// name lacks it is not read, so changing either is a fresh listen.
pub const ALIGNMENT: &str = "base.en-1";

/// Environment override for the kit's folder. Tests and a packaged build;
/// the same shape as [`crate::edge::EDGE_TTS_ENV`].
pub const KIT_ENV: &str = "SPOONSTILL_KOKORO_ROOT";

/// How long Install may take: pip pulls about 250 MB of packages, then the
/// models are about 500 MB more, on whatever connection the operator has.
const INSTALL_TIMEOUT: Duration = Duration::from_secs(600);
const PREPARE_TIMEOUT: Duration = Duration::from_secs(3600);

/// Every voice, as `(id, locale, gender, what it is for)`. The recipes are in
/// `kokoro.py`; a test checks that the two lists name the same voices.
pub const VOICES: &[(&str, &str, &str, &str)] = &[
    (
        "Atlas",
        "en-US",
        "Male",
        "Warm, deep storyteller. Clear and expressive; good for long stories.",
    ),
    (
        "Kai",
        "en-US",
        "Male",
        "Fast, bright recap host. Lively; good for action recaps.",
    ),
    (
        "Nova",
        "en-US",
        "Female",
        "Warm narrator. Friendly; good for every kind of story.",
    ),
    (
        "Rex",
        "en-US",
        "Male",
        "Heavy and dramatic. Villains, horror and big moments.",
    ),
    (
        "Leo",
        "en-US",
        "Male",
        "Light, friendly hero. School, isekai and comedy.",
    ),
    (
        "Arthur",
        "en-GB",
        "Male",
        "British storyteller, rich and classic. Fantasy.",
    ),
    (
        "Luna",
        "en-US",
        "Female",
        "Soft and mysterious. Mystery, romance and sad stories.",
    ),
    (
        "Aria",
        "en-US",
        "Female",
        "Bright and lively. Fun, action and drama.",
    ),
    (
        "Elena",
        "en-GB",
        "Female",
        "British, smooth and elegant. Fantasy and royals.",
    ),
    (
        "Arjun",
        "hi-IN",
        "Male",
        "Hindi. A friendly, smooth storyteller.",
    ),
    (
        "Vikram",
        "hi-IN",
        "Male",
        "Hindi. Deep and serious, for action and drama.",
    ),
    ("Meera", "hi-IN", "Female", "Hindi. A warm, clear narrator."),
    (
        "Kabir",
        "hi-IN",
        "Male",
        "Hindi. Fast and punchy, the reel voice.",
    ),
    ("Anaya", "hi-IN", "Female", "Hindi. Bright and lively."),
    (
        "Kavya",
        "hi-IN",
        "Female",
        "Hindi. Soft and calm, for emotional stories.",
    ),
];

/// This application's own voice kit: a Python environment, the helper, and
/// the models.
#[derive(Debug, Clone)]
pub struct Kit {
    root: PathBuf,
}

impl Kit {
    /// The kit where this machine keeps it: [`KIT_ENV`] when set, otherwise
    /// `kokoro/` beside `runs.csv`. `None` only on a machine with no home.
    #[must_use]
    pub fn from_env() -> Option<Kit> {
        if let Some(root) = std::env::var_os(KIT_ENV).filter(|v| !v.is_empty()) {
            return Some(Kit::at(PathBuf::from(root)));
        }
        spoonstill_state::runs::config_dir().map(|dir| Kit::at(dir.join("kokoro")))
    }

    /// The kit in `root`.
    #[must_use]
    pub fn at(root: impl Into<PathBuf>) -> Kit {
        Kit { root: root.into() }
    }

    /// The folder it lives in.
    #[must_use]
    pub fn root(&self) -> &Path {
        &self.root
    }

    fn venv(&self) -> PathBuf {
        self.root.join("venv")
    }

    fn python(&self) -> PathBuf {
        in_venv(&self.venv(), "python")
    }

    fn models(&self) -> PathBuf {
        self.root.join("models")
    }

    /// Whether everything a call needs is in place. No process is spawned:
    /// this runs every time a provider is built.
    #[must_use]
    pub fn is_ready(&self) -> bool {
        self.missing().is_none()
    }

    /// The first thing that is not in place, said as a fact.
    fn missing(&self) -> Option<String> {
        if !self.python().exists() {
            return Some(format!(
                "no Python environment at {}",
                self.venv().display()
            ));
        }
        for (name, size) in MODEL_FILES {
            let path = self.models().join(name);
            match std::fs::metadata(&path) {
                Ok(meta) if meta.len() == *size => {}
                Ok(meta) => {
                    return Some(format!(
                        "{} is {} bytes, not {size}",
                        path.display(),
                        meta.len()
                    ));
                }
                Err(_) => return Some(format!("{} is missing", path.display())),
            }
        }
        let whisper = self.models().join(WHISPER_DIR).join("model.bin");
        if !whisper.is_file() {
            return Some(format!("{} is missing", whisper.display()));
        }
        None
    }

    /// The helper, written beside the environment under a name taken from its
    /// own contents — so an update of this application brings its helper with
    /// it, and nothing ever runs a copy that has drifted from this binary.
    fn helper(&self) -> Result<PathBuf, TtsError> {
        let name = format!(
            "voicekit-{:016x}.py",
            spoonstill_core::hash::fnv1a(HELPER.as_bytes())
        );
        let path = self.root.join(name);
        if std::fs::read_to_string(&path).is_ok_and(|text| text == HELPER) {
            return Ok(path);
        }
        std::fs::create_dir_all(&self.root).map_err(|source| TtsError::Io {
            path: self.root.clone(),
            source,
        })?;
        let partial =
            path.with_extension(format!("py.partial-{}-{}", std::process::id(), sequence()));
        std::fs::write(&partial, HELPER)
            .and_then(|()| std::fs::rename(&partial, &path))
            .map_err(|source| {
                let _ = std::fs::remove_file(&partial);
                TtsError::Io {
                    path: path.clone(),
                    source,
                }
            })?;
        // The helpers of earlier builds. Each build writes its own again when
        // it is missing, so none is lost; without this every update would
        // leave one more behind in the config folder for good.
        if let Ok(entries) = std::fs::read_dir(&self.root) {
            for entry in entries.flatten() {
                let file = entry.file_name();
                let file = file.to_string_lossy();
                if file.starts_with("voicekit-") && file.ends_with(".py") && entry.path() != path {
                    let _ = std::fs::remove_file(entry.path());
                }
            }
        }
        Ok(path)
    }

    /// Run one helper command, in a slot, and hand back what it said.
    fn run(
        &self,
        args: &[&std::ffi::OsStr],
        limit: Duration,
        cancel: &Cancel,
    ) -> Result<Finished, TtsError> {
        let helper = self.helper()?;
        let Some(_slot) = Slots::shared().take(cancel) else {
            return Err(TtsError::Cancelled {
                provider: ID.to_owned(),
            });
        };
        let mut command = FfmpegCommand::new(self.python());
        // `-I`: the helper's imports come from the environment and nothing
        // else — not the current folder, not PYTHONPATH, not a user site.
        command.arg("-I").arg(&helper).args(args);
        let finished = command
            .spawn()
            .and_then(|child| child.wait_until_cancellable_with(limit, cancel, Duration::ZERO));
        match finished {
            Ok(finished) => Ok(finished),
            Err(MediaError::Cancelled { .. }) => Err(TtsError::Cancelled {
                provider: ID.to_owned(),
            }),
            Err(error) => Err(TtsError::Process(Box::new(error))),
        }
    }

    /// Run one helper command in a slot while streaming per-item `{"step": 1}`
    /// lines from its stdout so long picture/depth passes report live progress.
    fn run_streaming(
        &self,
        args: &[&std::ffi::OsStr],
        limit: Duration,
        cancel: &Cancel,
        on_step: &(dyn Fn(&str) + Sync),
    ) -> Result<Finished, TtsError> {
        let helper = self.helper()?;
        let Some(_slot) = Slots::shared().take(cancel) else {
            return Err(TtsError::Cancelled {
                provider: ID.to_owned(),
            });
        };
        let mut command = FfmpegCommand::new(self.python());
        command.arg("-I").arg(&helper).args(args);
        let (mut child, rx) = command
            .spawn_lines()
            .map_err(|e| TtsError::Process(Box::new(e)))?;
        let deadline = std::time::Instant::now() + limit;
        loop {
            while let Ok(line) = rx.try_recv() {
                if line.contains("\"step\"") {
                    on_step(&line);
                }
            }
            if cancel.is_requested() {
                let _ = child.cancel(Duration::ZERO);
                return Err(TtsError::Cancelled {
                    provider: ID.to_owned(),
                });
            }
            match child.try_status() {
                Ok(Some(_)) => {
                    let finished = child.wait().map_err(|e| TtsError::Process(Box::new(e)))?;
                    while let Ok(line) = rx.try_recv() {
                        if line.contains("\"step\"") {
                            on_step(&line);
                        }
                    }
                    return Ok(finished);
                }
                Ok(None) => {}
                Err(source) => {
                    let shown = child.display().to_owned();
                    let _ = child.cancel(Duration::ZERO);
                    return Err(TtsError::Process(Box::new(MediaError::Spawn {
                        command: shown,
                        source,
                    })));
                }
            }
            if std::time::Instant::now() >= deadline {
                let shown = child.display().to_owned();
                let _ = child.cancel(Duration::ZERO);
                return Err(TtsError::Process(Box::new(MediaError::Timeout {
                    command: shown,
                    waited: limit,
                })));
            }
            match rx.recv_timeout(Duration::from_millis(20)) {
                Ok(line) => {
                    if line.contains("\"step\"") {
                        on_step(&line);
                    }
                }
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                    std::thread::sleep(Duration::from_millis(5));
                }
            }
        }
    }

    /// Run a tab-separated request on a render-scoped warm worker when an
    /// active [`WarmGuard`] exists, returning `None` when no render pool is
    /// active or when a path cannot be sent over TSV.
    fn run_warm(
        &self,
        request_tsv: &str,
        limit: Duration,
        cancel: &Cancel,
    ) -> Option<Result<Result<String, String>, TtsError>> {
        let pool = WarmPool::shared();
        if !pool.is_active() {
            return None;
        }
        let helper = match self.helper() {
            Ok(path) => path,
            Err(error) => return Some(Err(error)),
        };
        let Some(_slot) = Slots::shared().take(cancel) else {
            return Some(Err(TtsError::Cancelled {
                provider: ID.to_owned(),
            }));
        };
        let threads = Slots::threads();
        let mut worker =
            match pool.checkout(&self.root, &self.python(), &helper, &self.models(), threads) {
                Ok(Some(worker)) => worker,
                // Every worker this machine can hold is busy: this call is
                // made the ordinary way, loading its one model and leaving.
                Ok(None) => return None,
                Err(error) => return Some(Err(error)),
            };
        let command = worker.command.clone();
        if worker.send_line(request_tsv).is_err() {
            // Worker died mid-pipe; drop it and fall back to a fresh one-shot run.
            return None;
        }
        let deadline = std::time::Instant::now() + limit;
        loop {
            if cancel.is_requested() {
                drop(worker);
                return Some(Err(TtsError::Cancelled {
                    provider: ID.to_owned(),
                }));
            }
            if std::time::Instant::now() >= deadline {
                drop(worker);
                return Some(Err(TtsError::Process(Box::new(MediaError::Timeout {
                    command,
                    waited: limit,
                }))));
            }
            match worker.recv_timeout(Duration::from_millis(20)) {
                Ok(line) => {
                    if line == "ok" || line.starts_with("ok\t") {
                        pool.checkin(worker);
                        return Some(Ok(Ok(command)));
                    }
                    if let Some(detail) = line.strip_prefix("err\t") {
                        let msg = detail.trim().to_owned();
                        pool.checkin(worker);
                        return Some(Ok(Err(msg)));
                    }
                }
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                    drop(worker);
                    return None;
                }
            }
        }
    }

    /// Whether thought bubbles can be looked for (D-223): the kit is
    /// installed and holds the image model.
    #[must_use]
    pub fn sees_bubbles(&self) -> bool {
        self.is_ready()
            && std::fs::metadata(self.models().join(VISION_FILE.0))
                .is_ok_and(|meta| meta.len() == VISION_FILE.1)
    }

    /// Read every picture for a thought bubble, in one call that loads the
    /// image model once (D-223). `pictures` are paths with their measured
    /// width and height; the answer is one [`Reading`] each, in order. A
    /// picture the helper cannot read answers a negative presence.
    ///
    /// # Errors
    ///
    /// The kit is missing its image model, the helper failed, or it answered
    /// in a form this build cannot read.
    pub fn bubbles(
        &self,
        ffmpeg: &Path,
        pictures: &[(PathBuf, u32, u32)],
        cancel: &Cancel,
    ) -> Result<Vec<Reading>, TtsError> {
        self.bubbles_with_progress(ffmpeg, pictures, cancel, &|_, _| {}, &|_, _| {})
    }

    /// [`Kit::bubbles`], sharded across the machine's helper slots and
    /// calling `on_progress(done, total)` as each picture finishes, and
    /// `on_read` with that picture's place in `pictures` and its reading — so
    /// a run stopped half-way has kept what it read (D-237).
    ///
    /// # Errors
    ///
    /// As [`Kit::bubbles`].
    pub fn bubbles_with_progress(
        &self,
        ffmpeg: &Path,
        pictures: &[(PathBuf, u32, u32)],
        cancel: &Cancel,
        on_progress: &(dyn Fn(usize, usize) + Sync),
        on_read: &(dyn Fn(usize, &Reading) + Sync),
    ) -> Result<Vec<Reading>, TtsError> {
        if pictures.is_empty() {
            return Ok(Vec::new());
        }
        if !self.sees_bubbles() {
            return Err(TtsError::Unavailable {
                provider: ID.to_owned(),
                detail: "the thought-bubble finder's image model is not installed; install the \
                         voices on this computer again to add it"
                    .to_owned(),
            });
        }
        let _ = self.helper()?;
        let total = pictures.len();
        let workers = (total / 8).clamp(1, Slots::count());
        let chunk_size = total.div_ceil(workers);
        let threads = (Slots::cores() / workers).clamp(1, 8).to_string();
        let done = std::sync::atomic::AtomicUsize::new(0);
        let sendable = |path: &Path| {
            let text = path.to_string_lossy();
            !text.contains('\t') && !text.contains('\n')
        };

        let shard_results: Vec<Result<std::collections::HashMap<String, Reading>, TtsError>> =
            std::thread::scope(|scope| {
                let mut handles = Vec::new();
                for (shard, chunk) in pictures.chunks(chunk_size).enumerate() {
                    let threads = threads.as_str();
                    let done = &done;
                    handles.push(scope.spawn(move || {
                        let stem = std::env::temp_dir().join(format!(
                            "spoonstill-bubbles-{}-{}",
                            std::process::id(),
                            sequence()
                        ));
                        let list = stem.with_extension("txt");
                        let answer = stem.with_extension("tsv");
                        let cleanup = || {
                            let _ = std::fs::remove_file(&list);
                            let _ = std::fs::remove_file(&answer);
                            // What a stopped reader was still writing.
                            let _ = std::fs::remove_file(stem.with_extension("tsv.partial"));
                        };
                        let lines: String = chunk
                            .iter()
                            .filter(|(path, _, _)| sendable(path))
                            .map(|(path, w, h)| format!("{}\t{w}\t{h}\n", path.display()))
                            .collect();
                        std::fs::write(&list, lines).map_err(|source| TtsError::Io {
                            path: list.clone(),
                            source,
                        })?;
                        let models = self.models();
                        let limit = Duration::from_secs(120)
                            + Duration::from_secs(3)
                                * u32::try_from(chunk.len()).unwrap_or(u32::MAX);
                        let result = self.run_streaming(
                            &[
                                "bubbles".as_ref(),
                                models.as_os_str(),
                                threads.as_ref(),
                                ffmpeg.as_os_str(),
                                list.as_os_str(),
                                answer.as_os_str(),
                            ],
                            limit,
                            cancel,
                            &|line| {
                                let told = line.split_once('\t').and_then(|(_, row)| {
                                    let (path, reading) = parse_reading(row)?;
                                    let at =
                                        chunk.iter().position(|(p, _, _)| p.as_os_str() == path)?;
                                    Some((shard * chunk_size + at, reading))
                                });
                                if let Some((at, reading)) = told {
                                    on_read(at, &reading);
                                }
                                let n = done.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
                                on_progress(n.min(total), total);
                            },
                        );
                        let finished = match result {
                            Ok(finished) => finished,
                            Err(error) => {
                                cleanup();
                                return Err(error);
                            }
                        };
                        if !finished.status.success() {
                            cleanup();
                            return Err(TtsError::Unavailable {
                                provider: ID.to_owned(),
                                detail: format!(
                                    "the thought-bubble finder failed: {}",
                                    last_line(&finished.stderr)
                                ),
                            });
                        }
                        let read = std::fs::read_to_string(&answer);
                        cleanup();
                        let tsv = read.map_err(|source| TtsError::Io {
                            path: answer.clone(),
                            source,
                        })?;
                        let mut found = std::collections::HashMap::new();
                        for line in tsv.lines().filter(|l| !l.trim().is_empty()) {
                            let Some((path, reading)) = parse_reading(line) else {
                                return Err(TtsError::Unavailable {
                                    provider: ID.to_owned(),
                                    detail: "the thought-bubble finder answered in a form this \
                                             build cannot read"
                                        .to_owned(),
                                });
                            };
                            found.insert(path.to_owned(), reading);
                        }
                        Ok(found)
                    }));
                }
                handles
                    .into_iter()
                    .map(|h| {
                        h.join().unwrap_or_else(|_| {
                            Err(TtsError::Unavailable {
                                provider: ID.to_owned(),
                                detail: "a picture-reading thread panicked".to_owned(),
                            })
                        })
                    })
                    .collect()
            });

        let mut found: std::collections::HashMap<String, Reading> =
            std::collections::HashMap::new();
        for res in shard_results {
            found.extend(res?);
        }
        let unread = Reading {
            presence: -1.0,
            x: 0.5,
            y: 0.5,
            apart: f64::INFINITY,
            points: [(0.5, 0.5), (0.5, 0.5)],
            mood: spoonstill_core::bubble::VisualMood::Normal,
        };
        Ok(pictures
            .iter()
            .map(|(path, _, _)| {
                found
                    .get(path.display().to_string().as_str())
                    .copied()
                    .unwrap_or(unread)
            })
            .collect())
    }

    /// Whether the living pictures can be made (D-225): the kit is installed
    /// and holds the depth model.
    #[must_use]
    pub fn sees_depth(&self) -> bool {
        self.is_ready()
            && std::fs::metadata(self.models().join(DEPTH_FILE.0))
                .is_ok_and(|meta| meta.len() == DEPTH_FILE.1)
    }

    /// Read how far away each part of each picture is, in one call that loads
    /// the depth model once (D-225). Each picture is given with the file its
    /// map goes to and its measured width and height. Returns how many maps
    /// were written; a picture the helper could not read gets no file, and
    /// the caller sees that by its absence.
    ///
    /// # Errors
    ///
    /// The kit lacks its depth model, or the helper failed.
    pub fn depth(
        &self,
        ffmpeg: &Path,
        pictures: &[(PathBuf, PathBuf, u32, u32)],
        cancel: &Cancel,
    ) -> Result<usize, TtsError> {
        self.depth_with_progress(ffmpeg, pictures, cancel, &|_, _| {})
    }

    /// [`Kit::depth`], sharded across the machine's helper slots and calling
    /// `on_progress(done, total)` as each depth map finishes.
    ///
    /// # Errors
    ///
    /// As [`Kit::depth`].
    pub fn depth_with_progress(
        &self,
        ffmpeg: &Path,
        pictures: &[(PathBuf, PathBuf, u32, u32)],
        cancel: &Cancel,
        on_progress: &(dyn Fn(usize, usize) + Sync),
    ) -> Result<usize, TtsError> {
        if pictures.is_empty() {
            return Ok(0);
        }
        if !self.sees_depth() {
            return Err(TtsError::Unavailable {
                provider: ID.to_owned(),
                detail: "the depth model for living pictures is not installed; install the \
                         voices on this computer again to add it"
                    .to_owned(),
            });
        }
        let _ = self.helper()?;
        let total = pictures.len();
        let workers = (total / 8).clamp(1, Slots::count());
        let chunk_size = total.div_ceil(workers);
        let threads = (Slots::cores() / workers).clamp(1, 8).to_string();
        let done = std::sync::atomic::AtomicUsize::new(0);
        let sendable = |path: &Path| {
            let text = path.to_string_lossy();
            !text.contains('\t') && !text.contains('\n')
        };

        let shard_results: Vec<Result<(), TtsError>> = std::thread::scope(|scope| {
            let mut handles = Vec::new();
            for chunk in pictures.chunks(chunk_size) {
                let threads = threads.as_str();
                let done = &done;
                handles.push(scope.spawn(move || {
                    let list = std::env::temp_dir().join(format!(
                        "spoonstill-depth-{}-{}.txt",
                        std::process::id(),
                        sequence()
                    ));
                    let lines: String = chunk
                        .iter()
                        .filter(|(path, out, _, _)| sendable(path) && sendable(out))
                        .map(|(path, out, w, h)| {
                            format!("{}\t{}\t{w}\t{h}\n", path.display(), out.display())
                        })
                        .collect();
                    std::fs::write(&list, lines).map_err(|source| TtsError::Io {
                        path: list.clone(),
                        source,
                    })?;
                    let models = self.models();
                    let limit = Duration::from_secs(120)
                        + Duration::from_secs(3) * u32::try_from(chunk.len()).unwrap_or(u32::MAX);
                    let result = self.run_streaming(
                        &[
                            "depth".as_ref(),
                            models.as_os_str(),
                            threads.as_ref(),
                            ffmpeg.as_os_str(),
                            list.as_os_str(),
                        ],
                        limit,
                        cancel,
                        &|_| {
                            let n = done.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
                            on_progress(n.min(total), total);
                        },
                    );
                    let _ = std::fs::remove_file(&list);
                    let finished = result?;
                    if !finished.status.success() {
                        return Err(TtsError::Unavailable {
                            provider: ID.to_owned(),
                            detail: format!(
                                "the depth reader failed: {}",
                                last_line(&finished.stderr)
                            ),
                        });
                    }
                    Ok(())
                }));
            }
            handles
                .into_iter()
                .map(|h| {
                    h.join().unwrap_or_else(|_| {
                        Err(TtsError::Unavailable {
                            provider: ID.to_owned(),
                            detail: "a depth-reading thread panicked".to_owned(),
                        })
                    })
                })
                .collect()
        });

        for res in shard_results {
            res?;
        }
        Ok(pictures
            .iter()
            .filter(|(_, out, _, _)| out.is_file())
            .count())
    }

    /// When each word of `text` is said in `audio`, a PCM WAV (D-220).
    ///
    /// `Ok(None)` when the kit is not installed, or when the caption has no
    /// Latin letters for the English recognizer to hear: the caller then times
    /// the words as it did before, by sharing out the time between the pauses.
    /// An error is a kit that is installed and failed, which the caller
    /// reports.
    ///
    /// One word per whitespace-separated word of `text`, in order, spelled as
    /// written — the recognizer decides when, never what.
    ///
    /// # Errors
    ///
    /// [`TtsError`] when the helper fails or its answer cannot be read.
    pub fn align(
        &self,
        audio: &Path,
        text: &str,
        cancel: &Cancel,
    ) -> Result<Option<Vec<SpokenWord>>, TtsError> {
        if !self.is_ready() || !text.chars().any(|c| c.is_ascii_alphabetic()) {
            return Ok(None);
        }
        let (script, answer) = align_files(audio);
        let cleanup = || {
            let _ = std::fs::remove_file(&script);
            let _ = std::fs::remove_file(&answer);
        };
        std::fs::write(&script, text).map_err(|source| TtsError::Io {
            path: script.clone(),
            source,
        })?;
        let limit = Duration::from_secs(120) + Duration::from_millis(40 * text.len() as u64);
        let can_send = |p: &Path| {
            let s = p.to_string_lossy();
            !s.contains('\t') && !s.contains('\n') && !s.contains('\r')
        };
        let used_warm = if can_send(audio) && can_send(&script) && can_send(&answer) {
            let req = format!(
                "align\t{}\t{}\t{}",
                audio.display(),
                script.display(),
                answer.display()
            );
            self.run_warm(&req, limit, cancel)
        } else {
            None
        };
        match used_warm {
            Some(Ok(Ok(_command))) => {}
            Some(Ok(Err(detail))) => {
                cleanup();
                return Err(TtsError::NoAudio {
                    provider: ID.to_owned(),
                    // A voice on this computer gives the same answer however often it
                    // is asked; there is no service to wait for (D-231).
                    later: false,
                    text: opening(text),
                    detail: format!("word timing failed: {detail}"),
                });
            }
            Some(Err(error)) => {
                cleanup();
                return Err(error);
            }
            None => {
                let models = self.models();
                let threads = Slots::threads().to_string();
                let result = self.run(
                    &[
                        "align".as_ref(),
                        models.as_os_str(),
                        threads.as_ref(),
                        audio.as_os_str(),
                        script.as_os_str(),
                        answer.as_os_str(),
                    ],
                    limit,
                    cancel,
                );
                let finished = match result {
                    Ok(finished) => finished,
                    Err(error) => {
                        cleanup();
                        return Err(error);
                    }
                };
                if !finished.status.success() {
                    cleanup();
                    return Err(TtsError::NoAudio {
                        provider: ID.to_owned(),
                        later: false,
                        text: opening(text),
                        detail: format!("word timing failed: {}", last_line(&finished.stderr)),
                    });
                }
            }
        }
        let read = std::fs::read_to_string(&answer);
        cleanup();
        let tsv = read.map_err(|source| TtsError::Io {
            path: answer.clone(),
            source,
        })?;
        let words = parse_words(&tsv).ok_or_else(|| TtsError::NoAudio {
            provider: ID.to_owned(),
            later: false,
            text: opening(text),
            detail: "word timing answered in a form this build cannot read".to_owned(),
        })?;
        if words.len() != text.split_whitespace().count() {
            return Err(TtsError::NoAudio {
                provider: ID.to_owned(),
                later: false,
                text: opening(text),
                detail: format!(
                    "word timing returned {} words for a caption of {}",
                    words.len(),
                    text.split_whitespace().count()
                ),
            });
        }
        Ok(Some(words))
    }

    /// Make or repair the environment, fetch the models, and say what ran.
    fn install(&self) -> Result<String, String> {
        let mut ran = Vec::new();
        let mut tried = Vec::new();
        let packages = |python: &Path| {
            let mut command = FfmpegCommand::new(python);
            command
                .args([
                    "-m",
                    "pip",
                    "install",
                    "--upgrade",
                    "--disable-pip-version-check",
                    "--quiet",
                ])
                .args(PACKAGES);
            command
        };

        // A working environment is updated in place; anything else is made
        // from the first Python that can install the packages. Not every Python
        // can: the speech libraries publish builds for some versions only, and
        // on 2026-12-07 Homebrew's newest, 3.15, had none.
        let mut made = false;
        if self.python().exists() {
            let command = packages(&self.python());
            let shown = command.display();
            match command.spawn().and_then(|c| c.wait_until(INSTALL_TIMEOUT)) {
                Ok(finished) if finished.status.success() => {
                    ran.push(shown);
                    made = true;
                }
                Ok(finished) => tried.push(format!("`{shown}`: {}", last_line(&finished.stderr))),
                Err(error) => tried.push(describe_failure("python", &error)),
            }
        }
        if !made {
            for (program, prefix) in pythons() {
                let _ = std::fs::remove_dir_all(self.venv());
                std::fs::create_dir_all(&self.root)
                    .map_err(|e| format!("could not create {}: {e}", self.root.display()))?;
                let mut venv = FfmpegCommand::new(&program);
                venv.args(prefix).args(["-m", "venv"]).arg(self.venv());
                let shown = venv.display();
                match venv.spawn().and_then(|c| c.wait_until(INSTALL_TIMEOUT)) {
                    Ok(finished) if finished.status.success() => {}
                    Ok(finished) => {
                        tried.push(format!("`{shown}`: {}", last_line(&finished.stderr)));
                        continue;
                    }
                    Err(error) => {
                        tried.push(describe_failure(&program.to_string_lossy(), &error));
                        continue;
                    }
                }
                let command = packages(&self.python());
                let pip = command.display();
                match command.spawn().and_then(|c| c.wait_until(INSTALL_TIMEOUT)) {
                    Ok(finished) if finished.status.success() => {
                        ran.push(shown);
                        ran.push(pip);
                        made = true;
                        break;
                    }
                    Ok(finished) => tried.push(format!("`{pip}`: {}", last_line(&finished.stderr))),
                    Err(error) => tried.push(describe_failure("python", &error)),
                }
            }
        }
        if !made {
            let _ = std::fs::remove_dir_all(self.venv());
            return Err(format!(
                "no Python on this machine could install the voice kit. It needs Python 3.10 to \
                 3.14 (python.org, or `brew install python@3.12`). Tried: {}",
                tried.join("; ")
            ));
        }

        let helper = self.helper().map_err(|e| e.to_string())?;
        let mut prepare = FfmpegCommand::new(self.python());
        prepare
            .arg("-I")
            .arg(&helper)
            .arg("prepare")
            .arg(self.models());
        let shown = prepare.display();
        match prepare.spawn().and_then(|c| c.wait_until(PREPARE_TIMEOUT)) {
            Ok(finished) if finished.status.success() => ran.push(shown),
            Ok(finished) => {
                return Err(format!(
                    "fetching the voice models failed: {}",
                    last_line(&finished.stderr)
                ));
            }
            Err(error) => return Err(describe_failure("python", &error)),
        }
        match self.missing() {
            None => Ok(ran.join(" && ")),
            Some(what) => Err(format!("the install finished but {what}")),
        }
    }
}

/// The two files one alignment of `audio` passes through: the caption in, the
/// times out.
///
/// The tag goes in the extension and stays there: `with_extension` replaces
/// what it is given, so building the tag first and then setting `.txt` on it
/// threw the tag away, and every alignment of one narration used the same two
/// names (D-232).
fn align_files(audio: &Path) -> (PathBuf, PathBuf) {
    let tag = format!("align-{}-{}", std::process::id(), sequence());
    (
        audio.with_extension(format!("{tag}.txt")),
        audio.with_extension(format!("{tag}.tsv")),
    )
}

/// Word times as the helper writes them and a saved timing keeps them: a
/// `#` line, then one `start<TAB>end<TAB>word` line a word.
#[must_use]
pub fn format_words(words: &[SpokenWord]) -> String {
    let mut out = format!("# {} words, {ALIGNMENT}\n", words.len());
    for word in words {
        out.push_str(&format!(
            "{:.3}\t{:.3}\t{}\n",
            word.start, word.end, word.text
        ));
    }
    out
}

/// One picture's row as the helper writes it: its path, then its reading.
fn parse_reading(row: &str) -> Option<(&str, Reading)> {
    let (path, rest) = row.split_once('\t')?;
    let fields: Vec<&str> = rest.split('\t').collect();
    Some((path, Reading::parse(&fields)?))
}

/// Read back what [`format_words`] or the helper wrote; `None` for anything
/// else, so a damaged file is listened to again rather than trusted.
#[must_use]
pub fn parse_words(tsv: &str) -> Option<Vec<SpokenWord>> {
    let mut words = Vec::new();
    for line in tsv.lines().filter(|l| !l.starts_with('#') && !l.is_empty()) {
        let mut parts = line.splitn(3, '\t');
        let start: f64 = parts.next()?.parse().ok()?;
        let end: f64 = parts.next()?.parse().ok()?;
        let text = parts.next()?.to_owned();
        if !(start.is_finite() && end.is_finite() && end >= start && start >= 0.0) {
            return None;
        }
        words.push(SpokenWord { text, start, end });
    }
    Some(words)
}

/// How many helper calls run at once, machine-wide (D-220).
///
/// Every worker of every pool shares these, so a render with eight audio
/// workers and four segment workers still runs only this many models.
struct Slots {
    free: Mutex<usize>,
    returned: Condvar,
}

/// A held slot, given back on drop.
struct Slot;

impl Drop for Slot {
    fn drop(&mut self) {
        let slots = Slots::shared();
        let mut free = slots
            .free
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        *free += 1;
        slots.returned.notify_one();
    }
}

impl Slots {
    fn shared() -> &'static Slots {
        static SHARED: OnceLock<Slots> = OnceLock::new();
        SHARED.get_or_init(|| Slots {
            free: Mutex::new(Self::count()),
            returned: Condvar::new(),
        })
    }

    fn cores() -> usize {
        std::thread::available_parallelism().map_or(2, std::num::NonZero::get)
    }

    /// Half the cores' worth of calls, between one and four: each call is two
    /// threads and about 570 MB, so four is about 2.3 GB at most. A worker
    /// kept loaded for a whole render holds more, and is bounded on its own
    /// ([`WARM_WORKER_BYTES`]).
    fn count() -> usize {
        (Self::cores() / 2).clamp(1, 4)
    }

    /// Threads for one call.
    fn threads() -> usize {
        Self::cores().clamp(1, 2)
    }

    /// Wait for a slot, or `None` if the run is stopped while waiting.
    fn take(&self, cancel: &Cancel) -> Option<Slot> {
        let mut free = self
            .free
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        loop {
            if cancel.is_requested() {
                return None;
            }
            if *free > 0 {
                *free -= 1;
                return Some(Slot);
            }
            free = self
                .returned
                .wait_timeout(free, Duration::from_millis(100))
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .0;
        }
    }
}

/// Keep a small pool of warm Python workers alive for the duration of one
/// project render so Kokoro and Whisper load once per slot instead of once per
/// scene. When the last [`WarmGuard`] drops — normal finish, error, cancel, or
/// panic — every worker's stdin is closed and every child is reaped immediately.
pub struct WarmGuard(());

/// What one warm worker holds once it has spoken a line and timed one: Kokoro
/// and Whisper both loaded, where a single call loads only the one it needs.
///
/// Measured on macOS arm64 over the 280-scene chapter (D-228): 0.99 to
/// 1.08 GB each a minute in, 0.99 to 1.37 GB by the end. Taken at the top of
/// that — guessing low costs the machine, guessing high costs a worker.
const WARM_WORKER_BYTES: u64 = 1400 * 1024 * 1024;

/// Share of the machine's memory the warm workers may hold between them, as a
/// percentage.
///
/// They hold it for the whole render, beside the segment workers D-144 sizes
/// against 70% of the same memory, which is why this is a small share: one
/// worker on 8 GB, two on 16, all four from 23 GB up. A call that finds them
/// all busy is made the ordinary way, so nothing waits and nothing is refused
/// — the machine with less memory spends some seconds instead of it.
const WARM_BUDGET_PERCENT: u64 = 25;

/// How many warm workers a machine with this much memory may hold.
///
/// `None` is a machine that would not say, which keeps the answer the cores
/// gave: as in D-144, memory narrows a pool and never widens one.
fn warm_limit(memory_bytes: Option<u64>) -> usize {
    let Some(bytes) = memory_bytes else {
        return Slots::count();
    };
    let affordable = bytes / 100 * WARM_BUDGET_PERCENT / WARM_WORKER_BYTES;
    usize::try_from(affordable)
        .unwrap_or(usize::MAX)
        .clamp(1, Slots::count())
}

/// Activate the render-scoped warm voicekit worker pool until the returned
/// guard drops. `memory_bytes` is the machine's total memory, which bounds how
/// many workers stay loaded (see [`WARM_BUDGET_PERCENT`]).
#[must_use]
pub fn warm_for_render(memory_bytes: Option<u64>) -> WarmGuard {
    WarmPool::shared().enter(warm_limit(memory_bytes));
    WarmGuard(())
}

impl Drop for WarmGuard {
    fn drop(&mut self) {
        WarmPool::shared().leave();
    }
}

struct PipeWorker {
    root: PathBuf,
    threads: usize,
    command: String,
    child: Option<spoonstill_media::command::FfmpegChild>,
    stdin: Option<std::process::ChildStdin>,
    lines: std::sync::mpsc::Receiver<String>,
}

impl PipeWorker {
    fn is_alive(&mut self) -> bool {
        self.stdin.is_some()
            && self
                .child
                .as_mut()
                .is_some_and(|c| matches!(c.try_status(), Ok(None)))
    }

    fn send_line(&mut self, line: &str) -> std::io::Result<()> {
        let Some(stdin) = self.stdin.as_mut() else {
            return Err(std::io::Error::new(
                std::io::ErrorKind::BrokenPipe,
                "worker stdin closed",
            ));
        };
        std::io::Write::write_all(stdin, line.as_bytes())?;
        std::io::Write::write_all(stdin, b"\n")?;
        std::io::Write::flush(stdin)
    }

    fn recv_timeout(&self, timeout: Duration) -> Result<String, std::sync::mpsc::RecvTimeoutError> {
        self.lines.recv_timeout(timeout)
    }
}

impl Drop for PipeWorker {
    fn drop(&mut self) {
        // Closing stdin makes the Python loop hit EOF immediately; `cancel`
        // then waits briefly and reaps the child so no orphan ever remains.
        drop(self.stdin.take());
        if let Some(child) = self.child.take() {
            let _ = child.cancel(Duration::from_millis(50));
        }
        WarmPool::shared()
            .live
            .fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
    }
}

struct WarmPool {
    active: std::sync::atomic::AtomicUsize,
    /// How many workers may be alive at once: [`warm_limit`]'s answer.
    limit: std::sync::atomic::AtomicUsize,
    /// How many are: the idle ones and the ones out on a call.
    live: std::sync::atomic::AtomicUsize,
    idle: Mutex<Vec<PipeWorker>>,
}

impl WarmPool {
    fn shared() -> &'static WarmPool {
        static POOL: OnceLock<WarmPool> = OnceLock::new();
        POOL.get_or_init(|| WarmPool {
            active: std::sync::atomic::AtomicUsize::new(0),
            limit: std::sync::atomic::AtomicUsize::new(Slots::count()),
            live: std::sync::atomic::AtomicUsize::new(0),
            idle: Mutex::new(Vec::new()),
        })
    }

    fn is_active(&self) -> bool {
        self.active.load(std::sync::atomic::Ordering::SeqCst) > 0
    }

    fn enter(&self, limit: usize) {
        self.limit
            .store(limit.max(1), std::sync::atomic::Ordering::SeqCst);
        self.active
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    }

    fn leave(&self) {
        if self
            .active
            .fetch_sub(1, std::sync::atomic::Ordering::SeqCst)
            == 1
        {
            let mut drained: Vec<PipeWorker> = {
                let mut idle = self
                    .idle
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                std::mem::take(&mut *idle)
            };
            // Every worker is told to finish before any is waited for, so
            // they leave together rather than one grace period at a time —
            // and none is waited for while another, still running, could be
            // holding a pipe of its (D-228).
            for worker in &mut drained {
                drop(worker.stdin.take());
            }
            drop(drained);
        }
    }

    fn checkout(
        &self,
        root: &Path,
        python: &Path,
        helper: &Path,
        models: &Path,
        threads: usize,
    ) -> Result<Option<PipeWorker>, TtsError> {
        use std::sync::atomic::Ordering::SeqCst;
        // A worker that has died gives its place back before anyone counts.
        let dead: Vec<PipeWorker> = {
            let mut idle = self
                .idle
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let mut dead = Vec::new();
            let mut index = 0;
            while index < idle.len() {
                if idle[index].is_alive() {
                    index += 1;
                } else {
                    dead.push(idle.swap_remove(index));
                }
            }
            if let Some(found) = idle
                .iter()
                .position(|w| w.root == root && w.threads == threads)
            {
                return Ok(Some(idle.swap_remove(found)));
            }
            dead
        };
        drop(dead);
        // A place is taken before the worker is started, so two calls
        // arriving together cannot both start the last one allowed.
        let limit = self.limit.load(SeqCst);
        if self
            .live
            .fetch_update(SeqCst, SeqCst, |live| (live < limit).then_some(live + 1))
            .is_err()
        {
            return Ok(None);
        }
        let give_back = || {
            self.live.fetch_sub(1, SeqCst);
        };
        let mut command = FfmpegCommand::new(python);
        command
            .arg("-I")
            .arg(helper)
            .arg("worker")
            .arg(models)
            .arg(threads.to_string());
        let shown = command.display();
        let (mut child, lines) = command.spawn_lines().map_err(|e| {
            give_back();
            TtsError::Process(Box::new(e))
        })?;
        let Some(stdin) = child.take_stdin() else {
            let _ = child.cancel(Duration::ZERO);
            give_back();
            return Err(TtsError::Unavailable {
                provider: ID.to_owned(),
                detail: "could not open stdin to the local voice worker".to_owned(),
            });
        };
        // From here the place is the worker's, given back when it is dropped.
        Ok(Some(PipeWorker {
            root: root.to_path_buf(),
            threads,
            command: shown,
            child: Some(child),
            stdin: Some(stdin),
            lines,
        }))
    }

    fn checkin(&self, worker: PipeWorker) {
        if !self.is_active() {
            return;
        }
        let mut idle = self
            .idle
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if self.is_active() {
            idle.push(worker);
        }
    }
}

/// The voice a line is spoken in, by its canonical name, or the sentence
/// saying why it cannot be.
fn voice_for(requested: &str, text: &str) -> Result<&'static str, String> {
    let language = spoonstill_core::language::of(text);
    let wanted = requested.trim();
    if wanted.is_empty() || wanted.eq_ignore_ascii_case("default") {
        return match language {
            None => Ok(DEFAULT_VOICE),
            Some("hi") => Ok(HINDI_VOICE),
            Some(other) => Err(format!(
                "this line is written in {other}, and the voices on this computer read English \
                 and Hindi. Choose a Microsoft voice for it."
            )),
        };
    }
    let Some(&(id, locale, _, _)) = VOICES
        .iter()
        .find(|(id, ..)| id.eq_ignore_ascii_case(wanted))
    else {
        return Err(format!(
            "there is no voice called {wanted:?} on this computer; the voices are {}",
            VOICES.iter().map(|v| v.0).collect::<Vec<_>>().join(", ")
        ));
    };
    // A Hindi voice reads English too, and digits (D-236): "LEVEL UP!" or
    // "3... 2... 1..." on a line of its own is part of a Hindi film, and used
    // to stop the whole render. An English voice given Hindi says nothing.
    let reads = match language {
        None => true,
        Some("hi") => locale.starts_with("hi"),
        Some(_) => false,
    };
    if !reads {
        let script = language.unwrap_or("English");
        return Err(if language == Some("hi") {
            format!(
                "this line is written in Hindi, and {id} reads English. Choose {HINDI_VOICE}, or \
                 name no voice and the script chooses."
            )
        } else {
            format!(
                "this line is written in {script}, and the voices on this computer read English \
                 and Hindi. Choose a Microsoft voice for it."
            )
        });
    }
    Ok(id)
}

/// The local provider.
#[derive(Debug, Clone)]
pub struct Kokoro {
    kit: Option<Kit>,
}

impl Kokoro {
    /// The provider over this machine's kit.
    #[must_use]
    pub fn from_env() -> Self {
        Kokoro {
            kit: Kit::from_env(),
        }
    }

    /// The provider over the kit in `root`. Tests.
    #[must_use]
    pub fn at(root: impl Into<PathBuf>) -> Self {
        Kokoro {
            kit: Some(Kit::at(root)),
        }
    }

    fn remedy(&self) -> Remedy {
        Remedy::installable(
            "The voices made on this computer — Atlas, Kai, Nova and more — are not installed \
             yet. Press Install: it fetches about 850 MB once (the voice, word-timing, picture \
             and depth models, and the programs that run them) and takes a few minutes. After \
             that they need no internet and no account.",
            ID,
            self.kit
                .as_ref()
                .and_then(Kit::missing)
                .unwrap_or_else(|| "this machine has no folder for application data".to_owned()),
        )
    }
}

impl Provider for Kokoro {
    fn id(&self) -> &str {
        ID
    }

    fn availability(&self) -> Availability {
        match &self.kit {
            Some(kit) if kit.is_ready() => Availability::Ready,
            _ => Availability::Missing(self.remedy()),
        }
    }

    fn voices(&self) -> Result<Vec<Voice>, TtsError> {
        // The list is this build's, installed or not: it is what Install will
        // make available, and the window shows it beside the Install button.
        Ok(VOICES
            .iter()
            .map(|(id, locale, gender, note)| Voice {
                id: (*id).to_owned(),
                locale: (*locale).to_owned(),
                gender: (*gender).to_owned(),
                note: (*note).to_owned(),
            })
            .collect())
    }

    fn default_voice(&self) -> &str {
        DEFAULT_VOICE
    }

    fn install(&self) -> Result<String, TtsError> {
        let kit = self.kit.as_ref().ok_or_else(|| TtsError::Unavailable {
            provider: ID.to_owned(),
            detail: "this machine has no folder for application data".to_owned(),
        })?;
        kit.install().map_err(|detail| TtsError::Unavailable {
            provider: ID.to_owned(),
            detail,
        })
    }

    fn speak(
        &self,
        request: &Request<'_>,
        destination: &Path,
        cancel: &Cancel,
    ) -> Result<Spoken, TtsError> {
        let kit = match &self.kit {
            Some(kit) if kit.is_ready() => kit,
            _ => {
                return Err(TtsError::Unavailable {
                    provider: ID.to_owned(),
                    detail: self.remedy().need,
                });
            }
        };
        if request.text.trim().is_empty() {
            return Err(TtsError::BadRequest {
                provider: ID.to_owned(),
                detail: "the line is empty".to_owned(),
            });
        }
        let voice =
            voice_for(request.voice, request.text).map_err(|detail| TtsError::BadRequest {
                provider: ID.to_owned(),
                detail,
            })?;
        let speed = match request.setting("speed") {
            None => 1.0,
            Some(text) => match text.trim().parse::<f64>() {
                Ok(speed) if (0.5..=2.0).contains(&speed) => speed,
                _ => {
                    return Err(TtsError::BadRequest {
                        provider: ID.to_owned(),
                        detail: format!("speed {text:?} is not a number from 0.5 to 2.0"),
                    });
                }
            },
        };

        let script =
            destination.with_extension(format!("text-{}-{}", std::process::id(), sequence()));
        std::fs::write(&script, request.text).map_err(|source| TtsError::Io {
            path: script.clone(),
            source,
        })?;
        let speed_text = format!("{speed:.3}");
        let limit = Duration::from_secs(60)
            + Duration::from_millis(100 * request.text.chars().count() as u64);
        let mut how = String::new();
        let can_send = |p: &Path| {
            let s = p.to_string_lossy();
            !s.contains('\t') && !s.contains('\n') && !s.contains('\r')
        };
        let used_warm = if can_send(&script) && can_send(destination) {
            let req = format!(
                "speak\t{voice}\t{speed_text}\t{}\t{}",
                script.display(),
                destination.display()
            );
            kit.run_warm(&req, limit, cancel)
        } else {
            None
        };
        match used_warm {
            Some(Ok(Ok(command))) => {
                let _ = std::fs::remove_file(&script);
                how.push_str(&command);
                let bytes = std::fs::metadata(destination).map(|m| m.len()).unwrap_or(0);
                if bytes <= 44 {
                    let _ = std::fs::remove_file(destination);
                    return Err(TtsError::NoAudio {
                        provider: ID.to_owned(),
                        later: false,
                        text: opening(request.text),
                        detail: "no output".to_owned(),
                    });
                }
            }
            Some(Ok(Err(detail))) => {
                let _ = std::fs::remove_file(&script);
                let _ = std::fs::remove_file(destination);
                return Err(TtsError::NoAudio {
                    provider: ID.to_owned(),
                    later: false,
                    text: opening(request.text),
                    detail,
                });
            }
            Some(Err(error)) => {
                let _ = std::fs::remove_file(&script);
                let _ = std::fs::remove_file(destination);
                return Err(error);
            }
            None => {
                let models = kit.models();
                let threads = Slots::threads().to_string();
                let outcome = kit.run(
                    &[
                        "speak".as_ref(),
                        models.as_os_str(),
                        threads.as_ref(),
                        voice.as_ref(),
                        speed_text.as_ref(),
                        script.as_os_str(),
                        destination.as_os_str(),
                    ],
                    limit,
                    cancel,
                );
                let _ = std::fs::remove_file(&script);
                let finished = outcome.inspect_err(|_| {
                    let _ = std::fs::remove_file(destination);
                })?;
                how.push_str(&finished.command);
                let bytes = std::fs::metadata(destination).map(|m| m.len()).unwrap_or(0);
                if !finished.status.success() || bytes <= 44 {
                    let _ = std::fs::remove_file(destination);
                    return Err(TtsError::NoAudio {
                        provider: ID.to_owned(),
                        later: false,
                        text: opening(request.text),
                        detail: last_line(&finished.stderr),
                    });
                }
            }
        }
        let bytes = std::fs::metadata(destination).map(|m| m.len()).unwrap_or(0);
        // The text went in a file, so the command line names no word of it
        // (D-016) and is safe to log as it is.
        Ok(Spoken {
            bytes,
            how,
            voice: voice.to_owned(),
            attempts: 1,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The voices this module offers are the voices the helper can make: a
    /// name here with no recipe there is a voice the window lists and the
    /// render refuses.
    #[test]
    fn every_listed_voice_has_a_recipe_in_the_helper_and_back() {
        for (id, ..) in VOICES {
            assert!(
                HELPER.contains(&format!("    \"{id}\": {{")),
                "{id} has no recipe in kokoro.py"
            );
        }
        let recipes = HELPER
            .lines()
            .filter(|l| l.starts_with("    \"") && l.contains("\": {\"mix\""))
            .count();
        assert_eq!(
            recipes,
            VOICES.len(),
            "kokoro.py has a recipe this list does not offer"
        );
    }

    #[test]
    fn a_line_with_no_voice_named_gets_one_for_its_script() {
        assert_eq!(voice_for("", "He opens his eyes."), Ok("Atlas"));
        assert_eq!(voice_for("default", "He opens his eyes."), Ok("Atlas"));
        assert_eq!(voice_for("", "वह अपनी आँखें खोलता है।"), Ok("Arjun"));
        assert!(
            voice_for("", "Он открывает глаза.")
                .unwrap_err()
                .contains("Microsoft")
        );
    }

    #[test]
    fn a_named_voice_is_found_in_any_case_and_refused_for_the_wrong_script() {
        assert_eq!(voice_for("nova", "A line."), Ok("Nova"));
        assert_eq!(voice_for("KABIR", "एक पंक्ति।"), Ok("Kabir"));
        let refusal = voice_for("Atlas", "एक पंक्ति।").unwrap_err();
        assert!(refusal.contains("Arjun"), "{refusal}");
        let refusal = voice_for("Meera", "Он открывает глаза.").unwrap_err();
        assert!(refusal.contains("Microsoft"), "{refusal}");
        let refusal = voice_for("Brian", "A line.").unwrap_err();
        assert!(refusal.contains("Atlas, Kai, Nova"), "{refusal}");
    }

    /// D-236: one English line, or a count, in a film read by a Hindi voice.
    #[test]
    fn a_hindi_voice_reads_the_english_and_the_numbers_in_its_film() {
        for line in ["LEVEL UP!", "3... 2... 1...", "S-rank", "\"...\""] {
            assert_eq!(voice_for("Arjun", line), Ok("Arjun"), "{line}");
        }
    }

    /// D-236: only a line that sounds different now is asked for again.
    #[test]
    fn only_a_line_that_is_read_differently_has_a_new_reading() {
        for line in [
            "वो आया।",
            "He said नमस्ते.",
            "\"...\" He sighed.",
            "... Later.",
        ] {
            assert!(reading_of(line).is_some(), "{line}");
        }
        for line in [
            "He sighed. \"...\"",
            "\"Wait!\" he said.",
            "...what?",
            "",
            "80/100",
        ] {
            assert!(reading_of(line).is_none(), "{line}");
        }
    }

    #[test]
    fn the_answer_is_read_back_word_for_word_and_nonsense_is_refused() {
        let words =
            parse_words("# heard 2 of 2\n0.000\t0.120\tBase\n0.120\t0.400\tCity,\n").unwrap();
        assert_eq!(words.len(), 2);
        assert_eq!(words[1].text, "City,");
        assert!((words[1].start - 0.12).abs() < 1e-9);
        assert!(parse_words("0.5\t0.2\tbackwards\n").is_none());
        assert!(parse_words("NaN\t0.2\tx\n").is_none());
        assert!(parse_words("0.1\tword\n").is_none());
    }

    /// An empty kit folder is a provider that says Install, and an `align`
    /// that steps aside rather than failing the render.
    /// The helper is written once per build and replaces the ones earlier
    /// builds left, so an update does not leave a script behind for good.
    #[test]
    fn writing_the_helper_takes_the_old_ones_away() {
        let root =
            std::env::temp_dir().join(format!("spoonstill-kokoro-helper-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("a folder");
        std::fs::write(root.join("voicekit-0000000000000000.py"), "old").expect("an old helper");
        std::fs::write(root.join("notes.txt"), "kept").expect("something else");
        let kit = Kit::at(root.clone());
        let path = kit.helper().expect("written");
        assert_eq!(std::fs::read_to_string(&path).expect("read"), HELPER);
        let mut left: Vec<String> = std::fs::read_dir(&root)
            .expect("listed")
            .map(|e| e.expect("entry").file_name().to_string_lossy().into_owned())
            .collect();
        left.sort();
        let ours = path
            .file_name()
            .expect("a name")
            .to_string_lossy()
            .into_owned();
        assert_eq!(left, vec!["notes.txt".to_owned(), ours]);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn an_empty_kit_asks_to_be_installed_and_alignment_steps_aside() {
        let root =
            std::env::temp_dir().join(format!("spoonstill-kokoro-empty-{}", std::process::id()));
        let provider = Kokoro::at(&root);
        match provider.availability() {
            Availability::Missing(remedy) => {
                assert_eq!(remedy.install.as_deref(), Some(ID));
                assert!(
                    remedy.detail.contains("Python environment"),
                    "{}",
                    remedy.detail
                );
            }
            Availability::Ready => panic!("an empty folder is not a kit"),
        }
        let kit = Kit::at(&root);
        assert!(
            kit.align(&root.join("x.wav"), "Some words.", &Cancel::new())
                .unwrap()
                .is_none()
        );
        assert_eq!(provider.voices().unwrap().len(), VOICES.len());
        assert_eq!(provider.default_voice(), "Atlas");
    }

    /// Two scenes with the same line share one narration file, so two
    /// alignments of one file can run at once. Each must have files of its
    /// own: when they shared a name, one could delete the other's answer
    /// before it was read (D-232).
    #[test]
    fn two_alignments_of_one_narration_never_share_a_file() {
        let audio = Path::new("cache").join("tts-0123456789abcdef.wav");
        let (script_a, answer_a) = align_files(&audio);
        let (script_b, answer_b) = align_files(&audio);
        assert_ne!(script_a, script_b);
        assert_ne!(answer_a, answer_b);
        assert_ne!(script_a, answer_a);
        let shown = script_a.to_string_lossy().into_owned();
        assert!(
            shown.contains(&format!("align-{}-", std::process::id())) && shown.ends_with(".txt"),
            "{shown}"
        );
    }

    #[test]
    fn slots_and_threads_share_the_machine_out() {
        assert!((1..=4).contains(&Slots::count()));
        assert!((1..=2).contains(&Slots::threads()));
    }

    #[test]
    fn memory_bounds_the_warm_workers_and_never_widens_them() {
        const GB: u64 = 1024 * 1024 * 1024;
        let most = Slots::count();
        // A machine that will not say keeps the answer its cores gave.
        assert_eq!(warm_limit(None), most);
        // 8 GB affords one, and there is always one: a render on a small
        // machine is slower, never refused.
        assert_eq!(warm_limit(Some(8 * GB)), 1);
        assert_eq!(warm_limit(Some(2 * GB)), 1);
        assert_eq!(warm_limit(Some(0)), 1);
        assert_eq!(warm_limit(Some(16 * GB)), 2.min(most));
        // And no amount of memory starts more than the slots allow.
        assert_eq!(warm_limit(Some(24 * GB)), 4.min(most));
        assert_eq!(warm_limit(Some(512 * GB)), most);
    }

    #[test]
    fn warm_workers_stay_loaded_during_a_render_and_reap_on_drop() {
        let pool = WarmPool::shared();
        assert!(!pool.is_active());
        {
            let _outer = warm_for_render(None);
            assert!(pool.is_active());
            {
                let _inner = warm_for_render(None);
                assert!(pool.is_active());
            }
            assert!(pool.is_active(), "nested guards keep the pool active");
        }
        assert!(!pool.is_active(), "dropping the last guard shuts the pool");
    }
}
