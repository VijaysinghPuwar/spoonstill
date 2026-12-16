//! Making a project, and filling it — the step that used to be the operator's
//! filing job (D-080).
//!
//! ## The problem this module exists to delete
//!
//! A project is a folder, and convention mode pairs `001.jpg` with `001.wav`
//! by stem (D-050, D-056). That rule is excellent for the renderer and awful
//! for the person: their camera produced `IMG_2931.HEIC` and their recorder
//! produced `Voice 014.m4a`, so before anything could render they had to rename
//! 120 files by hand. We removed the timeline and handed back a filing job —
//! twenty to forty minutes of tedium for a sixty-scene film, which is most of
//! the time we claimed to save.
//!
//! So the convention is ours to satisfy, not theirs. The operator hands over
//! whatever they have, in whatever order the finder gave it, and this module
//! copies it in under the names the rest of the system already understands.
//!
//! ## The three rules that make it safe to press twice
//!
//! 1. **Copy, never move.** The sources are someone's photo library. A tool
//!    that empties it because the operator dropped the wrong folder is a tool
//!    they use once. Every original is left exactly where it was.
//! 2. **Never overwrite.** Numbering continues from the highest number already
//!    in the folder, so a second drop appends rather than replaces. There is no
//!    input to this module that can destroy a file.
//! 3. **Nothing unusable is an error.** A `.DS_Store`, a README, a PDF among
//!    the photos — these are skipped and *counted*, not fatal. The operator
//!    dropped a folder, not a curated list, and the answer to "one of those was
//!    a spreadsheet" is a line in the report, not a refusal to work.
//!
//! ## Pairing, and why it is positional
//!
//! Photos sort into an order; recordings sort into an order; the nth of one
//! belongs to the nth of the other. That is the only assumption available
//! without reading the audio or the image, and it is the assumption the
//! operator already made when they recorded narration for their photos in
//! order. It is also *visible* — the review grid shows every pair before a
//! frame is encoded (D-051), which is where a wrong guess gets caught.
//!
//! The sort is natural rather than lexicographic: `IMG_2.jpg` precedes
//! `IMG_10.jpg`, because the operator counts in decimal and `sort` does not.
//!
//! ## Words and recordings that arrive after their photographs
//!
//! Everything above pairs a recording with a photograph **in the same drop**.
//! Until D-217 that was the only pairing there was: a recording or a script
//! that found no photograph beside it was counted and not copied. So the
//! ordinary order of work — put the pictures in, then the narration — ended at
//! *"nothing usable in those 280 arguments"*, and the only way through was to
//! start again with everything in one drop.
//!
//! What is left over after a drop's own photographs are served is now offered
//! to **the scenes already in the project**, by the same rule in the same
//! order: by name first (`017.mp3` is scene `017`'s, and so is `17.mp3` — a
//! number is compared as a number), then by position among the scenes that
//! still have none. Rule 2 holds here too: a scene that already has a
//! recording keeps it, and the file that named it is reported, never guessed
//! onto some other scene.
//!
//! ## What this module never does
//!
//! It does not write `project.yaml`. An absent settings file is a valid project
//! and every default is already a working default (D-056), so writing one would
//! put a file in the folder that the operator did not ask for and that this
//! program is otherwise forbidden to touch. Settings arrive when someone
//! changes one.

use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};

use spoonstill_core::path_safety::without_verbatim_prefix;

use crate::import::rows::{
    AUDIO_EXTENSIONS, DEFAULT_MANIFEST, IMAGE_EXTENSIONS, POSITIONAL_TEXT_EXTENSIONS,
    TEXT_EXTENSIONS,
};

/// The smallest number of digits a scene name gets: `001`, not `1`.
///
/// Three digits sorts correctly to 999 scenes, which is above the n=500 design
/// point; past that the width grows rather than the order breaking.
const MIN_WIDTH: usize = 3;

/// What one file turned out to be.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Image,
    Audio,
    Text,
}

fn kind_of(path: &Path) -> Option<Kind> {
    let extension = path
        .extension()
        .and_then(OsStr::to_str)?
        .to_ascii_lowercase();
    if IMAGE_EXTENSIONS.contains(&extension.as_str()) {
        Some(Kind::Image)
    } else if AUDIO_EXTENSIONS.contains(&extension.as_str()) {
        Some(Kind::Audio)
    } else if TEXT_EXTENSIONS.contains(&extension.as_str()) {
        Some(Kind::Text)
    } else {
        None
    }
}

/// One file that was copied in, named both ways so the report can say what
/// became what.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Copied {
    /// Where it came from. Untouched.
    pub source: PathBuf,
    /// What it is called inside the project, relative to the root.
    pub name: String,
}

/// What a file is to the scene it joined (D-217).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JoinedAs {
    /// The scene's narration, as recorded.
    Recording,
    /// Words a voice will speak: the scene has no recording.
    Line,
    /// Words shown over a recording (D-106): the scene has one, so nothing
    /// here is spoken or billed.
    Caption,
}

/// A recording or a script that went onto a scene **already in the project**
/// (D-217).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Joined {
    /// Where it came from. Untouched.
    pub source: PathBuf,
    /// What it is called inside the project — `017.mp3`.
    pub name: String,
    /// The scene it went onto, as the folder spells it — `017`.
    pub scene: String,
    /// What it is to that scene.
    pub role: JoinedAs,
    /// Whether its own name said which scene — `017.mp3`, `17.mp3` — rather
    /// than its place among the files it arrived with. Reported because a
    /// placement by order is a guess, and the report is the only place an
    /// operator can check one.
    pub by_name: bool,
}

/// One file that was not copied, and the reason in the operator's terms.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Skipped {
    /// The file that was passed over.
    pub source: PathBuf,
    /// Why — a sentence, not a code.
    pub reason: String,
}

/// What a drop did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Ingested {
    /// Stills, in the order they became scenes.
    pub images: Vec<Copied>,
    /// Narrations, each sharing a stem with the still it paired with.
    pub audio: Vec<Copied>,
    /// Lines to speak, each sharing a stem with its still (D-050).
    pub scripts: Vec<Copied>,
    /// Files that were not media, or could not be used.
    pub skipped: Vec<Skipped>,
    /// Recordings and scripts that went onto scenes already in the project
    /// (D-217), in the order they were placed.
    pub joined: Vec<Joined>,
    /// Recordings with no photo left to pair with — in the drop, or among the
    /// scenes already in the project (D-217) — so they were not copied.
    ///
    /// This is the one mismatch worth naming: more narration than stills means
    /// the operator is missing photos, and silently dropping the tail would
    /// produce a film that ends early with no explanation.
    pub audio_without_image: usize,
    /// Scripts with no photo left to pair with, so they were not copied.
    pub script_without_image: usize,
    /// Stills that paired with neither a recording nor a script, and will hold
    /// for the project's default duration as silent scenes (D-050).
    pub image_without_audio: usize,
    /// Stills that landed on a scene already waiting for its picture (D-193),
    /// by scene name, with the waiting file they now pair with — `023.txt`.
    ///
    /// Reported because the drop itself carried no words for them, so without
    /// this every one read as *silent* — the first stress test of D-193 said
    /// "5 photos, 5 silent" over five scenes about to be spoken.
    pub filled: Vec<(String, String)>,
}

impl Ingested {
    /// Whether anything at all landed in the project.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.images.is_empty()
            && self.audio.is_empty()
            && self.scripts.is_empty()
            && self.joined.is_empty()
    }

    /// The recording that came in with this still, if one did.
    ///
    /// Matched by stem rather than by index: `audio` holds only the stills that
    /// got one, so the nth recording is not the nth still's. Getting that wrong
    /// prints a pairing the operator does not have, which is worse than
    /// printing none — the report is the only place they can check our guess.
    #[must_use]
    pub fn narration_for(&self, image: &Copied) -> Option<&Copied> {
        with_stem(&self.audio, &image.name)
    }

    /// The script that came in with this still, if one did.
    #[must_use]
    pub fn script_for(&self, image: &Copied) -> Option<&Copied> {
        with_stem(&self.scripts, &image.name)
    }

    /// The waiting line or recording this still landed on, if it filled a
    /// scene that was waiting for its picture (D-193).
    #[must_use]
    pub fn filled_for(&self, image: &Copied) -> Option<&str> {
        let stem = stem_of(Path::new(&image.name));
        self.filled
            .iter()
            .find(|(scene, _)| *scene == stem)
            .map(|(_, file)| file.as_str())
    }

    /// Scripts that will be **spoken**: the ones with no recording beside them.
    ///
    /// Since D-106 a `.txt` next to a recording is the scene's **caption**, not
    /// a line to synthesize — that is what turned a D-020 conflict into a
    /// working scene. This report counted all of them as lines to speak, so it
    /// contradicted `still validate` about the same folder and, under D-014's
    /// BYOK, **overstated the bill**.
    pub fn lines_to_speak(&self) -> impl Iterator<Item = &Copied> {
        self.scripts
            .iter()
            .filter(|script| with_stem(&self.audio, &script.name).is_none())
    }

    /// Scripts that are a caption for a recording rather than a line to speak.
    pub fn captions(&self) -> impl Iterator<Item = &Copied> {
        self.scripts
            .iter()
            .filter(|script| with_stem(&self.audio, &script.name).is_some())
    }

    /// One line, in the shape both the terminal and the window want.
    #[must_use]
    pub fn summary(&self) -> String {
        let mut parts = Vec::new();
        // "0 photos" leads a drop that brought none only when it brought
        // nothing else either. A drop of 280 recordings onto 280 scenes is not
        // a drop of no photographs that happened to do something (D-217).
        if !self.images.is_empty() || self.joined.is_empty() {
            parts.push(format!(
                "{} photo{}",
                self.images.len(),
                plural(self.images.len())
            ));
        }
        if !self.audio.is_empty() {
            parts.push(format!(
                "{} narration{} paired",
                self.audio.len(),
                plural(self.audio.len())
            ));
        }
        let spoken = self.lines_to_speak().count();
        if spoken > 0 {
            parts.push(format!("{spoken} script{} to speak", plural(spoken)));
        }
        let captions = self.captions().count();
        if captions > 0 {
            parts.push(format!("{captions} caption{}", plural(captions)));
        }
        if !self.filled.is_empty() {
            let n = self.filled.len();
            parts.push(format!(
                "{n} filling scene{} that waited for a picture",
                plural(n)
            ));
        }
        if self.image_without_audio > 0 {
            parts.push(format!("{} silent", self.image_without_audio));
        }
        // Where they went, in the two ways they can have got there (D-217).
        // A placement by order names the scene it started at, because that is
        // the half that is a guess.
        let named: Vec<&Joined> = self.joined.iter().filter(|j| j.by_name).collect();
        if !named.is_empty() {
            parts.push(format!(
                "{} added to the scene{} named for",
                counted(&named),
                if named.len() == 1 {
                    " it is"
                } else {
                    "s they are"
                }
            ));
        }
        let placed: Vec<&Joined> = self.joined.iter().filter(|j| !j.by_name).collect();
        if let Some(first) = placed.first() {
            parts.push(format!(
                "{} added in order to the scenes that had none, from scene {}",
                counted(&placed),
                first.scene
            ));
        }
        let orphans = self.audio_without_image + self.script_without_image;
        if orphans > 0 {
            parts.push(format!("{orphans} file{} with no photo", plural(orphans)));
        }
        if !self.skipped.is_empty() {
            parts.push(format!("{} skipped", self.skipped.len()));
        }
        parts.join(", ")
    }
}

/// `3 recordings, 2 scripts to speak and 1 caption`, leaving out what is not
/// there.
fn counted(joined: &[&Joined]) -> String {
    let count = |role: JoinedAs| joined.iter().filter(|j| j.role == role).count();
    let mut said = Vec::new();
    for (n, one) in [
        (count(JoinedAs::Recording), "recording"),
        (count(JoinedAs::Line), "script"),
        (count(JoinedAs::Caption), "caption"),
    ] {
        if n > 0 {
            let to_speak = if one == "script" { " to speak" } else { "" };
            said.push(format!("{n} {one}{}{to_speak}", plural(n)));
        }
    }
    match said.split_last() {
        Some((last, rest)) if !rest.is_empty() => format!("{} and {last}", rest.join(", ")),
        _ => said.join(""),
    }
}

/// The file in `pool` whose stem matches `name`'s.
fn with_stem<'a>(pool: &'a [Copied], name: &str) -> Option<&'a Copied> {
    let stem = stem_of(Path::new(name));
    pool.iter()
        .find(|candidate| stem_of(Path::new(&candidate.name)) == stem)
}

fn plural(n: usize) -> &'static str {
    if n == 1 { "" } else { "s" }
}

/// Why a folder could not be made, or filled.
#[derive(Debug)]
pub enum IngestError {
    /// The folder could not be created.
    CannotCreate {
        /// Where it was going.
        path: PathBuf,
        /// The operating system's reason.
        detail: String,
    },
    /// A project already lives there, and creating over it would mix two films.
    AlreadyAProject {
        /// The folder in question.
        path: PathBuf,
        /// How many stills are already in it.
        stills: usize,
    },
    /// The destination is not a folder we can fill.
    NotAProject {
        /// What was asked for.
        path: PathBuf,
    },
    /// A copy failed part-way. Everything before it is already in place.
    Copy {
        /// The source file.
        from: PathBuf,
        /// Where it was going.
        to: PathBuf,
        /// Which of the three things [`copy_in`] does actually failed (D-188).
        step: CopyStep,
        /// The temporary the copy is written to before it is renamed, named
        /// because on two of the three steps it is the file the system
        /// refused — and it is not the file the operator can see.
        temporary: PathBuf,
        /// The operating system's reason.
        detail: String,
    },
}

/// Which step of a copy failed (D-188).
///
/// Getting a file into a project is **three** operations, not one: read the
/// source and write a temporary beside the destination, claim the destination
/// name, rename the temporary onto it. Until this existed all three reported
/// `could not copy <source> to <destination>: <the operating system's words>`,
/// so the message named two files and neither of them need be the one that
/// was refused.
///
/// This is not hypothetical. This machine's own `runs.csv` holds four
/// consecutive `add_media` failures against an SMB share, all reading
/// `Access is denied. (os error 5)`, and nothing in the log can say whether
/// the share refused the photograph being read, the scene name being claimed,
/// or the dot-prefixed temporary — three different faults with three different
/// remedies. Finding out took a purpose-built probe and physical access to the
/// machine, which is precisely what a diagnostics log exists to avoid (D-016),
/// and it is D-091's rule about a message an operator cannot act on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CopyStep {
    /// The source could not be read.
    ReadingSource,
    /// The source reads, and the temporary beside the destination could not
    /// be written.
    ///
    /// Its own step rather than lumped in with the read, because the two are
    /// fixed in different places and `fs::copy` is one call over two files:
    /// see the probe in [`copy_in`] that tells them apart. This is also the
    /// step a share with an opinion about names beginning with a dot fails,
    /// while leaving the scene name itself perfectly writable — which is a
    /// remedy nobody would ever guess from a message naming only `001.jpeg`.
    WritingTemporary,
    /// Claiming the destination name, once the bytes are safely beside it.
    Claiming,
    /// Renaming the finished temporary onto the claimed name.
    Renaming,
}

impl std::fmt::Display for IngestError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            IngestError::CannotCreate { path, detail } => {
                write!(f, "could not create {}: {detail}", path.display())
            }
            IngestError::AlreadyAProject { path, stills } => write!(
                f,
                "{} already holds {stills} still{} — open it instead of creating it",
                path.display(),
                plural(*stills)
            ),
            IngestError::NotAProject { path } => {
                write!(f, "{} is not a folder", path.display())
            }
            IngestError::Copy {
                from,
                to,
                step,
                temporary,
                detail,
            } => {
                // The sentence an operator already knows, then the one fact
                // that tells them where to look. The temporary is named by
                // file name rather than in full: it sits beside `to`, whose
                // folder is on the line already.
                let scaffolding = temporary
                    .file_name()
                    .unwrap_or(temporary.as_os_str())
                    .to_string_lossy();
                let name = to.file_name().unwrap_or(to.as_os_str()).to_string_lossy();
                let step = match step {
                    CopyStep::ReadingSource => {
                        "the source itself could not be read, so nothing about the \
                         project folder is at fault"
                            .to_owned()
                    }
                    CopyStep::WritingTemporary => format!(
                        "the source reads, and {scaffolding} — the temporary it is \
                         copied to beside {name} — could not be written"
                    ),
                    CopyStep::Claiming => {
                        format!("the source copied, and then the name {name} could not be claimed")
                    }
                    CopyStep::Renaming => format!(
                        "the source copied, and then {scaffolding} could not be \
                         renamed onto {name}"
                    ),
                };
                write!(
                    f,
                    "could not copy {} to {}: {detail} — {step}",
                    from.display(),
                    to.display()
                )
            }
        }
    }
}

impl std::error::Error for IngestError {}

/// Make an empty project folder.
///
/// An existing *empty* folder is accepted, because "New project" pointed at a
/// folder the operator just made in the file dialog is the common case and
/// refusing it would be pedantry. An existing folder that already holds stills
/// is refused by name: that is a project, and the verb for it is open.
///
/// One thing is written inside: a starter `project.yaml` naming the motion seed
/// rule this project renders under (D-153).
///
/// **This is the one exception to "ingest writes no settings file", and it is
/// narrow on purpose.** D-013's rule is that `project.yaml` is an *input* the
/// renderer never writes to, and that still holds — nothing here ever touches
/// a file that already exists, and [`add_media`] writes none. What is
/// different about creating a project is that there is nothing to overwrite,
/// and that a folder which says nothing about its motion rule is a folder that
/// renders under the old one forever, including brand-new ones (D-140's cost,
/// permanently). Writing one line at creation is what makes the fix reach a
/// project without reaching any existing film.
///
/// It is deliberately the **fewest keys that answer a question the folder
/// cannot answer for itself**, not a template of every setting. An absent
/// setting is a valid setting (D-056), and a scaffold full of commented
/// defaults is a file an operator edits by accident. Since D-168 there is a
/// second such question — which voice — and it is written only when this
/// machine has an answer to it.
///
/// A failure to write it is not a failure to create the project: the folder is
/// real and usable, and the only consequence is that it renders under `v1`.
///
/// # Errors
///
/// [`IngestError::AlreadyAProject`] if stills are already there,
/// [`IngestError::CannotCreate`] if the folder cannot be made.
pub fn create_project(path: &Path) -> Result<PathBuf, IngestError> {
    create_project_with(path, crate::machine::load().default_voice.as_deref())
}

/// [`create_project`], with this machine's fallback voice stated rather than
/// read (D-169).
///
/// A parameter and not a lookup, for D-144's reason: every test of what a new
/// project says would otherwise depend on whether the machine running it
/// happens to have a fallback voice set, which is the kind of test that passes
/// here and fails on a colleague's laptop for a reason nobody can see.
///
/// # Errors
///
/// As [`create_project`].
fn create_project_with(path: &Path, fallback_voice: Option<&str>) -> Result<PathBuf, IngestError> {
    if path.is_dir() {
        let stills = media_in(path, Kind::Image).len();
        if stills > 0 {
            return Err(IngestError::AlreadyAProject {
                path: path.to_path_buf(),
                stills,
            });
        }
    } else {
        fs::create_dir_all(path).map_err(|e| IngestError::CannotCreate {
            path: path.to_path_buf(),
            detail: e.to_string(),
        })?;
    }
    // Not the `\\?\` form `canonicalize` returns on Windows: the render reads
    // this back as a project root, and the prefix breaks the concat join (D-142).
    let root = fs::canonicalize(path)
        .map(without_verbatim_prefix)
        .unwrap_or_else(|_| path.to_path_buf());

    // Never over an existing file, and never fatal (D-153).
    let settings = root.join(spoonstill_core::MANIFEST_FILE);
    if !settings.exists() {
        let _ = fs::write(&settings, starter_settings(fallback_voice));
    }
    Ok(root)
}

/// What a brand-new project's `project.yaml` says, and all it says (D-153,
/// D-169).
///
/// Each comment is there because the value is not one an operator would guess
/// the meaning of, and because the honest thing to say about a versioned rule
/// is that older projects are on the older one.
fn starter_settings(fallback_voice: Option<&str>) -> String {
    let mut text = String::from(
        "\
# How each scene's Ken Burns move is chosen (D-153). `v2` makes the move a
# property of the photograph, so reordering the film re-renders nothing and
# changes no other scene's motion. Projects made before this key existed have
# no `motion_seed:` line and render under `v1`, exactly as they always have.
motion_seed: v2
",
    );

    // Only when this machine has an answer. A folder that says nothing about
    // its voice is still a valid project — D-158 reads each line's own script —
    // and writing `voice: default` would be writing down the absence of a
    // decision as though it were one (D-086).
    if let Some(voice) = fallback_voice.filter(|v| crate::voice::names_a_voice(v)) {
        use std::fmt::Write as _;
        let _ = write!(
            text,
            "
# Who reads every written line (D-168, D-169). Copied from this machine's
# fallback voice at the moment this project was made, so the folder says what
# it sounds like and renders the same on a machine that has never heard of it.
# Ten parts of one film, made together, stay matched even if the machine's
# fallback changes afterwards. Edit it here; `--voice` overrides one run.
tts:
  voice: {voice}
"
        );
    }
    text
}

/// Copy media into a project folder, numbered and paired.
///
/// `sources` may name files or folders; a folder contributes the media
/// directly inside it, which is what dropping a camera's export folder onto the
/// window means. Numbering continues from whatever is already in the project,
/// so this is safe to call repeatedly.
///
/// # Errors
///
/// [`IngestError::NotAProject`] if the root is not a folder, or
/// [`IngestError::Copy`] if a file cannot be copied. A copy error stops the
/// batch; everything copied before it stays, and the project is still valid —
/// it simply has fewer scenes than the operator asked for.
pub fn add_media(root: &Path, sources: &[PathBuf]) -> Result<Ingested, IngestError> {
    if !root.is_dir() {
        return Err(IngestError::NotAProject {
            path: root.to_path_buf(),
        });
    }

    let mut report = Ingested::default();
    let (mut images, mut audio, mut scripts) = (Vec::new(), Vec::new(), Vec::new());

    for source in expand(sources, &mut report) {
        match kind_of(&source) {
            Some(Kind::Image) => images.push(source),
            Some(Kind::Audio) => audio.push(source),
            // A `.txt` beside a photo is a line to speak (D-050): the operator
            // writes the words instead of recording them, and a provider says
            // them at render time.
            Some(Kind::Text) => scripts.push(source),
            None => report.skipped.push(Skipped {
                reason: "not a photo, a recording or a script".to_owned(),
                source,
            }),
        }
    }

    images.sort_by_key(|path| natural_key(path));
    audio.sort_by_key(|path| natural_key(path));
    scripts.sort_by_key(|path| natural_key(path));

    let (narration, spare_audio) = assign(&images, audio, any_recording);
    let (lines, spare_scripts) = assign(&images, scripts, a_plain_script);

    let start = next_index(root);
    let width = MIN_WIDTH.max(digits(start + images.len().saturating_sub(1)));

    // D-217: what this drop's own photographs did not take is offered to the
    // scenes already here. Decided before anything is copied, from the folder
    // as it stands, so the answer does not depend on how far a copy got.
    //
    // Not in a project whose scenes come from a CSV: a file copied in beside
    // `scenes.csv` belongs to no row of it, and that file is the operator's to
    // edit (D-050). There the leftovers are counted exactly as they always
    // were.
    let scenes = if root.join(DEFAULT_MANIFEST).is_file() {
        Vec::new()
    } else {
        // Without the numbers this drop's photographs are about to take: a
        // line waiting at one of them (D-193) is being served by that
        // photograph and whatever came with it, not by a leftover.
        scenes_in(root, start..start + images.len())
    };
    let recordings = offer(
        &scenes,
        spare_audio,
        |scene| scene.audio.as_deref(),
        "a recording",
        any_recording,
    );
    let words = offer(
        &scenes,
        spare_scripts,
        |scene| scene.text.as_deref(),
        "its words",
        a_plain_script,
    );
    report.skipped.extend(recordings.refused);
    report.skipped.extend(words.refused);
    report.audio_without_image = recordings.spare.len();

    // A script that was left over for two different reasons: there was no still
    // for it, or it is a `.md` and this importer will not guess (D-152). Both
    // are reported, and the second says what to do about it — silence would
    // leave an operator wondering where their words went.
    for script in words.spare {
        if a_plain_script(&script) {
            report.script_without_image += 1;
        } else {
            report.skipped.push(Skipped {
                reason: "not paired with any photo by name — rename it to `.txt`, or name it \
                         after the photo it belongs to, if it is a line to speak"
                    .to_owned(),
                source: script,
            });
        }
    }

    for (offset, image) in images.iter().enumerate() {
        let stem = format!("{:0width$}", start + offset, width = width);
        // Asked before the copy: is there already a line or a recording at
        // this number — a scene waiting for its picture (D-193)?
        let waiting = if narration[offset].is_none() && lines[offset].is_none() {
            waiting_file(root, &stem)
        } else {
            None
        };
        report.images.push(copy_in(root, image, &stem)?);
        match waiting {
            Some(file) => report.filled.push((stem.clone(), file)),
            None if narration[offset].is_none() && lines[offset].is_none() => {
                report.image_without_audio += 1;
            }
            None => {}
        }
        if let Some(narration) = narration[offset].as_ref() {
            report.audio.push(copy_in(root, narration, &stem)?);
        }
        if let Some(line) = lines[offset].as_ref() {
            report.scripts.push(copy_in(root, line, &stem)?);
        }
    }

    // Recordings before scripts, because what a script *is* depends on whether
    // its scene has a recording by the time it lands (D-106): a caption if so,
    // a line to speak if not. A script reported as a line to speak beside a
    // recording that arrived in the same drop would overstate what the voice
    // service is about to be asked for — F-01, again.
    let mut recorded: Vec<usize> = Vec::new();
    for (source, at, by_name) in recordings.placed {
        let scene = &scenes[at];
        let copied = copy_in(root, &source, &scene.stem)?;
        recorded.push(at);
        report.joined.push(Joined {
            source: copied.source,
            name: copied.name,
            scene: scene.stem.clone(),
            role: JoinedAs::Recording,
            by_name,
        });
    }
    for (source, at, by_name) in words.placed {
        let scene = &scenes[at];
        let copied = copy_in(root, &source, &scene.stem)?;
        report.joined.push(Joined {
            source: copied.source,
            name: copied.name,
            scene: scene.stem.clone(),
            role: if scene.audio.is_some() || recorded.contains(&at) {
                JoinedAs::Caption
            } else {
                JoinedAs::Line
            },
            by_name,
        });
    }

    Ok(report)
}

/// A scene already in the project, as far as a late arrival is concerned
/// (D-217): what it is called, and which of its two places are taken.
#[derive(Debug)]
struct Existing {
    /// Its stem as the folder spells it — `017`, or `Shot` — which is the name
    /// a file has to take to belong to it.
    stem: String,
    /// Its recording's file name, when it has one.
    audio: Option<String>,
    /// Its script's file name, when it has one.
    text: Option<String>,
}

/// Every scene in the folder, in film order, except the numbers in `arriving`.
///
/// The folder scan's own definition, so the two cannot disagree about what a
/// scene is (`import::rows::from_convention`): files sharing a stem, folded
/// for case (D-111), are one scene if one of them is a still — or if the stem
/// is a number, which is a line waiting for its picture (D-193). A dotfile is
/// never part of one (D-203), and the order is the scan's natural order, by
/// the scan's own key.
fn scenes_in(root: &Path, arriving: std::ops::Range<usize>) -> Vec<Existing> {
    use crate::import::rows::natural_key as film_order;

    #[derive(Default)]
    struct Group {
        stem: String,
        still: bool,
        audio: Option<String>,
        text: Option<String>,
    }

    let mut names: Vec<String> = fs::read_dir(root)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_file()))
        .filter_map(|entry| entry.file_name().to_str().map(str::to_owned))
        .filter(|name| !name.starts_with('.'))
        .collect();
    // Sorted, so which of two files a scene is said to hold is the same answer
    // on every filesystem — and the same one the scan gives (D-111).
    names.sort_unstable();

    let mut groups = std::collections::BTreeMap::new();
    for name in names {
        let path = Path::new(&name);
        let (Some(stem), Some(kind)) = (path.file_stem().and_then(OsStr::to_str), kind_of(path))
        else {
            continue;
        };
        let group: &mut Group = groups
            .entry((film_order(stem), stem.to_lowercase()))
            .or_insert_with(|| Group {
                stem: stem.to_owned(),
                ..Group::default()
            });
        match kind {
            Kind::Image => group.still = true,
            Kind::Audio => {
                group.audio.get_or_insert(name);
            }
            Kind::Text => {
                group.text.get_or_insert(name);
            }
        }
    }

    groups
        .into_values()
        .filter(|group| group.still || group.stem.parse::<usize>().is_ok())
        .filter(|group| {
            group
                .stem
                .parse::<usize>()
                .map_or(true, |number| !arriving.contains(&number))
        })
        .map(|group| Existing {
            stem: group.stem,
            audio: group.audio,
            text: group.text,
        })
        .collect()
}

/// What became of the files offered to the scenes already in the project.
struct Offered {
    /// A file, the scene it goes onto (an index into the scenes offered), and
    /// whether its own name chose that scene.
    placed: Vec<(PathBuf, usize, bool)>,
    /// Files that named a scene whose place was taken.
    refused: Vec<Skipped>,
    /// Files no scene was left for, in order.
    spare: Vec<PathBuf>,
}

/// Offer leftover files of one kind to the scenes already in the project
/// (D-217): **by name first, then by position** — [`assign`]'s rule, for the
/// same reasons, against scenes instead of the drop's own stills.
///
/// `taken` says which file already holds this kind's place on a scene.
/// `holding` is how to say so: *a recording*, *its words*.
///
/// A file that names a scene whose place is taken is **refused**, and is not
/// passed on to the second pass. Its name is a statement about which scene it
/// is for; placing a second take of scene 1 on the first scene that happens
/// to be silent would put the wrong voice on a scene nobody named, in a film
/// that reports success. And nothing here can replace a file (rule 2), so
/// the recording that is already there stays.
fn offer(
    scenes: &[Existing],
    pool: Vec<PathBuf>,
    taken: fn(&Existing) -> Option<&str>,
    holding: &str,
    may_guess: fn(&Path) -> bool,
) -> Offered {
    let mut offered = Offered {
        placed: Vec::new(),
        refused: Vec::new(),
        spare: Vec::new(),
    };
    // Which file, of this drop's, has claimed each scene's place so far.
    let mut claimed: Vec<Option<String>> = vec![None; scenes.len()];
    let mut unnamed = Vec::new();

    for file in pool {
        let Some(at) = scene_named_by(scenes, &file) else {
            unnamed.push(file);
            continue;
        };
        match taken(&scenes[at]).or(claimed[at].as_deref()) {
            Some(holder) => offered.refused.push(Skipped {
                reason: format!(
                    "scene {} already has {holding}, {holder} — nothing is ever replaced, \
                     so this one was not copied",
                    scenes[at].stem
                ),
                source: file,
            }),
            None => {
                claimed[at] = Some(file_name_of(&file));
                offered.placed.push((file, at, true));
            }
        }
    }

    // What is left named no scene. Only what this caller will guess about
    // goes into the second pass (D-152); the rest is handed back.
    let (guessable, kept_back): (Vec<PathBuf>, Vec<PathBuf>) =
        unnamed.into_iter().partition(|path| may_guess(path));
    let mut free = (0..scenes.len())
        .filter(|&at| taken(&scenes[at]).is_none() && claimed[at].is_none())
        .collect::<Vec<_>>()
        .into_iter();
    for file in guessable {
        match free.next() {
            Some(at) => offered.placed.push((file, at, false)),
            None => offered.spare.push(file),
        }
    }
    offered.spare.extend(kept_back);
    offered
}

/// The scene a file's own name points at, if it points at one.
///
/// The same spelling first — `Shot.wav` is `Shot.jpg`'s whatever the case
/// (D-111). Then the same **number**: `17.mp3` and `017.mp3` both mean scene
/// `017`, because the zeros are this program's (ingest pads to three) and the
/// count is the operator's. The project that reported this kept its pictures
/// as `1.jpg` and its recordings as `001.mp3`.
fn scene_named_by(scenes: &[Existing], file: &Path) -> Option<usize> {
    let stem = file.file_stem().and_then(OsStr::to_str)?;
    let folded = stem.to_lowercase();
    scenes
        .iter()
        .position(|scene| scene.stem.to_lowercase() == folded)
        .or_else(|| {
            let number = counted_as(stem)?;
            scenes
                .iter()
                .position(|scene| counted_as(&scene.stem) == Some(number))
        })
}

/// A stem that is a count and nothing else — `017`, `17` — as that count.
///
/// Digits only, checked rather than left to `parse`, which also accepts a
/// leading `+` and would call `+17.mp3` scene seventeen's.
fn counted_as(stem: &str) -> Option<u128> {
    if stem.is_empty() || !stem.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    stem.parse().ok()
}

fn file_name_of(path: &Path) -> String {
    path.file_name()
        .unwrap_or(path.as_os_str())
        .to_string_lossy()
        .into_owned()
}

/// Decide which recording, or which script, belongs to which still.
///
/// **By stem first, then by position.** If the operator wrote
/// `IMG_2931.txt` next to `IMG_2931.HEIC` they have already stated the pairing
/// and guessing again would only be a chance to get it wrong. Whatever is left
/// over falls into the stills that matched nothing, in order — the assumption
/// from the module note, applied only where no better answer exists.
///
/// `may_guess` decides which leftovers are allowed into that second pass
/// (D-152). A `README.md` dropped in with a folder of photographs used to be
/// paired with one and **spoken** — visible in the report, billable under
/// D-014, and easy to miss.
///
/// Returns the assignment and everything that was not used, in order.
fn assign(
    images: &[PathBuf],
    pool: Vec<PathBuf>,
    may_guess: fn(&Path) -> bool,
) -> (Vec<Option<PathBuf>>, Vec<PathBuf>) {
    let mut assigned = vec![None; images.len()];
    let mut pool: Vec<Option<PathBuf>> = pool.into_iter().map(Some).collect();

    for (slot, image) in assigned.iter_mut().zip(images) {
        let stem = stem_of(image);
        if let Some(found) = pool
            .iter_mut()
            .find(|candidate| candidate.as_deref().map(stem_of) == Some(stem.clone()))
        {
            *slot = found.take();
        }
    }

    // The stem pass is over, so what is left named no still. Only files this
    // caller is willing to guess about go into the second pass; the rest are
    // handed back for the report to account for.
    let (guessable, refused): (Vec<PathBuf>, Vec<PathBuf>) =
        pool.into_iter().flatten().partition(|path| may_guess(path));

    let mut spare = guessable.into_iter();
    for slot in assigned.iter_mut().filter(|slot| slot.is_none()) {
        match spare.next() {
            Some(file) => *slot = Some(file),
            None => break,
        }
    }

    let mut left: Vec<PathBuf> = spare.collect();
    left.extend(refused);
    (assigned, left)
}

/// Whether a leftover file may be guessed into a still that did not name it.
///
/// Recordings always may: a folder of `IMG_2931.HEIC` and `take-1.wav` is the
/// ordinary case D-080 exists for. Scripts may only when they are `.txt`
/// ([`POSITIONAL_TEXT_EXTENSIONS`]).
fn any_recording(_: &Path) -> bool {
    true
}

fn a_plain_script(path: &Path) -> bool {
    path.extension()
        .and_then(OsStr::to_str)
        .is_some_and(|extension| {
            POSITIONAL_TEXT_EXTENSIONS.contains(&extension.to_ascii_lowercase().as_str())
        })
}

/// A file's stem, folded for comparison: a volume that preserves case but does
/// not distinguish it would otherwise pair `Shot.JPG` with nothing (D-052).
fn stem_of(path: &Path) -> String {
    path.file_stem()
        .and_then(OsStr::to_str)
        .unwrap_or_default()
        .to_ascii_lowercase()
}

/// Turn the dropped list into a flat list of candidate files.
///
/// Folders contribute their immediate children only. Deeper recursion would
/// mean a dropped home directory quietly enumerating a hundred thousand files,
/// and a photo folder with a `thumbnails/` subfolder importing every thumbnail
/// as a scene.
fn expand(sources: &[PathBuf], report: &mut Ingested) -> Vec<PathBuf> {
    let mut flat = Vec::new();
    for source in sources {
        if source.is_dir() {
            let mut inside: Vec<PathBuf> = fs::read_dir(source)
                .into_iter()
                .flatten()
                .flatten()
                .map(|entry| entry.path())
                .filter(|path| path.is_file())
                .collect();
            inside.sort_by_key(|path| natural_key(path));
            flat.extend(inside);
        } else if source.is_file() {
            flat.push(source.clone());
        } else {
            report.skipped.push(Skipped {
                source: source.clone(),
                reason: "no such file".to_owned(),
            });
        }
    }
    flat
}

/// Copy one file in under a scene name, keeping its extension.
pub(crate) fn copy_in(root: &Path, source: &Path, stem: &str) -> Result<Copied, IngestError> {
    let extension = source
        .extension()
        .and_then(OsStr::to_str)
        .unwrap_or_default()
        .to_ascii_lowercase();
    let name = format!("{stem}.{extension}");
    let destination = root.join(&name);

    // Copied beside the destination first, never into it (D-120). This used to
    // `create_new` the real name and then fill it, so the operator's own scene
    // file held incomplete media for the whole of the copy. Measured on a
    // FAT32 volume — an external drive, which is where video media lives — an
    // interrupted `still add` of a 400 MB photo left **232 MB at `001.jpg`**:
    // a broken scene, a consumed scene number, and something to delete by hand.
    // The copy is O(1) on APFS, so this is invisible on the developer's own
    // disk and seconds long on the operator's.
    let temporary = spoonstill_media::atomic::partial_path(&destination);
    // Each of the three steps below says which one it was (D-188). They fail
    // for different reasons and are fixed in different places, and until this
    // existed they were one sentence.
    let failed = |step: CopyStep, detail: String| IngestError::Copy {
        from: source.to_path_buf(),
        to: destination.clone(),
        step,
        temporary: temporary.clone(),
        detail,
    };

    fs::copy(source, &temporary).map_err(|e| {
        let _ = fs::remove_file(&temporary);
        // `fs::copy` is one call over two files and its error does not say
        // which one it is about. Asking costs a single syscall on a path that
        // has already failed, and it turns "one of these two" into an answer
        // — which is the difference between "your photograph is unreadable"
        // and "this folder will not accept a name beginning with a dot".
        let step = if fs::File::open(source).is_err() {
            CopyStep::ReadingSource
        } else {
            CopyStep::WritingTemporary
        };
        failed(step, e.to_string())
    })?;

    // Rule 2 of the module note: never overwrite. `create_new` is the check and
    // the claim in one syscall, so two adds cannot both take the name — and it
    // is done *after* the copy, so the name is claimed for as long as it takes
    // to rename rather than for as long as it takes to copy.
    let claim = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&destination);
    let claimed = match claim {
        Ok(handle) => handle,
        Err(e) => {
            let _ = fs::remove_file(&temporary);
            return Err(failed(
                CopyStep::Claiming,
                if e.kind() == std::io::ErrorKind::AlreadyExists {
                    "a file of that name is already in the project".to_owned()
                } else {
                    e.to_string()
                },
            ));
        }
    };
    // The claim is a *name reservation*, and an `if let Err(..)` on the
    // `Result` leaves the `Ok(File)` alive to the end of the function — so
    // the rename below used to replace a path this process still had open for
    // writing. Proven open rather than assumed: opening the destination with
    // a share mode of zero while `copy_in` held it is refused. NTFS and the
    // SMB share measured here both rename over it regardless, because Rust
    // opens with `FILE_SHARE_DELETE` — so this is a latent hazard on any
    // filesystem that does not honour that, not a defect anything here
    // reproduces. Closing it costs one line and is what the comment above
    // always claimed was happening.
    drop(claimed);

    // Over our own empty claim, which `rename` replaces atomically (D-119).
    if let Err(e) = fs::rename(&temporary, &destination) {
        let _ = fs::remove_file(&temporary);
        let _ = fs::remove_file(&destination);
        return Err(failed(CopyStep::Renaming, e.to_string()));
    }

    Ok(Copied {
        source: source.to_path_buf(),
        name,
    })
}

/// The line or recording already in the project at `stem`, if there is one —
/// which, where no still shares it, is a scene waiting for its picture.
fn waiting_file(root: &Path, stem: &str) -> Option<String> {
    let mut found: Vec<String> = fs::read_dir(root)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.is_file())
        .filter(|path| path.file_stem().and_then(OsStr::to_str) == Some(stem))
        .filter(|path| matches!(kind_of(path), Some(Kind::Audio | Kind::Text)))
        .filter_map(|path| path.file_name().and_then(OsStr::to_str).map(str::to_owned))
        .collect();
    found.sort();
    found.into_iter().next()
}

/// Every file of one kind directly inside a folder.
fn media_in(root: &Path, wanted: Kind) -> Vec<PathBuf> {
    fs::read_dir(root)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.is_file() && kind_of(path) == Some(wanted))
        .collect()
}

/// The number a new scene gets: one past the highest already there.
///
/// Folders whose stills are named `opening`/`middle` rather than numerically
/// start at 1, which is correct — those pair by their own stems and the numbers
/// we add never collide with them.
fn next_index(root: &Path) -> usize {
    media_in(root, Kind::Image)
        .iter()
        .filter_map(|path| path.file_stem().and_then(OsStr::to_str))
        .filter_map(|stem| stem.parse::<usize>().ok())
        .max()
        .map_or(1, |highest| highest + 1)
}

fn digits(n: usize) -> usize {
    n.to_string().len()
}

/// A sort key that counts the way the operator counts.
///
/// `IMG_2` before `IMG_10`: runs of digits compare as numbers, everything else
/// compares as lowercased text. Returned as an owned key so the comparison
/// itself is a plain `Vec` compare — n=500 sorts once, and clarity is worth
/// more here than allocation.
fn natural_key(path: &Path) -> Vec<Chunk> {
    let name = path
        .file_name()
        .and_then(OsStr::to_str)
        .unwrap_or_default()
        .to_ascii_lowercase();

    let mut chunks = Vec::new();
    let mut rest = name.as_str();
    while !rest.is_empty() {
        let digit = rest.starts_with(|c: char| c.is_ascii_digit());
        let end = rest
            .find(|c: char| c.is_ascii_digit() != digit)
            .unwrap_or(rest.len());
        let (head, tail) = rest.split_at(end);
        chunks.push(if digit {
            // A number longer than u128 is not a counter, it is a hash; compare
            // it as text rather than saturating every such name to one value.
            head.parse::<u128>()
                .map_or_else(|_| Chunk::Text(head.to_owned()), Chunk::Number)
        } else {
            Chunk::Text(head.to_owned())
        });
        rest = tail;
    }
    chunks
}

/// One run of a natural sort key. Numbers sort before text at the same
/// position, which only decides `1a` vs `a1` and needs no better reason.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum Chunk {
    Number(u128),
    Text(String),
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A scratch folder that cleans up after itself.
    struct Temp(PathBuf);

    impl Temp {
        fn new(tag: &str) -> Temp {
            let path = std::env::temp_dir()
                .join(format!("spoonstill-ingest-{tag}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).expect("a temp folder");
            Temp(path)
        }

        fn file(&self, name: &str, bytes: &[u8]) -> PathBuf {
            let path = self.0.join(name);
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent).expect("a parent folder");
            }
            fs::write(&path, bytes).expect("a temp file");
            path
        }

        /// The **media** a drop put in the folder.
        ///
        /// `project.yaml` is excluded because `create_project` writes one
        /// (D-153) and every test here is about what a *drop* did.
        /// `a_new_project_declares_the_motion_seed_rule` is the one that
        /// asserts the settings file itself.
        fn names(&self, sub: &str) -> Vec<String> {
            let mut names: Vec<String> = fs::read_dir(self.0.join(sub))
                .expect("the folder")
                .flatten()
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .filter(|name| name != spoonstill_core::MANIFEST_FILE)
                .collect();
            names.sort();
            names
        }
    }

    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn copied(name: &str) -> Copied {
        Copied {
            source: PathBuf::from(name),
            name: name.to_owned(),
        }
    }

    /// D-193. Photos dropped onto a project whose next scenes are lines
    /// waiting for pictures fill them, and the report says so — the first
    /// stress test of D-193 printed "5 photos, 5 silent" over five scenes
    /// about to be spoken.
    #[test]
    fn photos_that_fill_waiting_scenes_are_not_reported_as_silent() {
        let project = Temp::new("filled");
        project.file("p/001.jpeg", b"x");
        project.file("p/001.txt", b"one");
        project.file("p/002.txt", b"waiting line");
        project.file("p/003.mp3", b"waiting take");
        let a = project.file("in/flow-a.jpeg", b"a");
        let b = project.file("in/flow-b.jpeg", b"b");
        let c = project.file("in/flow-c.jpeg", b"c");

        let report = add_media(&project.0.join("p"), &[a, b, c]).expect("adds");

        assert_eq!(
            report.filled,
            vec![
                ("002".to_owned(), "002.txt".to_owned()),
                ("003".to_owned(), "003.mp3".to_owned())
            ]
        );
        assert_eq!(report.image_without_audio, 1, "only 004 is silent");
        assert_eq!(report.filled_for(&report.images[0]), Some("002.txt"));
        let summary = report.summary();
        assert!(summary.contains("2 filling scenes"), "{summary}");
        assert!(summary.contains("1 silent"), "{summary}");
        assert_eq!(
            fs::read_to_string(project.0.join("p/002.txt")).expect("kept"),
            "waiting line"
        );
    }

    /// D-217, as it was reported: the pictures were put in first — they became
    /// `001.jpg` … — and the recordings afterwards, named `001.mp3` …. Every
    /// one was refused as "no photo left to pair with", because pairing only
    /// ever looked at the photographs in the same drop.
    #[test]
    fn recordings_added_after_the_photos_go_onto_the_scenes_they_name() {
        let temp = Temp::new("late-audio");
        let root = temp.0.join("p");
        for n in ["001", "002", "003"] {
            temp.file(&format!("p/{n}.jpg"), b"j");
        }
        let takes = vec![
            temp.file("in/001.mp3", b"one"),
            temp.file("in/002.mp3", b"two"),
            temp.file("in/003.mp3", b"three"),
        ];

        let report = add_media(&root, &takes).expect("adds");

        assert!(!report.is_empty(), "a drop that did something is not empty");
        assert_eq!(report.audio_without_image, 0);
        assert_eq!(
            temp.names("p"),
            [
                "001.jpg", "001.mp3", "002.jpg", "002.mp3", "003.jpg", "003.mp3"
            ]
        );
        assert_eq!(
            fs::read(root.join("002.mp3")).expect("copied"),
            b"two",
            "each recording is on the scene its own name says"
        );
        assert!(
            report
                .joined
                .iter()
                .all(|j| j.by_name && j.role == JoinedAs::Recording),
            "{:?}",
            report.joined
        );
        assert_eq!(
            report.summary(),
            "3 recordings added to the scenes they are named for"
        );
        assert!(
            takes.iter().all(|take| take.is_file()),
            "copied, never moved"
        );
    }

    /// D-217. The zeros are ours and the count is the operator's: the project
    /// that reported this kept its pictures as `1.jpg` and its recordings as
    /// `001.mp3`, and the reverse is as likely.
    #[test]
    fn a_number_names_its_scene_however_many_zeros_it_is_written_with() {
        let temp = Temp::new("late-number");
        temp.file("p/007.jpg", b"j");
        temp.file("p/012.jpg", b"j");
        let seven = temp.file("in/7.mp3", b"seven");
        let twelve = temp.file("in/0012.txt", b"twelve");

        let report = add_media(&temp.0.join("p"), &[seven, twelve]).expect("adds");

        assert_eq!(
            temp.names("p"),
            ["007.jpg", "007.mp3", "012.jpg", "012.txt"]
        );
        assert!(
            report.joined.iter().all(|j| j.by_name),
            "{:?}",
            report.joined
        );
        // `+7` parses as seven in Rust and is not a count anyone wrote.
        assert_eq!(counted_as("+7"), None);
        assert_eq!(counted_as("007"), counted_as("7"));
    }

    /// D-217, and rule 2 of the module note: nothing here can replace a file.
    /// A second take of a scene that has one is reported against that scene —
    /// and is **not** passed on to be guessed onto the next silent scene, which
    /// would put the wrong voice on a scene nobody named.
    #[test]
    fn a_scene_that_has_a_recording_keeps_it_and_the_newcomer_is_not_guessed_elsewhere() {
        let temp = Temp::new("late-taken");
        temp.file("p/001.jpg", b"j");
        temp.file("p/001.wav", b"the first take");
        temp.file("p/002.jpg", b"j");
        let retake = temp.file("in/001.mp3", b"a second take");

        let report = add_media(&temp.0.join("p"), &[retake]).expect("adds");

        assert_eq!(temp.names("p"), ["001.jpg", "001.wav", "002.jpg"]);
        assert_eq!(
            fs::read(temp.0.join("p/001.wav")).expect("kept"),
            b"the first take"
        );
        assert!(report.joined.is_empty(), "{:?}", report.joined);
        assert_eq!(report.skipped.len(), 1, "{:?}", report.skipped);
        let said = &report.skipped[0].reason;
        assert!(
            said.contains("scene 001") && said.contains("001.wav"),
            "the reason names the scene and what holds it: {said}"
        );
    }

    /// D-217. Two files in one drop that both mean scene 1 cannot both have
    /// it; the second says which file got there first.
    #[test]
    fn two_files_naming_one_scene_do_not_both_land_on_it() {
        let temp = Temp::new("late-twice");
        temp.file("p/001.jpg", b"j");
        let a = temp.file("in/001.mp3", b"a");
        let b = temp.file("in/1.wav", b"b");

        let report = add_media(&temp.0.join("p"), &[a, b]).expect("adds");

        assert_eq!(report.joined.len(), 1, "{:?}", report.joined);
        assert_eq!(report.skipped.len(), 1, "{:?}", report.skipped);
        assert_eq!(temp.names("p").len(), 2, "{:?}", temp.names("p"));
    }

    /// D-217. A recorder names its files `Voice 014.m4a`; that is D-080's
    /// ordinary case and it has to work after the photographs are in as well
    /// as with them. Placed in order on the scenes that have none — and said
    /// to be, because it is a guess.
    #[test]
    fn recordings_that_name_no_scene_fill_the_scenes_that_have_none_in_order() {
        let temp = Temp::new("late-order");
        temp.file("p/001.jpg", b"j");
        temp.file("p/001.wav", b"already narrated");
        temp.file("p/002.jpg", b"j");
        temp.file("p/003.jpg", b"j");
        let a = temp.file("in/Voice 014.m4a", b"a");
        let b = temp.file("in/Voice 015.m4a", b"b");
        let c = temp.file("in/Voice 016.m4a", b"c");

        let report = add_media(&temp.0.join("p"), &[c, a, b]).expect("adds");

        assert_eq!(
            fs::read(temp.0.join("p/002.m4a")).expect("first free"),
            b"a"
        );
        assert_eq!(fs::read(temp.0.join("p/003.m4a")).expect("second"), b"b");
        assert!(
            report.joined.iter().all(|j| !j.by_name),
            "{:?}",
            report.joined
        );
        assert_eq!(report.audio_without_image, 1, "the third had no scene left");
        let summary = report.summary();
        assert!(
            summary.contains(
                "2 recordings added in order to the scenes that had none, from scene 002"
            ),
            "{summary}"
        );
        assert!(summary.contains("1 file with no photo"), "{summary}");
    }

    /// D-217 with D-106 and F-01: what a script is depends on whether its
    /// scene has a recording by the time it lands. Beside one it is a caption
    /// and nothing is spoken — including a recording that arrived in the same
    /// drop, which is the order this was first written to get wrong.
    #[test]
    fn a_late_script_is_a_caption_beside_a_recording_and_a_line_to_speak_without_one() {
        let temp = Temp::new("late-words");
        temp.file("p/001.jpg", b"j");
        temp.file("p/001.mp3", b"recorded earlier");
        temp.file("p/002.jpg", b"j");
        temp.file("p/003.jpg", b"j");
        let sources = vec![
            temp.file("in/001.txt", b"one"),
            temp.file("in/002.txt", b"two"),
            temp.file("in/002.mp3", b"recorded now"),
            temp.file("in/003.txt", b"three"),
        ];

        let report = add_media(&temp.0.join("p"), &sources).expect("adds");

        let role = |name: &str| {
            report
                .joined
                .iter()
                .find(|j| j.name == name)
                .unwrap_or_else(|| panic!("{name} was not added: {:?}", report.joined))
                .role
        };
        assert_eq!(role("001.txt"), JoinedAs::Caption);
        assert_eq!(role("002.txt"), JoinedAs::Caption);
        assert_eq!(role("002.mp3"), JoinedAs::Recording);
        assert_eq!(role("003.txt"), JoinedAs::Line);
        assert_eq!(
            report.summary(),
            "1 recording, 1 script to speak and 2 captions added to the scenes they are named for"
        );
    }

    /// D-217 keeps D-152: a `.md` is words when its name says whose, and is
    /// never guessed onto a scene. The `README.md` that comes along with a
    /// folder of recordings is not scene 1's narration.
    #[test]
    fn a_markdown_file_is_never_guessed_onto_a_scene_that_is_already_there() {
        let temp = Temp::new("late-md");
        temp.file("p/001.jpg", b"j");
        temp.file("p/002.jpg", b"j");
        let readme = temp.file("in/README.md", b"# notes");
        let named = temp.file("in/002.md", b"The second scene.");

        let report = add_media(&temp.0.join("p"), &[readme, named]).expect("adds");

        assert_eq!(temp.names("p"), ["001.jpg", "002.jpg", "002.md"]);
        assert_eq!(report.skipped.len(), 1, "{:?}", report.skipped);
        assert!(report.skipped[0].reason.contains(".txt"));
    }

    /// D-217 with D-193: a line waiting for its picture is a scene, and its
    /// recording can arrive before its picture does.
    #[test]
    fn a_recording_can_join_a_line_that_is_still_waiting_for_its_picture() {
        let temp = Temp::new("late-waiting");
        temp.file("p/001.txt", b"a line, no picture yet");
        let take = temp.file("in/001.mp3", b"take");

        let report = add_media(&temp.0.join("p"), &[take]).expect("adds");

        assert_eq!(temp.names("p"), ["001.mp3", "001.txt"]);
        assert_eq!(report.joined.len(), 1);
    }

    /// D-217. A photograph in this drop that fills a waiting scene brings its
    /// own recording to that number, so a leftover must not be aimed there
    /// too: the two copies would claim one name and the whole drop would stop
    /// on "a file of that name is already in the project".
    #[test]
    fn a_leftover_is_not_aimed_at_a_number_this_drops_photograph_is_taking() {
        let temp = Temp::new("late-arriving");
        temp.file("p/001.jpg", b"j");
        temp.file("p/001.wav", b"narrated");
        temp.file("p/002.txt", b"waiting for its picture");
        let photo = temp.file("in/photo.jpg", b"j");
        let first = temp.file("in/take-1.wav", b"1");
        let second = temp.file("in/take-2.wav", b"2");

        let report = add_media(&temp.0.join("p"), &[photo, first, second])
            .expect("the drop does not collide with itself");

        assert_eq!(
            temp.names("p"),
            ["001.jpg", "001.wav", "002.jpg", "002.txt", "002.wav"]
        );
        assert_eq!(
            fs::read(temp.0.join("p/002.wav")).expect("the photo's own"),
            b"1"
        );
        assert_eq!(
            report.audio_without_image, 1,
            "the second had nowhere to go"
        );
    }

    /// D-217 stops at a manifest. A project whose scenes come from
    /// `scenes.csv` is not one where a file's name puts it on a scene (D-050),
    /// so leftovers there are counted, as they always were, and not copied.
    #[test]
    fn a_manifest_project_is_not_given_files_its_csv_does_not_name() {
        let temp = Temp::new("late-manifest");
        temp.file("p/001.jpg", b"j");
        temp.file("p/scenes.csv", b"image\n001.jpg\n");
        let take = temp.file("in/001.mp3", b"take");

        let report = add_media(&temp.0.join("p"), &[take]).expect("adds");

        assert!(report.joined.is_empty(), "{:?}", report.joined);
        assert_eq!(report.audio_without_image, 1);
        assert_eq!(temp.names("p"), ["001.jpg", "scenes.csv"]);
    }

    /// D-217. "The nth scene that has none" has to be the scan's nth: the
    /// order here is `import::rows`' own key, where `scene2` precedes
    /// `scene10` and a number precedes a word.
    #[test]
    fn scenes_are_offered_in_the_order_the_film_plays_them() {
        let temp = Temp::new("late-film-order");
        for name in ["scene10.jpg", "scene2.jpg", "intro.jpg", "003.jpg"] {
            temp.file(&format!("p/{name}"), b"j");
        }

        let order: Vec<String> = scenes_in(&temp.0.join("p"), 0..0)
            .into_iter()
            .map(|scene| scene.stem)
            .collect();

        assert_eq!(order, ["003", "intro", "scene2", "scene10"]);
    }

    /// D-152, the reported case: a folder of photographs almost always holds a
    /// `README.md`, and it used to be paired with one of them positionally and
    /// **spoken** — visible in the report, billable under D-014, easy to miss.
    #[test]
    fn a_readme_dropped_in_with_photographs_is_not_spoken() {
        let source = Temp::new("readme-source");
        let a = source.file("photo-a.jpg", b"jpeg");
        let b = source.file("photo-b.jpg", b"jpeg");
        let readme = source.file("README.md", b"# spoonstill\n");
        let project = Temp::new("readme-project");

        let report = add_media(&project.0, &[a, b, readme]).expect("it imports");

        assert!(
            report.scripts.is_empty(),
            "the README became a line to speak: {:?}",
            report.scripts
        );
        assert_eq!(report.image_without_audio, 2, "both stills are silent");
        assert_eq!(report.skipped.len(), 1, "{:?}", report.skipped);
        let said = &report.skipped[0].reason;
        assert!(said.contains(".txt"), "the reason says what to do: {said}");
    }

    /// The other half, and the reason `md` was not simply removed from the
    /// list: a `.md` whose stem names a still is a statement of intent, and
    /// projects made by earlier builds contain exactly that.
    #[test]
    fn a_markdown_file_that_names_its_still_is_still_narration() {
        let source = Temp::new("named-md-source");
        let image = source.file("scene.jpg", b"jpeg");
        let words = source.file("scene.md", b"The words for this scene.");
        let project = Temp::new("named-md-project");

        let report = add_media(&project.0, &[image, words]).expect("it imports");

        assert_eq!(report.scripts.len(), 1, "{:?}", report.skipped);
        assert_eq!(report.scripts[0].name, "001.md");
        assert!(report.skipped.is_empty(), "{:?}", report.skipped);
    }

    /// And a `.txt` is still guessed into a still that did not name it, which
    /// is the case D-080 exists for and must not be traded away.
    #[test]
    fn a_plain_script_is_still_paired_by_position() {
        let source = Temp::new("positional-source");
        let image = source.file("IMG_2931.HEIC", b"heic");
        let words = source.file("opening line.txt", b"Spoken over the first still.");
        let project = Temp::new("positional-project");

        let report = add_media(&project.0, &[image, words]).expect("it imports");

        assert_eq!(report.scripts.len(), 1, "{:?}", report.skipped);
        assert_eq!(report.scripts[0].name, "001.txt");
    }

    /// F-01. A `.txt` beside a recording is that scene's **caption** since
    /// D-106, not a line to synthesize — so counting it as one contradicted
    /// `still validate` about the same folder and, under D-014's BYOK,
    /// overstated the bill.
    #[test]
    fn a_script_beside_a_recording_is_a_caption_and_not_a_line_to_speak() {
        let report = Ingested {
            images: vec![copied("001.jpg"), copied("002.jpg"), copied("003.jpg")],
            audio: vec![copied("001.wav")],
            scripts: vec![copied("001.txt"), copied("002.txt")],
            image_without_audio: 1,
            ..Ingested::default()
        };

        assert_eq!(
            report.lines_to_speak().count(),
            1,
            "only 002 has no recording"
        );
        assert_eq!(report.captions().count(), 1, "001.txt captions 001.wav");
        let summary = report.summary();
        assert!(summary.contains("1 script to speak"), "{summary}");
        assert!(summary.contains("1 caption"), "{summary}");
        assert!(!summary.contains("2 scripts to speak"), "{summary}");
    }

    #[test]
    fn photos_and_recordings_pair_by_position_under_numbered_names() {
        let temp = Temp::new("pair");
        let root = create_project(&temp.0.join("film")).expect("a new project");
        let sources = vec![
            temp.file("IMG_10.jpg", b"j"),
            temp.file("IMG_2.jpg", b"j"),
            temp.file("Voice 2.m4a", b"a"),
            temp.file("Voice 10.m4a", b"a"),
        ];

        let report = add_media(&root, &sources).expect("the drop");

        // Natural order, so IMG_2 is scene 001 and IMG_10 is scene 002 — and
        // each keeps the recording that sorted to the same place.
        assert_eq!(
            temp.names("film"),
            ["001.jpg", "001.m4a", "002.jpg", "002.m4a"]
        );
        assert_eq!(report.images[0].source, temp.0.join("IMG_2.jpg"));
        assert_eq!(report.images[0].name, "001.jpg");
        assert_eq!(report.audio[0].source, temp.0.join("Voice 2.m4a"));
        assert_eq!(report.image_without_audio, 0);
        assert_eq!(report.audio_without_image, 0);
    }

    #[test]
    fn the_originals_are_copied_and_never_moved() {
        let temp = Temp::new("copy");
        let root = create_project(&temp.0.join("film")).expect("a new project");
        let source = temp.file("holiday.png", b"pixels");

        add_media(&root, std::slice::from_ref(&source)).expect("the drop");

        assert!(
            source.is_file(),
            "the operator's own file must still be there"
        );
        assert_eq!(fs::read(root.join("001.png")).expect("the copy"), b"pixels");
    }

    #[test]
    fn a_second_drop_appends_rather_than_overwriting() {
        let temp = Temp::new("append");
        let root = create_project(&temp.0.join("film")).expect("a new project");

        add_media(&root, &[temp.file("a.jpg", b"1")]).expect("first drop");
        let second = add_media(&root, &[temp.file("b.jpg", b"2")]).expect("second drop");

        assert_eq!(second.images[0].name, "002.jpg");
        assert_eq!(temp.names("film"), ["001.jpg", "002.jpg"]);
        assert_eq!(fs::read(root.join("001.jpg")).expect("the first"), b"1");
    }

    #[test]
    fn more_photos_than_recordings_leaves_silent_scenes() {
        let temp = Temp::new("silent");
        let root = create_project(&temp.0.join("film")).expect("a new project");
        let sources = vec![
            temp.file("1.jpg", b"j"),
            temp.file("2.jpg", b"j"),
            temp.file("3.jpg", b"j"),
            temp.file("only.wav", b"a"),
        ];

        let report = add_media(&root, &sources).expect("the drop");

        assert_eq!(report.image_without_audio, 2);
        assert_eq!(report.audio.len(), 1);
        assert_eq!(
            temp.names("film"),
            ["001.jpg", "001.wav", "002.jpg", "003.jpg"]
        );
    }

    /// The mismatch that means "you are missing photos", reported rather than
    /// silently truncating the film.
    #[test]
    fn more_recordings_than_photos_is_counted_and_not_copied() {
        let temp = Temp::new("orphan");
        let root = create_project(&temp.0.join("film")).expect("a new project");
        let sources = vec![
            temp.file("1.jpg", b"j"),
            temp.file("1.wav", b"a"),
            temp.file("2.wav", b"a"),
        ];

        let report = add_media(&root, &sources).expect("the drop");

        assert_eq!(report.audio_without_image, 1);
        assert_eq!(temp.names("film"), ["001.jpg", "001.wav"]);
    }

    #[test]
    fn a_dropped_folder_contributes_the_media_inside_it() {
        let temp = Temp::new("folder");
        let root = create_project(&temp.0.join("film")).expect("a new project");
        temp.file("export/one.jpg", b"j");
        temp.file("export/two.jpg", b"j");
        temp.file("export/notes.pdf", b"p");
        temp.file("export/thumbs/small.jpg", b"j");

        let report = add_media(&root, &[temp.0.join("export")]).expect("the drop");

        assert_eq!(
            report.images.len(),
            2,
            "the subfolder is not descended into"
        );
        assert_eq!(report.skipped.len(), 1);
        assert!(report.skipped[0].reason.contains("not a photo"));
    }

    #[test]
    fn junk_is_skipped_by_name_rather_than_refused() {
        let temp = Temp::new("junk");
        let root = create_project(&temp.0.join("film")).expect("a new project");
        let sources = vec![
            temp.file("good.jpg", b"j"),
            temp.file(".DS_Store", b"x"),
            temp.file("script.txt", b"hello"),
            temp.0.join("gone.jpg"),
        ];

        let report = add_media(&root, &sources).expect("the drop");

        assert_eq!(report.images.len(), 1);
        assert_eq!(report.scripts.len(), 1, "a script is media, not junk");
        assert_eq!(report.skipped.len(), 2);
        assert!(
            report
                .skipped
                .iter()
                .any(|s| s.reason.contains("no such file")),
            "a named file that is not there is reported, not fatal"
        );
    }

    /// The pairing the operator stated themselves, honoured before the one we
    /// would have guessed.
    #[test]
    fn a_script_named_after_its_photo_pairs_with_that_photo() {
        let temp = Temp::new("stem");
        let root = create_project(&temp.0.join("film")).expect("a new project");
        let sources = vec![
            temp.file("IMG_2931.jpg", b"j"),
            temp.file("IMG_2930.jpg", b"j"),
            // Named for the *second* photo in sort order, not the first.
            temp.file("IMG_2931.txt", b"the words"),
        ];

        let report = add_media(&root, &sources).expect("the drop");

        assert_eq!(report.images[1].name, "002.jpg");
        assert_eq!(report.scripts[0].name, "002.txt");
        assert_eq!(
            fs::read_to_string(root.join("002.txt")).expect("the script"),
            "the words"
        );
        assert_eq!(report.image_without_audio, 1, "only 001 is silent");
    }

    /// The bug this method exists to prevent: `audio` holds only the stills
    /// that got one, so indexing it by scene number pairs the wrong files in
    /// the report.
    #[test]
    fn the_report_pairs_by_stem_and_not_by_position() {
        let temp = Temp::new("report");
        let root = create_project(&temp.0.join("film")).expect("a new project");
        let sources = vec![
            temp.file("a.jpg", b"j"),
            temp.file("b.jpg", b"j"),
            temp.file("c.jpg", b"j"),
            temp.file("b.wav", b"a"),
        ];

        let report = add_media(&root, &sources).expect("the drop");

        assert_eq!(report.images[1].name, "002.jpg");
        assert_eq!(
            report
                .narration_for(&report.images[1])
                .map(|c| c.name.as_str()),
            Some("002.wav")
        );
        assert!(report.narration_for(&report.images[0]).is_none());
        assert!(report.narration_for(&report.images[2]).is_none());
    }

    #[test]
    fn a_photo_can_arrive_with_both_a_recording_and_a_script() {
        let temp = Temp::new("both");
        let root = create_project(&temp.0.join("film")).expect("a new project");
        let sources = vec![
            temp.file("a.jpg", b"j"),
            temp.file("a.mp3", b"m"),
            temp.file("a.txt", b"words"),
        ];

        let report = add_media(&root, &sources).expect("the drop");

        // Both land; which one speaks is the import layer's rule (D-050), not
        // this module's — and an mp3 is as good a recording as a wav.
        assert_eq!(temp.names("film"), ["001.jpg", "001.mp3", "001.txt"]);
        assert_eq!(report.image_without_audio, 0);
    }

    #[test]
    fn creating_over_an_existing_project_is_refused_by_name() {
        let temp = Temp::new("occupied");
        let root = create_project(&temp.0.join("film")).expect("a new project");
        add_media(&root, &[temp.file("a.jpg", b"1")]).expect("the drop");

        let again = create_project(&root);

        assert!(
            matches!(again, Err(IngestError::AlreadyAProject { stills: 1, .. })),
            "expected a refusal naming the stills, found {again:?}"
        );
    }

    #[test]
    fn an_existing_empty_folder_is_a_fine_place_for_a_new_project() {
        let temp = Temp::new("empty");
        let path = temp.0.join("blank");
        fs::create_dir_all(&path).expect("the folder");

        assert!(create_project(&path).is_ok());
    }

    /// A project made on a machine with a fallback voice records it (D-169).
    ///
    /// The reported workflow is ten folders made in one sitting. A machine
    /// fallback keeps them matched only while the machine keeps that setting;
    /// writing it into each folder at creation keeps them matched **forever**,
    /// and makes each one render the same on a machine that has never heard of
    /// this one. That is the difference between a preference and a project.
    #[test]
    fn a_new_project_records_the_voice_it_was_made_with() {
        let temp = Temp::new("startervoice");
        let root = create_project_with(&temp.0.join("film"), Some("en-GB-RyanNeural"))
            .expect("a new project");

        let text = fs::read_to_string(root.join(spoonstill_core::MANIFEST_FILE))
            .expect("a starter settings file");

        // It has to parse as the thing the renderer reads, not merely contain
        // the right characters — an indent wrong by two spaces is a file that
        // looks correct and names no voice.
        let parsed: serde_yaml_ng::Value =
            serde_yaml_ng::from_str(&text).expect("the starter file is not valid YAML");
        assert_eq!(
            parsed.get("tts").and_then(|tts| tts.get("voice")),
            Some(&serde_yaml_ng::Value::from("en-GB-RyanNeural")),
            "{text}"
        );

        // And it still says the other thing it exists to say.
        assert!(text.contains("motion_seed: v2"), "{text}");
    }

    /// `default` is not a voice (D-086), so it is not written down as one.
    ///
    /// Writing `voice: default` would record the *absence* of a decision as
    /// though it were one — and would then make D-167 stop asking, because a
    /// project that names a voice is a project that has been answered.
    #[test]
    fn a_machine_with_no_answer_writes_no_voice() {
        for nothing in [None, Some(""), Some("  "), Some("default")] {
            let text = starter_settings(nothing);
            assert!(
                !text.contains("tts:") && !text.contains("voice:"),
                "{nothing:?} was written down as a voice:\n{text}"
            );
            assert!(text.contains("motion_seed: v2"), "{text}");
        }
    }

    /// The whole point, in one assertion: the folder answers for itself.
    ///
    /// A project made with a voice must resolve to `Project` — not `Fallback`
    /// — because that is what "reproducible on another machine" means. Asked
    /// through the same function every surface asks (D-168).
    #[test]
    fn a_recorded_voice_is_the_projects_own_and_not_the_machines() {
        let temp = Temp::new("startervoice-origin");
        let root = create_project_with(&temp.0.join("film"), Some("en-GB-RyanNeural"))
            .expect("a new project");
        // An empty folder loads as a project with one `NoScenes` problem, not
        // as an error (D-156) — nothing here is probed, so the real checker is
        // the honest one to use.
        let project = crate::import::load(
            &root,
            &crate::import::ProbeCheck::from_env(),
            // Nothing offers a way to stop this: it reads one folder that was
            // just created or just added to. The flag is passed unset rather
            // than made optional, for `preview`'s reason.
            &spoonstill_media::scene::Cancel::new(),
        )
        .expect("a new project reads back as a project");

        assert_eq!(
            project.settings.voice.0, "en-GB-RyanNeural",
            "the renderer does not read back what creation wrote"
        );

        // On a machine with a *different* fallback — or none at all — the
        // answer is unchanged, which is the property that keeps ten parts
        // matched after somebody changes their mind.
        for machine in [None, Some("ja-JP-KeitaNeural")] {
            let choice = crate::voice::resolve(None, &project.settings.voice.0, machine, "prov");
            assert_eq!(choice.origin, crate::voice::VoiceOrigin::Project);
            assert_eq!(choice.voice, "en-GB-RyanNeural");
        }
    }

    #[test]
    /// D-153. A new project says which motion rule it renders under, because a
    /// folder that says nothing renders under the old one **forever** — and
    /// that is D-140's cost made permanent for projects that did not exist
    /// when it was written.
    fn a_new_project_declares_the_motion_seed_rule() {
        let temp = Temp::new("nosettings");
        // `None` stated rather than read: `create_project` asks this machine
        // for its fallback voice (D-169), and a test that called it would say
        // "one key" here and "two" on a machine that has one set.
        let root = create_project_with(&temp.0.join("film"), None).expect("a new project");

        let settings = root.join(spoonstill_core::MANIFEST_FILE);
        let text = fs::read_to_string(&settings).expect("a starter settings file");
        assert!(text.contains("motion_seed: v2"), "{text}");

        // One key when this machine has nothing else to say: an absent
        // setting is a valid setting (D-056), and a scaffold full of
        // commented-out defaults is a file somebody edits by accident.
        let keys = text
            .lines()
            .filter(|l| !l.trim_start().starts_with('#') && !l.trim().is_empty())
            .count();
        assert_eq!(
            keys, 1,
            "the starter file says more than it needs to:\n{text}"
        );

        // And a *drop* still writes none of it — that half of the rule is
        // unchanged, and it is the half D-013 is actually about.
        let before = fs::read_to_string(&settings).expect("readable");
        add_media(&root, &[temp.file("a.jpg", b"1")]).expect("the drop");
        assert_eq!(
            fs::read_to_string(&settings).expect("readable"),
            before,
            "adding media rewrote the settings file"
        );
    }

    /// An existing project keeps whatever it already says, including nothing.
    #[test]
    fn creating_never_writes_over_a_settings_file_that_is_there() {
        let temp = Temp::new("existing-settings");
        let folder = temp.0.join("film");
        fs::create_dir_all(&folder).expect("the folder");
        let settings = folder.join(spoonstill_core::MANIFEST_FILE);
        fs::write(&settings, "output: mine.mp4\n").expect("their own file");

        create_project(&folder).expect("an empty folder is a fine place");

        assert_eq!(
            fs::read_to_string(&settings).expect("readable"),
            "output: mine.mp4\n",
            "the operator's own settings were overwritten"
        );
    }

    #[test]
    fn natural_order_counts_in_decimal() {
        let mut names: Vec<PathBuf> = ["IMG_10.jpg", "IMG_9.jpg", "img_2.JPG", "b.jpg"]
            .iter()
            .map(PathBuf::from)
            .collect();
        names.sort_by_key(|path| natural_key(path));

        // `b` first because text compares as text; then 2, 9, 10 rather than
        // 10, 2, 9 — and the case of `img_2.JPG` changes nothing.
        let order: Vec<&str> = names.iter().filter_map(|p| p.to_str()).collect();
        assert_eq!(order, ["b.jpg", "img_2.JPG", "IMG_9.jpg", "IMG_10.jpg"]);
    }

    /// D-120. A scene file appears complete or not at all.
    ///
    /// `copy_in` used to `create_new` the **real** name and then fill it, so
    /// the operator's own `001.jpg` held incomplete media for the whole of the
    /// copy. That is invisible on APFS, where `fs::copy` is a copy-on-write
    /// clone and finishes in microseconds, and seconds long on the filesystems
    /// video actually lives on. Measured on a FAT32 volume: an interrupted
    /// `still add` of a 400 MB photo left **232 MB at `001.jpg`** — a broken
    /// scene, a consumed scene number, and something to delete by hand. After
    /// this, the same kill leaves only a hidden `.partial` and the retry takes
    /// `001` as if nothing had happened.
    #[test]
    fn a_scene_file_is_never_seen_half_copied() {
        let temp = Temp::new("halfcopy");
        let source = temp.file("src/photo.jpg", b"the whole picture");
        let project = temp.0.join("project");
        fs::create_dir_all(&project).expect("project");

        let copied = copy_in(&project, &source, "001").expect("copies");
        assert_eq!(copied.name, "001.jpg");
        assert_eq!(
            fs::read(project.join("001.jpg")).expect("read"),
            b"the whole picture",
            "the destination must hold every byte"
        );
        assert!(
            leftovers(&project).is_empty(),
            "a temporary was left behind: {:?}",
            leftovers(&project)
        );
    }

    /// A copy that fails leaves the folder exactly as it found it — no scene
    /// file at the real name for `validate` to report, and no temporary either.
    #[test]
    fn a_failed_copy_leaves_nothing_behind() {
        let temp = Temp::new("failedcopy");
        let project = temp.0.join("project");
        fs::create_dir_all(&project).expect("project");
        let missing = temp.0.join("src/not-here.jpg");

        copy_in(&project, &missing, "001").expect_err("a missing source cannot be copied");

        assert!(
            !project.join("001.jpg").exists(),
            "the real name was created for a copy that never happened"
        );
        assert!(leftovers(&project).is_empty(), "{:?}", leftovers(&project));
    }

    /// D-188. A failed copy says **which** of the four things it was doing.
    ///
    /// Three of the four are driven end to end here; the fourth,
    /// [`CopyStep::Renaming`], needs the rename to fail while the claim
    /// succeeds, and there is no portable way to arrange that without a seam
    /// this function does not have. Its words are asserted directly in
    /// [`every_step_of_a_copy_says_something_different`] instead, which is
    /// where the value is — saying so rather than leaving a silent hole
    /// (D-179's rule).
    ///
    /// The distinction that matters is the first two: `fs::copy` is one call
    /// over two files, and "your photograph is unreadable" and "this folder
    /// refused a name beginning with a dot" are different faults with
    /// different remedies. Before this they were one sentence, which is why
    /// four `Access is denied` rows in this machine's own `runs.csv` could
    /// not be attributed without a purpose-built probe.
    #[test]
    fn a_failed_copy_says_which_step_failed() {
        let temp = Temp::new("copysteps");
        let project = temp.0.join("project");
        fs::create_dir_all(&project).expect("project");
        let source = temp.file("src/photo.jpg", b"a photograph");

        let step_of = |error: &IngestError| match error {
            IngestError::Copy { step, .. } => *step,
            other => panic!("expected a copy failure, got {other}"),
        };

        // 1. The source cannot be read. Nothing about the folder is at fault,
        //    and the message must not send the operator to look at it.
        let missing = temp.0.join("src/not-here.jpg");
        let error = copy_in(&project, &missing, "001").expect_err("no such source");
        assert_eq!(step_of(&error), CopyStep::ReadingSource);
        assert!(
            error
                .to_string()
                .contains("source itself could not be read"),
            "{error}"
        );

        // 2. The source reads and the temporary cannot be written. A folder
        //    that is not there stands in for a folder that will not take the
        //    name — the same failure one layer out, and the only one of the
        //    two a test can arrange on every platform.
        let nowhere = temp.0.join("project/not-a-folder");
        let error = copy_in(&nowhere, &source, "001").expect_err("no such folder");
        assert_eq!(step_of(&error), CopyStep::WritingTemporary);
        let shown = error.to_string();
        assert!(shown.contains("the source reads"), "{shown}");
        assert!(
            shown.contains(".partial-"),
            "the temporary is the file that was refused and must be named: {shown}"
        );

        // 3. The name is already taken. The bytes copied; the folder is fine;
        //    what is wrong is that a scene is already called this.
        fs::write(project.join("001.jpg"), b"the operator's own").expect("seed");
        let error = copy_in(&project, &source, "001").expect_err("must not overwrite");
        assert_eq!(step_of(&error), CopyStep::Claiming);
        assert!(
            error.to_string().contains("already in the project"),
            "{error}"
        );
    }

    /// And the four steps do not read alike (D-188).
    ///
    /// Without this, a `match` whose arms all produced the same sentence
    /// would satisfy the wiring test above perfectly — the step would be
    /// *recorded* correctly and *said* uselessly, which is the defect
    /// this decision is about rather than an adjacent one (D-116).
    #[test]
    fn every_step_of_a_copy_says_something_different() {
        let sentence = |step: CopyStep| {
            IngestError::Copy {
                from: PathBuf::from("/photos/holiday.jpg"),
                to: PathBuf::from("/project/001.jpg"),
                step,
                temporary: PathBuf::from("/project/.001.jpg.partial-42-0.jpg"),
                detail: "Access is denied. (os error 5)".to_owned(),
            }
            .to_string()
        };

        let all = [
            CopyStep::ReadingSource,
            CopyStep::WritingTemporary,
            CopyStep::Claiming,
            CopyStep::Renaming,
        ]
        .map(sentence);

        for (i, one) in all.iter().enumerate() {
            assert!(
                one.contains("Access is denied. (os error 5)"),
                "the operating system's own words must survive: {one}"
            );
            assert!(
                one.contains("holiday.jpg") && one.contains("001.jpg"),
                "both files an operator can see must still be named: {one}"
            );
            for other in &all[i + 1..] {
                assert_ne!(
                    one, other,
                    "two steps read identically, so recording them apart bought nothing"
                );
            }
        }

        // The two that turn on the temporary name it; the two that do not,
        // do not — a message about an unreadable photograph that mentions a
        // dotfile the operator cannot see is worse than one that does not.
        assert!(!all[0].contains(".partial-"), "{}", all[0]);
        assert!(all[1].contains(".partial-"), "{}", all[1]);
        assert!(!all[2].contains(".partial-"), "{}", all[2]);
        assert!(all[3].contains(".partial-"), "{}", all[3]);
    }

    /// Rule 2 of the module note still holds, and now the claim is made *after*
    /// the copy — so a refused name must not leave the copy's temporary behind.
    #[test]
    fn an_existing_name_is_refused_and_leaves_no_temporary() {
        let temp = Temp::new("existing");
        let source = temp.file("src/photo.jpg", b"new");
        let project = temp.0.join("project");
        fs::create_dir_all(&project).expect("project");
        fs::write(project.join("001.jpg"), b"the operator's own").expect("seed");

        let error = copy_in(&project, &source, "001").expect_err("must not overwrite");
        assert!(
            error.to_string().contains("already in the project"),
            "{error}"
        );
        assert_eq!(
            fs::read(project.join("001.jpg")).expect("read"),
            b"the operator's own",
            "an existing file was overwritten"
        );
        assert!(leftovers(&project).is_empty(), "{:?}", leftovers(&project));
    }

    /// Every hidden temporary in a folder, which should be none once a call
    /// has returned either way.
    fn leftovers(dir: &Path) -> Vec<String> {
        fs::read_dir(dir)
            .expect("the folder")
            .flatten()
            .filter_map(|e| e.file_name().to_str().map(str::to_owned))
            .filter(|n| n.contains(".partial-"))
            .collect()
    }

    /// The test that actually distinguishes the two implementations (D-120).
    ///
    /// The three above assert good invariants — complete content, no litter,
    /// no clobber — and **all three pass against the broken code**, because
    /// they inspect the end state and the defect is a *window*. Recorded
    /// because it is the trap D-116 named: a test that checks the right thing
    /// where the bug cannot show is not coverage.
    ///
    /// What is asserted here is the property the fix actually buys, stated
    /// exactly: **the scene file is never seen holding part of a photograph.**
    /// Not "never seen at all" — claiming the name still creates an empty file
    /// for the two syscalls between the claim and the rename, and on a
    /// filesystem without hard links (FAT32 answers `Operation not supported`,
    /// and that is the external drive this matters on) there is no way to both
    /// refuse to overwrite and appear atomically. An empty file for two
    /// syscalls is a different thing from 232 MB of a 400 MB photo for the
    /// length of a copy.
    #[test]
    fn the_destination_is_never_seen_holding_part_of_a_photograph() {
        use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

        const SIZE: u64 = 64 * 1024 * 1024;

        let temp = Temp::new("window");
        let project = temp.0.join("project");
        fs::create_dir_all(&project).expect("project");
        let source = temp.file("src/big.jpg", &vec![7u8; SIZE as usize]);

        let destination = project.join("001.jpg");
        let done = AtomicBool::new(false);
        let partial = AtomicU64::new(0);

        std::thread::scope(|scope| {
            scope.spawn(|| {
                while !done.load(Ordering::Relaxed) {
                    if let Ok(meta) = fs::metadata(&destination) {
                        let len = meta.len();
                        if len > 0 && len < SIZE {
                            partial.store(len, Ordering::Relaxed);
                            break;
                        }
                    }
                }
            });
            copy_in(&project, &source, "001").expect("copies");
            done.store(true, Ordering::Relaxed);
        });

        let seen = partial.load(Ordering::Relaxed);
        assert_eq!(
            seen, 0,
            "the scene file held {seen} of {SIZE} bytes while the copy ran — an \
             interrupted `still add` leaves exactly that behind, at the real name"
        );
        assert_eq!(fs::metadata(&destination).expect("stat").len(), SIZE);
    }
}

/// Numbered lines or recordings sitting in one of a project's own folders,
/// not yet on its scenes (D-226).
///
/// The author kept a chapter as `image 1-5/`, `txt 1-5/` and `Audio 1-5/`
/// inside the project folder, added the pictures, and rendered: 280 silent
/// scenes, because nothing said the words were one folder away. The window
/// now offers them, and [`add_media`] puts each on the scene its number
/// names (D-217).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Nearby {
    /// The folder, inside the project.
    pub folder: PathBuf,
    /// `text` or `audio`.
    pub kind: &'static str,
    /// The numbered files, in order.
    pub files: Vec<PathBuf>,
}

/// What [`nearby_media`] looks at in each folder, at most: a folder of
/// pictures with a stray recording is not a folder of recordings.
const NEARBY_LIMIT: usize = 5000;

/// The project's own subfolders that hold numbered `.txt` lines or numbered
/// recordings — `001.txt`, `17.mp3` — one level down. Folders spoonstill
/// keeps for itself (`.spoonstill`, `removed`, anything hidden) are not
/// looked in. A folder counts for a kind only when most of its files of any
/// media kind are that kind, so `image 1-5/` with one stray `.txt` is not
/// offered as lines.
#[must_use]
pub fn nearby_media(root: &Path) -> Vec<Nearby> {
    let Ok(entries) = fs::read_dir(root) else {
        return Vec::new();
    };
    let mut folders: Vec<PathBuf> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .filter(|p| {
            p.file_name()
                .and_then(OsStr::to_str)
                .is_some_and(|n| !n.starts_with('.') && !n.starts_with('_') && n != "removed")
        })
        .collect();
    folders.sort_by_key(|p| natural_key(p));
    let numbered = |path: &Path| {
        path.file_stem()
            .and_then(OsStr::to_str)
            .is_some_and(|stem| !stem.is_empty() && stem.chars().all(|c| c.is_ascii_digit()))
    };
    let mut found = Vec::new();
    for folder in folders {
        let Ok(entries) = fs::read_dir(&folder) else {
            continue;
        };
        let (mut text, mut audio, mut media) = (Vec::new(), Vec::new(), 0usize);
        for path in entries.flatten().map(|e| e.path()).take(NEARBY_LIMIT) {
            if !path.is_file() {
                continue;
            }
            let extension = path
                .extension()
                .and_then(OsStr::to_str)
                .map(str::to_ascii_lowercase)
                .unwrap_or_default();
            if kind_of(&path).is_some() {
                media += 1;
            }
            if !numbered(&path) {
                continue;
            }
            if POSITIONAL_TEXT_EXTENSIONS.contains(&extension.as_str()) {
                text.push(path);
            } else if AUDIO_EXTENSIONS.contains(&extension.as_str()) {
                audio.push(path);
            }
        }
        for (kind, mut files) in [("text", text), ("audio", audio)] {
            if files.is_empty() || files.len() * 2 < media {
                continue;
            }
            files.sort_by_key(|p| natural_key(p));
            found.push(Nearby {
                folder: folder.clone(),
                kind,
                files,
            });
        }
    }
    found
}

#[cfg(test)]
mod nearby_tests {
    use super::*;

    #[test]
    fn a_projects_own_folders_of_numbered_lines_and_recordings_are_found() {
        let root = std::env::temp_dir().join(format!("spoonstill-nearby-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        for (dir, names) in [
            (
                "txt 1-5",
                vec!["001.txt", "002.txt", "010.txt", "notes.txt"],
            ),
            ("Audio 1-5", vec!["1.mp3", "2.mp3"]),
            ("image 1-5", vec!["1.jpg", "2.jpg", "3.jpg", "4.txt"]),
            (".spoonstill", vec!["001.txt"]),
            ("removed", vec!["005.txt"]),
        ] {
            fs::create_dir_all(root.join(dir)).unwrap();
            for name in names {
                fs::write(root.join(dir).join(name), b"x").unwrap();
            }
        }
        let found = nearby_media(&root);
        let said: Vec<(String, &str, usize)> = found
            .iter()
            .map(|n| {
                (
                    n.folder.file_name().unwrap().to_string_lossy().into_owned(),
                    n.kind,
                    n.files.len(),
                )
            })
            .collect();
        assert_eq!(
            said,
            [
                ("Audio 1-5".to_owned(), "audio", 2),
                ("txt 1-5".to_owned(), "text", 3),
            ]
        );
        // In number order, so 010 comes after 002.
        assert!(found[1].files[2].ends_with("010.txt"));
        let _ = fs::remove_dir_all(&root);
    }
}
