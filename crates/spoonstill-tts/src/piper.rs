//! Offline voices in more languages, with Piper (D-232).
//!
//! The third provider. Kokoro ([`crate::kokoro`]) reads English and Hindi and
//! refuses the rest; Edge ([`crate::edge`]) reads everything but needs the
//! internet. Piper fills the space between: twelve voices in eight languages,
//! spoken on this computer with no account, no key and no network once they
//! are installed.
//!
//! # How it runs, and why that way
//!
//! Piper (`piper-tts`, the Open Home Foundation's maintained fork) is
//! **GPL-3.0**. spoonstill redistributes nothing under the GPL (D-062): the
//! operator's Install puts `piper-tts` into a private Python environment beside
//! `runs.csv`, from PyPI, and every line is one run of Piper's **own** program,
//! `python -I -m piper_tts`, at arm's length — the way FFmpeg is run. The only
//! Python spoonstill writes into that environment is `piper_fetch.py`, which
//! downloads the voices with the standard library and never imports Piper.
//!
//! One line is one process. Loading a voice is most of a call — measured on a
//! Ryzen 7 7700X: 0.85 s to say "Hi.", and 0.27 s a line once loaded — so a
//! process kept warm would be faster. It would also mean either importing
//! Piper into spoonstill's own script, or reading Piper's log lines to learn
//! which file holds which line. Neither is worth it yet: at six calls at once a
//! 720-line film is spoken in about six minutes, a small part of encoding it.
//!
//! # Which voices, and why these
//!
//! The Piper catalogue has 188 voices; this offers twelve, chosen on three
//! measurements made before any was listed (D-232):
//!
//! - **Licence.** Only voices whose recordings are public domain, CC0, the
//!   Unlicense or CC BY. Several of the best-known Piper voices are trained on
//!   data that is *not licensed for commercial use* (`ryan`, `alan`, the Hindi
//!   `pratham` and `priyamvada`), and a film made to be published is
//!   commercial use. CC BY voices say so in their note: credit is owed.
//! - **Intelligibility.** Every English voice read a test line that Whisper
//!   `base.en` heard back word for word.
//! - **Gender**, measured as the median pitch of that line rather than guessed
//!   from a name. A voice whose pitch does not settle it says nothing.

use std::path::{Path, PathBuf};
use std::sync::{Condvar, Mutex, OnceLock};
use std::time::Duration;

use spoonstill_media::MediaError;
use spoonstill_media::command::{Cancel, FfmpegCommand};
use spoonstill_media::tools::describe_failure;

use crate::local::{in_venv, last_line, pythons, sequence};
use crate::{Availability, Provider, Remedy, Request, Spoken, TtsError, Voice, opening};

/// The name used in `project.yaml`, on the command line and in the window.
pub const ID: &str = "piper";

/// The voice a line in Latin letters gets when nobody named one.
pub const DEFAULT_VOICE: &str = "en_US-john-medium";

/// Environment override for the kit's folder, the same shape as
/// [`crate::kokoro::KIT_ENV`]. Tests and a packaged build.
pub const KIT_ENV: &str = "SPOONSTILL_PIPER_ROOT";

/// What Install asks pip for: Piper's own package, which brings ONNX Runtime
/// and its own phonemizer data. A range, so a repair picks up a fix, bounded
/// above so a release that changes what Piper is cannot arrive on its own.
/// 1.9.2 is the version D-232 was measured with.
const PACKAGES: &[&str] = &["piper-tts>=1.9.2,<2", "certifi"];

/// The fetcher, built into this binary and written into the environment.
const FETCHER: &str = include_str!("piper_fetch.py");

/// The voice catalogue, at the commit D-232 measured. A revision rather than
/// `main`, so a voice that is changed upstream is not a voice that silently
/// changes here; the digests below would refuse it anyway, but a pinned
/// revision keeps Install working rather than failing.
const REPOSITORY: &str = "https://huggingface.co/rhasspy/piper-voices/resolve";
const REVISION: &str = "f91ed70ea42ea6cd64ed84e69e1d005dade0b9d7";

/// Pip pulls about 60 MB; the voices are about 760 MB more.
const INSTALL_TIMEOUT: Duration = Duration::from_secs(600);
const FETCH_TIMEOUT: Duration = Duration::from_secs(3600);

/// The silence after each sentence, in seconds at 1.0×. Piper puts none, so
/// a narration runs its sentences together; Kokoro's moods pause 0.25 to
/// 0.6 s, and this sits in that range.
const SENTENCE_PAUSE: f64 = 0.3;

/// A file of a voice, as the catalogue serves it.
#[derive(Debug)]
struct Pin {
    size: u64,
    sha256: &'static str,
}

/// One voice on offer.
#[derive(Debug)]
struct PiperVoice {
    /// Piper's own name for it, which is also the file's.
    id: &'static str,
    locale: &'static str,
    gender: &'static str,
    note: &'static str,
    /// The language [`spoonstill_core::language::of`] gives a line this voice
    /// can read: `None` for a voice that reads Latin letters.
    reads: Option<&'static str>,
    model: Pin,
    config: Pin,
}

/// Every voice, in the order the window lists them before it sorts.
const VOICES: &[PiperVoice] = &[
    PiperVoice {
        id: "en_US-john-medium",
        locale: "en-US",
        gender: "Male",
        note: "American English. Public-domain recordings; the default for English.",
        reads: None,
        model: Pin {
            size: 63_531_379,
            sha256: "789c6c875726e627ddee93d51d8727859abe9c091c3d141591f4b83c2072e988",
        },
        config: Pin {
            size: 4_965,
            sha256: "af60f177b6b550f3d7a302720c0fb89e7f94a82b5dca464775ef63b1c69ba09a",
        },
    },
    PiperVoice {
        id: "en_US-joe-medium",
        locale: "en-US",
        gender: "Male",
        note: "American English, a low voice. CC0 recordings.",
        reads: None,
        model: Pin {
            size: 63_221_984,
            sha256: "abf4b998e34045cbd00eaf050de2de620f81ded6eb8b85a24b022a1c2b3f08d2",
        },
        config: Pin {
            size: 6_284,
            sha256: "9b91a652090ffa8a49e36569afa9acc8ead2b3a22a950e8e6ca11914f3e85d56",
        },
    },
    PiperVoice {
        id: "en_US-mike-medium",
        locale: "en-US",
        gender: "Male",
        note: "American English. CC0 recordings.",
        reads: None,
        model: Pin {
            size: 63_221_984,
            sha256: "6876866e3dfadc7f044bc5e4fbac16c47b5a1e79eaec04e3bb0c2c6e9da8a857",
        },
        config: Pin {
            size: 6_282,
            sha256: "8c6e040667a91624501e4b30c460ef389ad3c995164788c89dd9522151ecbc4c",
        },
    },
    PiperVoice {
        id: "en_US-ljspeech-medium",
        locale: "en-US",
        gender: "Female",
        note: "American English (LJ Speech). Public-domain recordings.",
        reads: None,
        model: Pin {
            size: 63_531_379,
            sha256: "6f52a751e2349abe7a76735eb09dc1875298c77ea2342ffd2fef79ff81b87f22",
        },
        config: Pin {
            size: 4_972,
            sha256: "141d612cc0a95ed7efc1ca936b845c2364967f2e9217c5dbfcf69fc4d6c65860",
        },
    },
    PiperVoice {
        id: "en_GB-cori-medium",
        locale: "en-GB",
        gender: "Female",
        note: "British English. Recordings CC BY 4.0 (Hi-Fi TTS): credit them where you publish.",
        reads: None,
        model: Pin {
            size: 63_221_984,
            sha256: "2e0a55e140de672aa19b182602b407607bd2e6c35fc6020c0b1516053c02e995",
        },
        config: Pin {
            size: 6_354,
            sha256: "7204f5ead17759278419129290e51ebb414f09f7ac6cd0e567532592956bbbac",
        },
    },
    PiperVoice {
        id: "es_ES-davefx-medium",
        locale: "es-ES",
        gender: "Male",
        note: "Spanish (Spain). CC0 recordings.",
        reads: None,
        model: Pin {
            size: 63_221_984,
            sha256: "d2c9224e122321aac3c33343957fff4d0f465226cb74c66b0f520ca3f8c0dd07",
        },
        config: Pin {
            size: 6_175,
            sha256: "7d82d069eccca0f87963bd23c33166fe1ef6d24a6b231543931bfe692397f256",
        },
    },
    PiperVoice {
        id: "fr_FR-siwis-medium",
        locale: "fr-FR",
        gender: "Female",
        note: "French. Recordings CC BY 4.0 (SIWIS): credit them where you publish.",
        reads: None,
        model: Pin {
            size: 63_221_984,
            sha256: "b1d946fd68d0347155fa59bce0a018924abbef3c1561181db45ca463d83963ef",
        },
        config: Pin {
            size: 6_369,
            sha256: "3b3efdbcdcae930c40d8255527170ec5c87bf05e510b67f53d75fd028df40f43",
        },
    },
    PiperVoice {
        id: "de_DE-thorsten-medium",
        locale: "de-DE",
        gender: "Male",
        note: "German (Thorsten-Voice). CC0 recordings.",
        reads: None,
        model: Pin {
            size: 63_221_984,
            sha256: "fd270eb3d1ebf91d763f8a0f949b1b1bebdfefaea18c3aaf8577dd34536e064f",
        },
        config: Pin {
            size: 6_455,
            sha256: "e5bb7410dcbbcc0be6f4544f6bc66612b315ab5cb3099ec44bb46d860bc7cca9",
        },
    },
    PiperVoice {
        id: "it_IT-paola-medium",
        locale: "it-IT",
        gender: "Female",
        note: "Italian. CC0 recordings.",
        reads: None,
        model: Pin {
            size: 63_221_984,
            sha256: "f9b8658aa8c01f8280aa88488f6e7643a639b6225a81514c40440a01f6364a20",
        },
        config: Pin {
            size: 6_114,
            sha256: "10e46e8534dd2d4051f1534ba6542f189f854454acea44a6d45ff464a83260fa",
        },
    },
    PiperVoice {
        id: "pt_BR-faber-medium",
        locale: "pt-BR",
        gender: "",
        note: "Brazilian Portuguese. CC0 recordings.",
        reads: None,
        model: Pin {
            size: 63_221_984,
            sha256: "75e913eb463db0b6ac7ddf68d3e4c9ac19ace36dc3b710a81039b448352b8ffc",
        },
        config: Pin {
            size: 6_257,
            sha256: "6b6801319e5a70aa4d75c63343515f55d1cd671ecd1ac511586bc16216812261",
        },
    },
    PiperVoice {
        id: "ru_RU-dmitri-medium",
        locale: "ru-RU",
        gender: "",
        note: "Russian. CC0 recordings; the default for a line in Cyrillic.",
        reads: Some("ru"),
        model: Pin {
            size: 63_221_984,
            sha256: "9ed9941bac7373f2ec1be36627e0e71a349a59ca5522d4363fd50701db05193a",
        },
        config: Pin {
            size: 6_197,
            sha256: "c3741c9c1558fc38e902fd80d39155c32a7d019d7d17e3a43eac66b7bd3fbe09",
        },
    },
    PiperVoice {
        id: "ar_JO-clartts-medium",
        locale: "ar-JO",
        gender: "Male",
        note: "Arabic. Recordings CC BY 4.0 (ClArTTS): credit them where you publish; the \
               default for a line in Arabic script.",
        reads: Some("ar"),
        model: Pin {
            size: 63_221_984,
            sha256: "51b34b7b88800a6c76ec6e7ea9a6f968b7c8a76803ca7cf4410b0fc801bc8a09",
        },
        config: Pin {
            size: 6_064,
            sha256: "45a33261eefcb92547bda8a2dd3b3071dc3be1b55a9bdaed266a0dd2deb189bd",
        },
    },
];

impl PiperVoice {
    fn model_file(&self) -> String {
        format!("{}.onnx", self.id)
    }

    fn config_file(&self) -> String {
        format!("{}.onnx.json", self.id)
    }

    /// Where the catalogue keeps this voice: `en_US-john-medium` is
    /// `en/en_US/john/medium/`.
    fn folder(&self) -> String {
        let mut parts = self.id.splitn(3, '-');
        let locale = parts.next().unwrap_or_default();
        let name = parts.next().unwrap_or_default();
        let quality = parts.next().unwrap_or_default();
        let family = locale.split('_').next().unwrap_or_default();
        format!("{family}/{locale}/{name}/{quality}")
    }

    fn url(&self, file: &str) -> String {
        format!("{REPOSITORY}/{REVISION}/{}/{file}", self.folder())
    }
}

/// A language code as words, for a refusal an operator reads.
fn language_name(code: &str) -> &str {
    match code {
        "hi" => "Hindi",
        "bn" => "Bengali",
        "pa" => "Punjabi",
        "gu" => "Gujarati",
        "or" => "Odia",
        "ta" => "Tamil",
        "te" => "Telugu",
        "kn" => "Kannada",
        "ml" => "Malayalam",
        "si" => "Sinhala",
        "el" => "Greek",
        "ru" => "Cyrillic",
        "hy" => "Armenian",
        "he" => "Hebrew",
        "ar" => "Arabic script",
        "th" => "Thai",
        "lo" => "Lao",
        "ja" => "Japanese",
        "my" => "Burmese",
        "ka" => "Georgian",
        "am" => "Ethiopic",
        "km" => "Khmer",
        "ko" => "Korean",
        "zh" => "Chinese",
        other => other,
    }
}

/// The voice a line is spoken in, or the sentence saying why it cannot be.
///
/// The same rule as Kokoro's: with no voice named, the line's script chooses
/// one; a voice that is named is used only for a line it can read, because a
/// voice handed a script it has no phonemes for drops the words and returns
/// a take that sounds like a fault in the film rather than in the choice.
fn voice_for(requested: &str, text: &str) -> Result<&'static PiperVoice, String> {
    let language = spoonstill_core::language::of(text);
    let wanted = requested.trim();
    let default_for = |language: Option<&str>| VOICES.iter().find(|v| v.reads == language);
    if wanted.is_empty() || wanted.eq_ignore_ascii_case("default") {
        return default_for(language).ok_or_else(|| {
            let script = language.map_or("this script", language_name);
            let instead = if language == Some("hi") {
                "Choose Kokoro's voices (Arjun, Meera…) or a Microsoft voice for it."
            } else {
                "Choose a Microsoft voice for it."
            };
            format!(
                "this line is written in {script}, and the Piper voices read English, Spanish, \
                 French, German, Italian, Portuguese, Russian and Arabic. {instead}"
            )
        });
    }
    let Some(voice) = VOICES.iter().find(|v| v.id.eq_ignore_ascii_case(wanted)) else {
        return Err(format!(
            "there is no Piper voice called {wanted:?}; the voices are {}",
            VOICES.iter().map(|v| v.id).collect::<Vec<_>>().join(", ")
        ));
    };
    if voice.reads != language {
        let script = language.map_or("Latin letters", language_name);
        let instead = default_for(language)
            .map_or_else(|| "a Microsoft voice".to_owned(), |v| v.id.to_owned());
        return Err(format!(
            "this line is written in {script}, and {} cannot read it. Choose {instead}, or name \
             no voice and the script chooses.",
            voice.id
        ));
    }
    Ok(voice)
}

/// This application's Piper kit: a Python environment and the voices.
#[derive(Debug, Clone)]
pub struct Kit {
    root: PathBuf,
}

impl Kit {
    /// The kit where this machine keeps it: [`KIT_ENV`] when set, otherwise
    /// `piper/` beside `runs.csv`. `None` only on a machine with no home.
    #[must_use]
    pub fn from_env() -> Option<Kit> {
        if let Some(root) = std::env::var_os(KIT_ENV).filter(|v| !v.is_empty()) {
            return Some(Kit::at(PathBuf::from(root)));
        }
        spoonstill_state::runs::config_dir().map(|dir| Kit::at(dir.join("piper")))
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

    fn voices(&self) -> PathBuf {
        self.root.join("voices")
    }

    /// Whether Piper itself is in the environment. A pip run that was cut
    /// short leaves a Python that cannot run `-m piper_tts`, which would
    /// otherwise pass for ready and fail on every line.
    fn has_piper(&self) -> bool {
        let venv = self.venv();
        let mut places = vec![venv.join("Lib").join("site-packages")];
        if let Ok(entries) = std::fs::read_dir(venv.join("lib")) {
            places.extend(entries.flatten().map(|e| e.path().join("site-packages")));
        }
        places
            .iter()
            .any(|dir| dir.join("piper_tts").join("__main__.py").is_file())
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
        if !self.has_piper() {
            return Some(format!(
                "Piper is not installed in {}",
                self.venv().display()
            ));
        }
        for voice in VOICES {
            for (file, pin) in [
                (voice.model_file(), &voice.model),
                (voice.config_file(), &voice.config),
            ] {
                let path = self.voices().join(file);
                match std::fs::metadata(&path) {
                    Ok(meta) if meta.len() == pin.size => {}
                    Ok(meta) => {
                        return Some(format!(
                            "{} is {} bytes, not {}",
                            path.display(),
                            meta.len(),
                            pin.size
                        ));
                    }
                    Err(_) => return Some(format!("{} is missing", path.display())),
                }
            }
        }
        None
    }

    /// Every file Install fetches, one `NAME URL SIZE SHA256` line each — the
    /// one list, read by `piper_fetch.py`, so the two cannot disagree.
    fn manifest() -> String {
        let mut out = String::new();
        for voice in VOICES {
            for (file, pin) in [
                (voice.model_file(), &voice.model),
                (voice.config_file(), &voice.config),
            ] {
                out.push_str(&format!(
                    "{file}\t{}\t{}\t{}\n",
                    voice.url(&file),
                    pin.size,
                    pin.sha256
                ));
            }
        }
        out
    }

    /// Write `contents` to `name` in the kit's folder, whole or not at all.
    fn write(&self, name: &str, contents: &str) -> Result<PathBuf, String> {
        std::fs::create_dir_all(&self.root)
            .map_err(|e| format!("could not create {}: {e}", self.root.display()))?;
        let path = self.root.join(name);
        let partial = self.root.join(format!(
            "{name}.partial-{}-{}",
            std::process::id(),
            sequence()
        ));
        std::fs::write(&partial, contents)
            .and_then(|()| std::fs::rename(&partial, &path))
            .map_err(|e| {
                let _ = std::fs::remove_file(&partial);
                format!("could not write {}: {e}", path.display())
            })?;
        Ok(path)
    }

    /// The command that speaks `script` in `voice` into `output`.
    fn command(
        &self,
        voice: &PiperVoice,
        speed: f64,
        script: &Path,
        output: &Path,
    ) -> FfmpegCommand {
        let mut command = FfmpegCommand::new(self.python());
        // `-I`: Piper's imports come from its environment and nothing else —
        // not the current folder, not PYTHONPATH, not a user site.
        command
            .args(["-I", "-m", "piper_tts", "-m"])
            .arg(self.voices().join(voice.model_file()))
            .arg("-c")
            .arg(self.voices().join(voice.config_file()))
            .arg("-i")
            .arg(script)
            .arg("-f")
            .arg(output)
            // Piper's speed is the length of each sound: 1.25× is 0.8.
            .arg("--length-scale")
            .arg(format!("{:.4}", 1.0 / speed))
            // The pause keeps time with the speed, as Kokoro's does (D-226).
            .arg("--sentence-silence")
            .arg(format!("{:.3}", SENTENCE_PAUSE / speed));
        command
    }

    /// Make or repair the environment, fetch the voices, speak one word to
    /// prove it, and say what ran.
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
        // from the first Python that can install the packages.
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
                "no Python on this machine could install Piper. It needs Python 3.10 to 3.14 \
                 (python.org, or `brew install python@3.12`). Tried: {}",
                tried.join("; ")
            ));
        }

        let fetcher = self.write("piper_fetch.py", FETCHER)?;
        let manifest = self.write("voices.tsv", &Self::manifest())?;
        let mut fetch = FfmpegCommand::new(self.python());
        fetch
            .arg("-I")
            .arg(&fetcher)
            .arg("fetch")
            .arg(&manifest)
            .arg(self.voices());
        let shown = fetch.display();
        match fetch.spawn().and_then(|c| c.wait_until(FETCH_TIMEOUT)) {
            Ok(finished) if finished.status.success() => ran.push(shown),
            Ok(finished) => {
                return Err(format!(
                    "fetching the Piper voices failed: {}",
                    last_line(&finished.stderr)
                ));
            }
            Err(error) => return Err(describe_failure("python", &error)),
        }
        if let Some(what) = self.missing() {
            return Err(format!("the install finished but {what}"));
        }

        // Proved by speaking, not by the files being there: a Piper that
        // installed and cannot run is found here, once, rather than on the
        // first line of the first film.
        let script = self.root.join(format!("check-{}.txt", sequence()));
        let output = script.with_extension("wav");
        let voice = VOICES
            .iter()
            .find(|v| v.id == DEFAULT_VOICE)
            .ok_or("the default voice is not in the list")?;
        std::fs::write(&script, "Ready.")
            .map_err(|e| format!("could not write {}: {e}", script.display()))?;
        let check = self.command(voice, 1.0, &script, &output);
        let shown = check.display();
        let result = check.spawn().and_then(|c| c.wait_until(INSTALL_TIMEOUT));
        let bytes = std::fs::metadata(&output).map_or(0, |m| m.len());
        let _ = std::fs::remove_file(&script);
        let _ = std::fs::remove_file(&output);
        match result {
            Ok(finished) if finished.status.success() && bytes > WAV_HEADER => {
                ran.push(shown);
                Ok(ran.join(" && "))
            }
            Ok(finished) => Err(format!(
                "Piper installed but could not speak a test word: {}",
                last_line(&finished.stderr)
            )),
            Err(error) => Err(describe_failure("python", &error)),
        }
    }
}

/// A WAV with no samples in it is this long: Piper writes one for a line with
/// nothing it can say.
const WAV_HEADER: u64 = 44;

/// How many Piper calls run at once, machine-wide.
///
/// Every call loads a voice into ONNX Runtime, which spreads one call across
/// every core by itself — so more calls than this only queue for the same
/// cores. Measured on a 16-thread Ryzen 7 7700X, 32 lines: 0.9 lines a second
/// one at a time, 1.7 with four, 2.0 with six and 1.9 with eight. Half the
/// cores, at most six.
struct Slots {
    free: Mutex<usize>,
    returned: Condvar,
}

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

    fn count() -> usize {
        let cores = std::thread::available_parallelism().map_or(2, std::num::NonZero::get);
        (cores / 2).clamp(1, 6)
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

/// The Piper provider.
#[derive(Debug, Clone)]
pub struct Piper {
    kit: Option<Kit>,
}

impl Piper {
    /// The provider over this machine's kit.
    #[must_use]
    pub fn from_env() -> Self {
        Piper {
            kit: Kit::from_env(),
        }
    }

    /// The provider over the kit in `root`. Tests.
    #[must_use]
    pub fn at(root: impl Into<PathBuf>) -> Self {
        Piper {
            kit: Some(Kit::at(root)),
        }
    }

    fn remedy(&self) -> Remedy {
        Remedy::installable(
            "Piper's voices — English, Spanish, French, German, Italian, Portuguese, Russian and \
             Arabic — are not installed yet. Press Install: it fetches about 820 MB once (twelve \
             voices and the program that speaks them) and takes a few minutes. After that they \
             need no internet and no account.",
            ID,
            self.kit
                .as_ref()
                .and_then(Kit::missing)
                .unwrap_or_else(|| "this machine has no folder for application data".to_owned()),
        )
    }
}

impl Provider for Piper {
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
        // This build's list, installed or not: it is what Install will make
        // available, and the window shows it beside the Install button.
        Ok(VOICES
            .iter()
            .map(|v| Voice {
                id: v.id.to_owned(),
                locale: v.locale.to_owned(),
                gender: v.gender.to_owned(),
                note: v.note.to_owned(),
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
        let speed =
            parse_speed(request.setting("speed")).map_err(|detail| TtsError::BadRequest {
                provider: ID.to_owned(),
                detail,
            })?;

        // The text goes in a file, so the command line names no word of it
        // (D-016) and is safe to log as it is. Both temporaries are named the
        // way every other one in the cache is (`atomic::partial_path`), so a
        // render that was killed outright leaves files the cache knows to
        // sweep, rather than files nothing ever looks at again (D-232).
        let script = spoonstill_media::atomic::partial_path(&destination.with_extension("txt"));
        let partial = spoonstill_media::atomic::partial_path(destination);
        std::fs::write(&script, request.text).map_err(|source| TtsError::Io {
            path: script.clone(),
            source,
        })?;
        let cleanup = || {
            let _ = std::fs::remove_file(&script);
            let _ = std::fs::remove_file(&partial);
        };
        let Some(_slot) = Slots::shared().take(cancel) else {
            cleanup();
            return Err(TtsError::Cancelled {
                provider: ID.to_owned(),
            });
        };
        let limit = Duration::from_secs(60)
            + Duration::from_millis(100 * request.text.chars().count() as u64);
        let command = kit.command(voice, speed, &script, &partial);
        let finished = command
            .spawn()
            .and_then(|child| child.wait_until_cancellable_with(limit, cancel, Duration::ZERO));
        let finished = match finished {
            Ok(finished) => finished,
            Err(MediaError::Cancelled { .. }) => {
                cleanup();
                return Err(TtsError::Cancelled {
                    provider: ID.to_owned(),
                });
            }
            Err(error) => {
                cleanup();
                return Err(TtsError::Process(Box::new(error)));
            }
        };
        let bytes = std::fs::metadata(&partial).map_or(0, |m| m.len());
        if !finished.status.success() || bytes <= WAV_HEADER {
            cleanup();
            let detail = if finished.status.success() {
                "Piper found nothing it could say in this line".to_owned()
            } else {
                last_line(&finished.stderr)
            };
            return Err(TtsError::NoAudio {
                provider: ID.to_owned(),
                // A voice on this computer gives the same answer however
                // often it is asked; there is no service to wait for (D-231).
                later: false,
                text: opening(request.text),
                detail,
            });
        }
        if let Err(source) = std::fs::rename(&partial, destination) {
            cleanup();
            return Err(TtsError::Io {
                path: destination.to_path_buf(),
                source,
            });
        }
        let _ = std::fs::remove_file(&script);
        Ok(Spoken {
            bytes,
            how: finished.command,
            voice: voice.id.to_owned(),
            attempts: 1,
        })
    }
}

/// The `speed` setting: a multiple of the voice's own pace, 0.5 to 2.0, as
/// Kokoro takes it. Absent is 1.0.
fn parse_speed(setting: Option<&str>) -> Result<f64, String> {
    match setting {
        None => Ok(1.0),
        Some(text) => match text.trim().parse::<f64>() {
            Ok(speed) if (0.5..=2.0).contains(&speed) => Ok(speed),
            _ => Err(format!("speed {text:?} is not a number from 0.5 to 2.0")),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The catalogue's own path for one voice, copied from `voices.json` at
    /// the pinned revision: if the rule that builds every URL is wrong, this
    /// one is wrong too.
    #[test]
    fn a_voice_is_fetched_from_where_the_catalogue_keeps_it() {
        let john = VOICES.iter().find(|v| v.id == "en_US-john-medium").unwrap();
        assert_eq!(
            john.url(&john.model_file()),
            format!(
                "https://huggingface.co/rhasspy/piper-voices/resolve/{REVISION}/\
                 en/en_US/john/medium/en_US-john-medium.onnx"
            )
        );
        let arabic = VOICES
            .iter()
            .find(|v| v.id == "ar_JO-clartts-medium")
            .unwrap();
        assert!(
            arabic
                .url(&arabic.config_file())
                .ends_with("/ar/ar_JO/clartts/medium/ar_JO-clartts-medium.onnx.json")
        );
    }

    /// Every pin is a real digest and a plausible size, every id is Piper's
    /// own `xx_YY-name-quality` spelling with a locale that agrees with it,
    /// and none is listed twice.
    #[test]
    fn every_voice_is_pinned_and_named_the_way_piper_names_it() {
        let mut seen = std::collections::HashSet::new();
        for voice in VOICES {
            assert!(seen.insert(voice.id), "{} is listed twice", voice.id);
            assert_eq!(voice.id.split('-').count(), 3, "{}", voice.id);
            assert_eq!(
                voice.id.split('-').next().unwrap().replace('_', "-"),
                voice.locale,
                "{}",
                voice.id
            );
            for pin in [&voice.model, &voice.config] {
                assert_eq!(pin.sha256.len(), 64, "{}", voice.id);
                assert!(
                    pin.sha256
                        .chars()
                        .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()),
                    "{}",
                    voice.id
                );
            }
            assert!(voice.model.size > 10_000_000, "{}", voice.id);
            assert!(voice.config.size < 100_000, "{}", voice.id);
            assert!(
                ["Male", "Female", ""].contains(&voice.gender),
                "{}",
                voice.id
            );
        }
        assert!(VOICES.iter().any(|v| v.id == DEFAULT_VOICE));
    }

    /// The manifest the fetcher reads is the table above, line for line, in
    /// the shape the fetcher checks for.
    #[test]
    fn the_manifest_lists_every_file_once_in_the_fetchers_shape() {
        let manifest = Kit::manifest();
        let lines: Vec<&str> = manifest.lines().collect();
        assert_eq!(lines.len(), VOICES.len() * 2);
        for line in &lines {
            let fields: Vec<&str> = line.split('\t').collect();
            assert_eq!(fields.len(), 4, "{line}");
            assert!(
                !fields[0].contains('/') && !fields[0].contains('\\'),
                "{line}"
            );
            assert!(
                fields[1].starts_with("https://") && fields[1].ends_with(fields[0]),
                "{line}"
            );
            assert!(fields[2].parse::<u64>().is_ok(), "{line}");
            assert_eq!(fields[3].len(), 64, "{line}");
        }
        // And the fetcher still checks exactly that shape.
        assert!(FETCHER.contains("len(parts) != 4"));
        assert!(FETCHER.contains("len(parts[3]) != 64"));
        assert!(
            !FETCHER.contains("import piper"),
            "the fetcher must not import Piper (D-062)"
        );
    }

    #[test]
    fn a_line_with_no_voice_named_gets_one_for_its_script() {
        assert_eq!(
            voice_for("", "He opens his eyes.").unwrap().id,
            DEFAULT_VOICE
        );
        assert_eq!(
            voice_for("default", "Él abre los ojos.").unwrap().id,
            DEFAULT_VOICE
        );
        assert_eq!(
            voice_for("", "Он открывает глаза.").unwrap().id,
            "ru_RU-dmitri-medium"
        );
        assert_eq!(
            voice_for("", "فتح عينيه.").unwrap().id,
            "ar_JO-clartts-medium"
        );
        let hindi = voice_for("", "वह अपनी आँखें खोलता है।").unwrap_err();
        assert!(
            hindi.contains("Hindi") && hindi.contains("Kokoro"),
            "{hindi}"
        );
        let chinese = voice_for("", "他睁开了眼睛。").unwrap_err();
        assert!(
            chinese.contains("Chinese") && chinese.contains("Microsoft"),
            "{chinese}"
        );
    }

    #[test]
    fn a_named_voice_is_found_in_any_case_and_refused_for_the_wrong_script() {
        assert_eq!(
            voice_for("EN_GB-CORI-MEDIUM", "A line.").unwrap().id,
            "en_GB-cori-medium"
        );
        assert_eq!(
            voice_for("fr_FR-siwis-medium", "Une ligne.").unwrap().id,
            "fr_FR-siwis-medium"
        );
        let refusal = voice_for("en_US-joe-medium", "Он открывает глаза.").unwrap_err();
        assert!(refusal.contains("ru_RU-dmitri-medium"), "{refusal}");
        let refusal = voice_for("ru_RU-dmitri-medium", "A line.").unwrap_err();
        assert!(
            refusal.contains("Latin letters") && refusal.contains(DEFAULT_VOICE),
            "{refusal}"
        );
        let refusal = voice_for("Atlas", "A line.").unwrap_err();
        assert!(
            refusal.contains("no Piper voice") && refusal.contains(DEFAULT_VOICE),
            "{refusal}"
        );
    }

    #[test]
    fn speed_is_a_multiple_from_half_to_double() {
        assert_eq!(parse_speed(None), Ok(1.0));
        assert_eq!(parse_speed(Some(" 1.25 ")), Ok(1.25));
        assert!(parse_speed(Some("3")).is_err());
        assert!(parse_speed(Some("fast")).is_err());
        assert!(parse_speed(Some("NaN")).is_err());
    }

    /// Piper's speed is a length, so a faster read is a smaller number, and
    /// the pause between sentences shrinks with it.
    #[test]
    fn the_command_says_speed_as_piper_takes_it_and_names_no_word_of_the_line() {
        let kit = Kit::at("kit");
        let voice = VOICES.iter().find(|v| v.id == DEFAULT_VOICE).unwrap();
        let shown = kit
            .command(voice, 1.25, Path::new("line.txt"), Path::new("out.wav"))
            .display();
        assert!(shown.contains("--length-scale 0.8000"), "{shown}");
        assert!(shown.contains("--sentence-silence 0.240"), "{shown}");
        assert!(shown.contains("-m piper_tts"), "{shown}");
        assert!(shown.contains("en_US-john-medium.onnx.json"), "{shown}");
    }

    #[test]
    fn an_empty_kit_asks_to_be_installed_and_still_lists_its_voices() {
        let root =
            std::env::temp_dir().join(format!("spoonstill-piper-empty-{}", std::process::id()));
        let provider = Piper::at(&root);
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
        assert_eq!(provider.voices().unwrap().len(), VOICES.len());
        assert_eq!(provider.default_voice(), DEFAULT_VOICE);
        let refused = provider
            .speak(
                &Request {
                    text: "A line.",
                    voice: "default",
                    settings: &[],
                },
                &root.join("out.wav"),
                &Cancel::new(),
            )
            .unwrap_err();
        assert!(matches!(refused, TtsError::Unavailable { .. }), "{refused}");
        assert!(!refused.worth_asking_later());
    }

    /// A kit whose Python exists and whose Piper does not — a pip run cut
    /// short — is not ready, and says which.
    #[test]
    fn a_python_without_piper_is_not_a_kit() {
        let root =
            std::env::temp_dir().join(format!("spoonstill-piper-nopiper-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let python = in_venv(&root.join("venv"), "python");
        std::fs::create_dir_all(python.parent().unwrap()).unwrap();
        std::fs::write(&python, "").unwrap();
        let kit = Kit::at(&root);
        let missing = kit.missing().expect("not ready");
        assert!(missing.contains("Piper is not installed"), "{missing}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn slots_share_the_machine_out() {
        assert!((1..=6).contains(&Slots::count()));
    }
}
