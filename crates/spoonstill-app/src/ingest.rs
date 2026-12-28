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
    /// Numbered lines and recordings that no photograph took, copied in under
    /// their own numbers as scenes waiting for a picture (D-236).
    pub waiting: Vec<Copied>,
    /// Photographs whose own scene already holds that very picture, by scene
    /// name, so they were not copied again (D-236).
    pub already: Vec<(PathBuf, String)>,
    /// Photographs whose own scene holds **another** picture, by scene name.
    /// Not copied, and never put on the next free scene instead: that is how
    /// a new picture 1 came to be shown in the place of picture 4 (D-257).
    /// [`crate::picture::put`] is what replaces them, when it is asked to.
    pub held: Vec<(PathBuf, String)>,
    /// Whether the photographs went to the scenes their own numbers name
    /// (D-236), rather than to the next numbers in order.
    pub by_number: bool,
}

impl Ingested {
    /// Every file this put in the project, by name — what taking it back
    /// takes away (D-236).
    pub fn files(&self) -> impl Iterator<Item = &str> {
        [&self.images, &self.audio, &self.scripts, &self.waiting]
            .into_iter()
            .flatten()
            .map(|file| file.name.as_str())
            .chain(self.joined.iter().map(|file| file.name.as_str()))
    }

    /// Whether anything at all landed in the project, or was there already.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.images.is_empty()
            && self.audio.is_empty()
            && self.scripts.is_empty()
            && self.joined.is_empty()
            && self.waiting.is_empty()
            && self.already.is_empty()
            && self.held.is_empty()
    }

    /// How many scenes this drop left waiting for a picture (D-236). A line
    /// and a recording of one number are one scene.
    #[must_use]
    pub fn waiting_scenes(&self) -> usize {
        self.waiting
            .iter()
            .map(|file| stem_of(Path::new(&file.name)))
            .collect::<std::collections::HashSet<_>>()
            .len()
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
        let something_else = !(self.joined.is_empty()
            && self.waiting.is_empty()
            && self.already.is_empty()
            && self.held.is_empty());
        if !self.images.is_empty() || !something_else {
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
            // Which scenes, when the photographs' own numbers chose them: that
            // is the half an operator can check against the folder they
            // dropped (D-236).
            let which = match (self.by_number, self.filled.first(), self.filled.last()) {
                (true, Some((first, _)), Some((last, _))) if n > 1 => {
                    format!(", {first} to {last} by number")
                }
                (true, Some((only, _)), _) => format!(", {only} by number"),
                _ => String::new(),
            };
            parts.push(format!(
                "{n} filling scene{} that waited for a picture{which}",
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
        if !self.already.is_empty() {
            let n = self.already.len();
            parts.push(format!(
                "{n} photo{} already on {} own scene{}",
                plural(n),
                if n == 1 { "its" } else { "their" },
                plural(n)
            ));
        }
        match self.held.as_slice() {
            [] => {}
            [(_, scene)] => parts.push(format!(
                "1 photo not added: scene {scene} already has another picture"
            )),
            held => parts.push(format!(
                "{} photos not added: scenes {} already have other pictures",
                held.len(),
                a_few(held.iter().map(|(_, scene)| scene.as_str()))
            )),
        }
        let waiting = self.waiting_scenes();
        if waiting > 0 {
            parts.push(format!(
                "{waiting} scene{} waiting for a picture",
                plural(waiting)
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

/// `001, 004 and 007`, or the first three and how many more there are.
fn a_few<'a>(scenes: impl ExactSizeIterator<Item = &'a str>) -> String {
    let all: Vec<&str> = scenes.collect();
    match all.as_slice() {
        [first, second, third, rest @ ..] if rest.len() > 1 => {
            format!("{first}, {second}, {third} and {} more", rest.len())
        }
        [most @ .., last] if !most.is_empty() => format!("{} and {last}", most.join(", ")),
        _ => all.concat(),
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

    in_the_order_of_their_names(&mut images);
    in_the_order_of_their_names(&mut audio);
    in_the_order_of_their_names(&mut scripts);

    // Not in a project whose scenes come from a CSV: a file copied in beside
    // `scenes.csv` belongs to no row of it, and that file is the operator's to
    // edit (D-050). There photographs are numbered on and leftovers counted,
    // exactly as they always were.
    let existing = scenes_in(root);
    let by_csv = root.join(DEFAULT_MANIFEST).is_file();

    // Which scene each photograph becomes, decided from the folder as it
    // stands and before anything is copied (D-236). First from the scenes
    // already here, because if the photographs' numbers name those, a number
    // is a name for everything else in the drop too.
    let in_order = placed_in_order(root, images.len(), &existing);
    // Past every number in play, for a photograph with none (D-257).
    let past = images
        .iter()
        .chain(&audio)
        .chain(&scripts)
        .filter_map(|file| scene_number(file))
        .chain(existing.iter().filter_map(|scene| number_of(&scene.stem)))
        .max()
        .unwrap_or(0);
    let numbered = |lines_left_over: bool| {
        (!by_csv)
            .then(|| placed_by_number(root, &images, &existing, &in_order, past, lines_left_over))
            .flatten()
    };
    let by_number = numbered(false);
    let names = if by_number.is_some() || share_a_number(&images, &audio, &scripts) {
        if order_contradicts(&images, &in_order) {
            Numbers::OnlyNames
        } else {
            Numbers::Names
        }
    } else {
        Numbers::Order
    };
    let named = names != Numbers::Order;
    let (mut narration, mut spare_audio) = assign(&images, audio, any_recording, names);
    let (mut lines, mut spare_scripts) = assign(&images, scripts, a_plain_script, names);

    let unclaimed =
        |file: &PathBuf| scene_number(file).is_some() && scene_named_by(&existing, file).is_none();
    let lines_left_over = named
        && (spare_audio.iter().any(unclaimed)
            || spare_scripts
                .iter()
                .any(|file| a_plain_script(file) && unclaimed(file)));
    let by_number = by_number.or_else(|| numbered(lines_left_over));
    report.by_number = by_number.is_some();
    let places = by_number.unwrap_or(in_order);

    // A photograph that does not go in is not copied, and whatever came with
    // it is offered to its scene like any other late arrival (D-217).
    for (at, place) in places.iter().enumerate() {
        let image = images[at].clone();
        match place {
            Place::Scene(_) => continue,
            Place::Already(scene) => report.already.push((image, scene.clone())),
            Place::Held(scene) => report.held.push((image, scene.clone())),
            Place::Twice { scene, first } => report.skipped.push(Skipped {
                reason: format!(
                    "{first} is numbered for scene {scene} too, and that is the one that was \
                     used — to have this one instead, drop it on scene {scene}"
                ),
                source: image,
            }),
        }
        spare_audio.extend(narration[at].take());
        spare_scripts.extend(lines[at].take());
    }

    // D-217: what this drop's own photographs did not take is offered to the
    // scenes already here — without the ones these photographs are about to
    // take: a line waiting there (D-193) is being served by that photograph
    // and whatever came with it, not by a leftover.
    let scenes: Vec<Existing> = if by_csv {
        Vec::new()
    } else {
        let arriving: std::collections::HashSet<&str> = places
            .iter()
            .filter_map(|place| match place {
                Place::Scene(stem) => Some(stem.as_str()),
                _ => None,
            })
            .collect();
        existing
            .iter()
            .filter(|scene| !arriving.contains(scene.stem.as_str()))
            .cloned()
            .collect()
    };
    let mut recordings = offer(
        &scenes,
        spare_audio,
        |scene| scene.audio.as_deref(),
        "a recording",
        any_recording,
        named,
    );
    let mut words = offer(
        &scenes,
        spare_scripts,
        |scene| scene.text.as_deref(),
        "its words",
        a_plain_script,
        named,
    );
    report.skipped.append(&mut recordings.refused);
    report.skipped.append(&mut words.refused);

    // A numbered line that still has no picture is a scene waiting for one
    // (D-193), not a file to turn away (D-236) — unless this drop's own
    // photographs were numbered on in order, where its number no longer means
    // the scene it was written for.
    let waiting = if !by_csv && (images.is_empty() || report.by_number) {
        let taken: std::collections::HashSet<usize> = existing
            .iter()
            .filter_map(|scene| number_of(&scene.stem))
            .chain(images.iter().filter_map(|image| scene_number(image)))
            .collect();
        let (from_audio, audio_left) = to_wait(recordings.spare, &taken, any_recording);
        let (from_text, text_left) = to_wait(words.spare, &taken, a_plain_script);
        recordings.spare = audio_left;
        words.spare = text_left;
        from_audio.into_iter().chain(from_text).collect()
    } else {
        Vec::new()
    };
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

    for (at, image) in images.iter().enumerate() {
        let Place::Scene(stem) = &places[at] else {
            continue;
        };
        // What is already at this number: a line or a recording waiting for
        // its picture (D-193), or nothing.
        let here = existing.iter().find(|scene| scene.stem == *stem);
        let had_audio = here.and_then(|scene| scene.audio.as_deref());
        let had_text = here.and_then(|scene| scene.text.as_deref());
        report.images.push(copy_in(root, image, stem)?);

        // Nothing is replaced (rule 2). A second copy of a waiting scene's own
        // words used to be handed to the copy, which refused the name and
        // stopped the drop with half of it in the project (D-236).
        let mut brought = false;
        for (file, held, holding, copied) in [
            (&narration[at], had_audio, "a recording", &mut report.audio),
            (&lines[at], had_text, "its words", &mut report.scripts),
        ] {
            let Some(file) = file else { continue };
            if let Some(holder) = held {
                report
                    .skipped
                    .push(already_holds(file.clone(), stem, holding, holder));
            } else {
                copied.push(copy_in(root, file, stem)?);
                brought = true;
            }
        }
        if !brought {
            match had_audio.or(had_text) {
                Some(file) => report.filled.push((stem.clone(), file.to_owned())),
                None => report.image_without_audio += 1,
            }
        }
    }

    let width = width_for(
        &existing,
        images
            .iter()
            .chain(&waiting)
            .filter_map(|file| scene_number(file))
            .max(),
    );
    for file in waiting {
        let Some(number) = scene_number(&file) else {
            continue;
        };
        report
            .waiting
            .push(copy_in(root, &file, &format!("{number:0width$}"))?);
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
/// (D-217): what it is called, and which of its places are taken.
#[derive(Debug, Clone)]
struct Existing {
    /// Its stem as the folder spells it — `017`, or `Shot` — which is the name
    /// a file has to take to belong to it.
    stem: String,
    /// Its still's file name. `None` is a line waiting for one (D-193).
    still: Option<String>,
    /// Its recording's file name, when it has one.
    audio: Option<String>,
    /// Its script's file name, when it has one.
    text: Option<String>,
}

/// Every scene in the folder, in film order.
///
/// The folder scan's own definition, so the two cannot disagree about what a
/// scene is (`import::rows::from_convention`): files sharing a stem, folded
/// for case (D-111), are one scene if one of them is a still — or if the stem
/// is a number, which is a line waiting for its picture (D-193). A dotfile is
/// never part of one (D-203), and the order is the scan's natural order, by
/// the scan's own key.
fn scenes_in(root: &Path) -> Vec<Existing> {
    use crate::import::rows::natural_key as film_order;

    #[derive(Default)]
    struct Group {
        stem: String,
        still: Option<String>,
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
            Kind::Image => {
                group.still.get_or_insert(name);
            }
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
        .filter(|group| group.still.is_some() || group.stem.parse::<usize>().is_ok())
        .map(|group| Existing {
            stem: group.stem,
            still: group.still,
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
///
/// `numbers_agree` is whether numbers are names in this drop already
/// ([`assign`]). One file naming a scene by its number says so too, and from
/// then on a number that names no scene is not a guess to be made (D-236).
fn offer(
    scenes: &[Existing],
    pool: Vec<PathBuf>,
    taken: fn(&Existing) -> Option<&str>,
    holding: &str,
    may_guess: fn(&Path) -> bool,
    mut numbers_agree: bool,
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
        numbers_agree |= scene_number(&file).is_some();
        match taken(&scenes[at]).or(claimed[at].as_deref()) {
            Some(holder) => {
                let refusal = already_holds(file, &scenes[at].stem, holding, holder);
                offered.refused.push(refusal);
            }
            None => {
                claimed[at] = Some(file_name_of(&file));
                offered.placed.push((file, at, true));
            }
        }
    }

    // What is left named no scene. Only what this caller will guess about
    // goes into the second pass (D-152); the rest is handed back.
    let (guessable, kept_back): (Vec<PathBuf>, Vec<PathBuf>) = unnamed
        .into_iter()
        .partition(|path| may_guess(path) && !(numbers_agree && scene_number(path).is_some()));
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
            let number = counted_as(without_the_word(stem))?;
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
/// **By stem first, then by number, then by position.** If the operator wrote
/// `IMG_2931.txt` next to `IMG_2931.HEIC` they have already stated the pairing
/// and guessing again would only be a chance to get it wrong; `0504.txt` beside
/// `504.jpg` states it too, with this program's zeros (D-236). Whatever is left
/// over falls into the stills that matched nothing, in order — the assumption
/// from the module note, applied only where no better answer exists.
///
/// **Once one number has matched, numbers are names**, and a number that
/// matched nothing is not guessed onto a photograph with a different one. In a
/// folder of 1,214 lines and 1,078 pictures, position put line 501 on picture
/// 504 and every later line on the wrong picture, in a film that reported
/// success.
///
/// `may_guess` decides which leftovers are allowed into that second pass
/// (D-152). A `README.md` dropped in with a folder of photographs used to be
/// paired with one and **spoken** — visible in the report, billable under
/// D-014, and easy to miss.
///
/// `numbers` is whether they have: a photograph's number is a scene in the
/// project, or a line's or a recording's in the same drop
/// ([`share_a_number`]). Asked once for the whole drop, so its recordings and
/// its scripts cannot be read two ways.
///
/// Returns the assignment and everything that was not used, in order.
fn assign(
    images: &[PathBuf],
    pool: Vec<PathBuf>,
    may_guess: fn(&Path) -> bool,
    numbers: Numbers,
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
    for (slot, image) in assigned.iter_mut().zip(images) {
        if slot.is_none()
            && let Some(number) = scene_number(image)
            && let Some(found) = pool
                .iter_mut()
                .find(|candidate| candidate.as_deref().and_then(scene_number) == Some(number))
        {
            *slot = found.take();
        }
    }

    // The naming passes are over, so what is left named no still. Only files
    // this caller is willing to guess about go into the last pass; the rest
    // are handed back for the report to account for.
    let (guessable, mut left): (Vec<PathBuf>, Vec<PathBuf>) =
        pool.into_iter().flatten().partition(|path| may_guess(path));

    let mut spare: std::collections::VecDeque<PathBuf> = guessable.into();
    for (slot, image) in assigned.iter_mut().zip(images) {
        if slot.is_some() {
            continue;
        }
        let numbered = match numbers {
            Numbers::Order => false,
            Numbers::Names => scene_number(image).is_some(),
            Numbers::OnlyNames => true,
        };
        *slot = spare
            .iter()
            .position(|file| !(numbered && scene_number(file).is_some()))
            .and_then(|at| spare.remove(at));
    }

    let mut unused: Vec<PathBuf> = spare.into();
    unused.append(&mut left);
    (assigned, unused)
}

/// Whether any photograph of a drop has the number of one of its recordings or
/// scripts.
fn share_a_number(images: &[PathBuf], audio: &[PathBuf], scripts: &[PathBuf]) -> bool {
    let numbers: std::collections::HashSet<usize> = images
        .iter()
        .filter_map(|image| scene_number(image))
        .collect();
    audio
        .iter()
        .chain(scripts)
        .filter_map(|file| scene_number(file))
        .any(|number| numbers.contains(&number))
}

/// What the numbers in the names of one drop are.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Numbers {
    /// An order, and nothing more.
    Order,
    /// The scenes the files belong to. A photograph with no number may still
    /// be given a line that has one.
    Names,
    /// The same, in a drop that taking in order would put on the wrong scenes
    /// (D-257): a line with a number is never guessed onto anything.
    OnlyNames,
}

/// Where one photograph of a drop goes (D-236).
#[derive(Debug, Clone, PartialEq, Eq)]
enum Place {
    /// Copied in under this stem: a new scene, or one that was waiting.
    Scene(String),
    /// Not copied: the scene its number names holds this very picture.
    Already(String),
    /// Not copied: the scene its number names holds another one (D-257).
    Held(String),
    /// Not copied: an earlier photograph of the drop has this number too.
    Twice {
        /// The scene they are both numbered for.
        scene: String,
        /// The file that went there.
        first: String,
    },
}

/// The largest number read as a scene's. A photograph called `1734922222.jpg`
/// is named by a clock, not by an operator counting scenes.
const MAX_SCENE_NUMBER: usize = 99_999;

/// What a picture made for a scene is called when it is not called by the bare
/// number: `scene_4.png`, `Image 4.png`. Not `IMG_0004.jpg`, which is a camera
/// counting its own photographs.
const SCENE_WORDS: [&str; 8] = [
    "scene", "image", "picture", "pic", "panel", "page", "shot", "frame",
];

/// `scene_004` as `004`, and anything else as it is.
fn without_the_word(stem: &str) -> &str {
    SCENE_WORDS
        .iter()
        .find_map(|word| {
            stem.get(..word.len())
                .filter(|start| start.eq_ignore_ascii_case(word))
                .map(|_| stem[word.len()..].trim_start_matches([' ', '_', '-', '.', '#']))
        })
        .unwrap_or(stem)
}

/// The scene number a file's name is, when the name is a count and nothing
/// else — `504.jpg`, `0504.txt` — or a count after a word for a scene:
/// `scene_504.png` (D-257).
pub(crate) fn scene_number(file: &Path) -> Option<usize> {
    number_of(without_the_word(file.file_stem().and_then(OsStr::to_str)?))
}

/// The number a scene's own stem is. Only a bare one: `scene_4` in a project
/// folder is a name somebody gave it, and the numbers this program adds are
/// not written that way.
pub(crate) fn number_of(stem: &str) -> Option<usize> {
    usize::try_from(counted_as(stem)?)
        .ok()
        .filter(|&number| number <= MAX_SCENE_NUMBER)
}

/// Whether taking the photographs in order would put one of them on a scene
/// other than the one its number names.
fn order_contradicts(images: &[PathBuf], in_order: &[Place]) -> bool {
    images.iter().zip(in_order).any(|(image, place)| {
        matches!(place, Place::Scene(stem)
            if scene_number(image).is_some_and(|number| number_of(stem) != Some(number)))
    })
}

/// Each photograph on the scene its own number names (D-236), or `None` when
/// the numbers do not say.
///
/// They say when there is something for them to agree with:
///
/// - a scene waiting for its picture, or one that holds this very one;
/// - any scene at all, while others wait for theirs: `1.png` dropped on a
///   chapter whose first three scenes are done is a new picture 1 (D-257);
/// - a numbered line in the same drop with no photograph of its own;
/// - the project's own count, when the lowest number is one it is missing or
///   the next it would give: `1, 2, 4, 5` into an empty one is a set of five
///   that is short of a picture, and `8` after seven scenes is the eighth
///   (D-257).
///
/// Without any, a folder of `301.jpg … 600.jpg` in an empty project is numbered
/// from 001, and a second batch that counts from 1 again is appended to a
/// project whose scenes all have pictures.
///
/// **A number that is believed is never moved on to the next scene.** It used
/// to be, whenever one photograph of the drop named a full scene, had no
/// number, or had another's: every picture after it was then one scene out, in
/// a film that reported success (D-257).
fn placed_by_number(
    root: &Path,
    images: &[PathBuf],
    existing: &[Existing],
    in_order: &[Place],
    past: usize,
    lines_left_over: bool,
) -> Option<Vec<Place>> {
    let numbers: Vec<Option<usize>> = images.iter().map(|image| scene_number(image)).collect();
    let lowest = numbers.iter().flatten().min()?;
    if numbers.contains(&None) && !order_contradicts(images, in_order) {
        return None;
    }

    let some_wait = existing.iter().any(|scene| scene.still.is_none());
    let last = existing
        .iter()
        .filter_map(|scene| number_of(&scene.stem))
        .max()
        .unwrap_or(0);
    let mut agreed =
        lines_left_over || (*lowest <= last + 1 && numbered_scene(existing, *lowest).is_none());
    let mut strays = past;
    let width = width_for(
        existing,
        Some(past + numbers.iter().filter(|number| number.is_none()).count()),
    );
    let mut first: std::collections::HashMap<usize, &Path> = std::collections::HashMap::new();
    let mut places = Vec::with_capacity(images.len());
    for (image, number) in images.iter().zip(numbers) {
        let Some(number) = number else {
            strays += 1;
            places.push(Place::Scene(format!("{strays:0width$}")));
            continue;
        };
        let scene = numbered_scene(existing, number);
        let stem = scene.map_or_else(|| format!("{number:0width$}"), |scene| scene.stem.clone());
        let held = scene.and_then(|scene| scene.still.as_ref());
        if held.is_some_and(|still| same_bytes(&root.join(still), image)) {
            agreed = true;
            places.push(Place::Already(stem));
            continue;
        }
        if let Some(first) = first.get(&number) {
            places.push(Place::Twice {
                scene: stem,
                first: file_name_of(first),
            });
            continue;
        }
        first.insert(number, image);
        agreed |= scene.is_some() && some_wait;
        places.push(if held.is_some() {
            Place::Held(stem)
        } else {
            Place::Scene(stem)
        });
    }
    agreed.then_some(places)
}

/// Each photograph on the next number after the last still, in order. A line
/// already waiting at a number is taken up under **its own spelling**: `001`
/// beside `0001.txt` is a second scene, and made 300 of them once (D-236).
fn placed_in_order(root: &Path, images: usize, existing: &[Existing]) -> Vec<Place> {
    let start = next_index(root);
    let width = width_for(existing, Some(start + images.saturating_sub(1)));
    (start..start + images)
        .map(|number| {
            Place::Scene(
                numbered_scene(existing, number)
                    .map_or_else(|| format!("{number:0width$}"), |scene| scene.stem.clone()),
            )
        })
        .collect()
}

/// The scene with this number, the one waiting for a picture if there are two.
fn numbered_scene(existing: &[Existing], number: usize) -> Option<&Existing> {
    let named = || {
        existing
            .iter()
            .filter(move |scene| number_of(&scene.stem) == Some(number))
    };
    named()
        .find(|scene| scene.still.is_none())
        .or_else(|| named().next())
}

/// How many digits a new scene's name gets: enough for the highest number in
/// play, and never fewer than the project's own names already have.
fn width_for(existing: &[Existing], highest: Option<usize>) -> usize {
    existing
        .iter()
        .filter(|scene| number_of(&scene.stem).is_some())
        .map(|scene| scene.stem.len())
        .chain(highest.map(digits))
        .max()
        .unwrap_or(0)
        .max(MIN_WIDTH)
}

/// Whether two files hold the same bytes. The length first, so a folder of
/// different photographs is told apart without reading any of them, and a
/// block at a time after that, so two scans of 400 MB are not both in memory.
fn same_bytes(a: &Path, b: &Path) -> bool {
    use std::io::{BufRead, BufReader};

    let open = |path: &Path| -> std::io::Result<(u64, BufReader<fs::File>)> {
        let file = fs::File::open(path)?;
        Ok((
            file.metadata()?.len(),
            BufReader::with_capacity(1 << 16, file),
        ))
    };
    let (Ok((length, mut a)), Ok((other, mut b))) = (open(a), open(b)) else {
        return false;
    };
    if length != other {
        return false;
    }
    loop {
        let (Ok(from_a), Ok(from_b)) = (a.fill_buf(), b.fill_buf()) else {
            return false;
        };
        let read = from_a.len().min(from_b.len());
        if from_a[..read] != from_b[..read] {
            return false;
        }
        if read == 0 {
            // Equal so far, and at least one has ended: equal if both have.
            return from_a.len() == from_b.len();
        }
        a.consume(read);
        b.consume(read);
    }
}

/// Split what nothing took into the files that become scenes of their own —
/// one per number, and only a number no scene has — and the rest.
fn to_wait(
    spare: Vec<PathBuf>,
    taken: &std::collections::HashSet<usize>,
    may_guess: fn(&Path) -> bool,
) -> (Vec<PathBuf>, Vec<PathBuf>) {
    let mut numbers = std::collections::HashSet::new();
    spare.into_iter().partition(|file| {
        may_guess(file)
            && scene_number(file)
                .is_some_and(|number| !taken.contains(&number) && numbers.insert(number))
    })
}

/// The refusal for a file whose scene already has one of its kind (rule 2).
fn already_holds(source: PathBuf, scene: &str, holding: &str, holder: &str) -> Skipped {
    Skipped {
        reason: format!(
            "scene {scene} already has {holding}, {holder} — nothing is ever replaced, \
             so this one was not copied"
        ),
        source,
    }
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

/// Sort files the way the operator counts them ([`natural_key`]).
///
/// Two with one key are told apart by their whole paths, so which comes first
/// is the same answer whatever order they were handed over in.
pub(crate) fn in_the_order_of_their_names(files: &mut [PathBuf]) {
    files.sort_by_cached_key(|path| (natural_key(path), path.clone()));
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

        let order: Vec<String> = scenes_in(&temp.0.join("p"))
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
            temp.file("IMG_1.jpg", b"j"),
            temp.file("Voice 1.wav", b"a"),
            temp.file("Voice 2.wav", b"a"),
        ];

        let report = add_media(&root, &sources).expect("the drop");

        assert_eq!(report.audio_without_image, 1);
        assert_eq!(temp.names("film"), ["001.jpg", "001.wav"]);
    }

    /// The same mismatch when the files are numbered: `2.wav` says which scene
    /// it is, so it is a scene waiting for its picture (D-193) and not a file
    /// left behind (D-236).
    #[test]
    fn a_numbered_recording_with_no_photo_waits_for_one() {
        let temp = Temp::new("numbered-orphan");
        let root = create_project(&temp.0.join("film")).expect("a new project");
        let sources = vec![
            temp.file("1.jpg", b"j"),
            temp.file("1.wav", b"a"),
            temp.file("2.wav", b"a"),
        ];

        let report = add_media(&root, &sources).expect("the drop");

        assert_eq!(report.audio_without_image, 0);
        assert_eq!(report.waiting_scenes(), 1);
        assert_eq!(temp.names("film"), ["001.jpg", "001.wav", "002.wav"]);
    }

    /// A project folder of numbered lines, as `still import-chapter` leaves it.
    fn lines(temp: &Temp, stems: &[&str]) -> PathBuf {
        for stem in stems {
            temp.file(&format!("film/{stem}.txt"), stem.as_bytes());
        }
        temp.0.join("film")
    }

    /// The reported case of 2026-12-22: 400 lines called `0001.txt`, pictures
    /// called `1.jpg`. Every picture became a silent scene of its own beside
    /// the line it was made for.
    #[test]
    fn a_picture_lands_on_its_line_however_many_zeros_the_line_has() {
        let temp = Temp::new("zeros");
        let root = lines(&temp, &["0001", "0002", "0003"]);

        let report = add_media(
            &root,
            &[temp.file("a/1.jpg", b"one"), temp.file("a/2.jpg", b"two")],
        )
        .expect("the drop");

        assert_eq!(
            temp.names("film"),
            ["0001.jpg", "0001.txt", "0002.jpg", "0002.txt", "0003.txt"]
        );
        assert_eq!(report.image_without_audio, 0, "{report:?}");
        let summary = report.summary();
        assert!(summary.contains("0001 to 0002 by number"), "{summary}");
    }

    /// Unnumbered pictures are still taken in order, and still have to take up
    /// the line's own spelling to be on its scene.
    #[test]
    fn a_picture_placed_in_order_takes_the_waiting_lines_own_name() {
        let temp = Temp::new("zeros-in-order");
        let root = lines(&temp, &["0001", "0002"]);

        add_media(
            &root,
            &[
                temp.file("a/flow a.png", b"a"),
                temp.file("a/flow b.png", b"b"),
            ],
        )
        .expect("the drop");

        assert_eq!(
            temp.names("film"),
            ["0001.png", "0001.txt", "0002.png", "0002.txt"]
        );
    }

    /// A folder that starts at 504 and has holes in it, on a chapter of lines:
    /// every picture goes to its own number and no other line gets one.
    #[test]
    fn numbered_pictures_go_to_their_own_scenes_and_leave_the_gaps_waiting() {
        let temp = Temp::new("gaps");
        let root = lines(&temp, &["0501", "0502", "0503", "0504", "0505"]);

        add_media(
            &root,
            &[temp.file("a/502.jpg", b"b"), temp.file("a/505.jpg", b"e")],
        )
        .expect("the drop");

        assert_eq!(fs::read(root.join("0502.jpg")).expect("502"), b"b");
        assert_eq!(fs::read(root.join("0505.jpg")).expect("505"), b"e");
        assert_eq!(temp.names("film").len(), 7);
    }

    /// The same folder with its lines in the same drop. Position paired line 1
    /// with picture 2 and every later line with the wrong picture.
    #[test]
    fn lines_and_pictures_in_one_drop_pair_by_number_across_a_gap() {
        let temp = Temp::new("one-drop-gaps");
        let root = create_project(&temp.0.join("film")).expect("a new project");
        let mut sources: Vec<PathBuf> = (1..=5)
            .map(|n| temp.file(&format!("a/{n:04}.txt"), format!("line {n}").as_bytes()))
            .collect();
        sources.push(temp.file("a/2.jpg", b"two"));
        sources.push(temp.file("a/4.jpg", b"four"));

        let report = add_media(&root, &sources).expect("the drop");

        assert_eq!(
            temp.names("film"),
            [
                "001.txt", "002.jpg", "002.txt", "003.txt", "004.jpg", "004.txt", "005.txt"
            ]
        );
        assert_eq!(fs::read(root.join("002.txt")).expect("line 2"), b"line 2");
        assert_eq!(fs::read(root.join("004.jpg")).expect("picture 4"), b"four");
        assert_eq!(report.scripts.len(), 2);
        assert_eq!(report.waiting_scenes(), 3);
        assert_eq!(report.script_without_image, 0);
    }

    /// *Import text…* on an empty project, which answered "nothing usable".
    #[test]
    fn numbered_lines_on_their_own_become_scenes_waiting_for_pictures() {
        let temp = Temp::new("lines-only");
        let root = create_project(&temp.0.join("film")).expect("a new project");
        let sources = [
            temp.file("a/0009.txt", b"nine"),
            temp.file("a/0010.txt", b"ten"),
            temp.file("a/notes.txt", b"not a scene"),
        ];

        let report = add_media(&root, &sources).expect("the drop");

        assert!(!report.is_empty());
        assert_eq!(temp.names("film"), ["009.txt", "010.txt"]);
        assert_eq!(report.script_without_image, 1, "notes.txt names no scene");
        let summary = report.summary();
        assert_eq!(
            summary,
            "2 scenes waiting for a picture, 1 file with no photo"
        );
    }

    /// The reported defect (D-257). Scenes 1 to 3 have their pictures and 4 is
    /// waiting; picture 1 is made again and dropped in. It was put on scene 4.
    #[test]
    fn a_new_picture_for_a_done_scene_is_never_put_on_the_next_one() {
        let temp = Temp::new("made-again");
        let root = lines(&temp, &["001", "002", "003", "004", "005"]);
        let first: Vec<PathBuf> = (1..=3)
            .map(|n| temp.file(&format!("a/{n}.png"), format!("old {n}").as_bytes()))
            .collect();
        add_media(&root, &first).expect("the first three");
        let before = temp.names("film");

        let again = temp.file("b/1.png", b"new 1");
        let report = add_media(&root, std::slice::from_ref(&again)).expect("the drop");

        assert_eq!(temp.names("film"), before, "{report:?}");
        assert_eq!(fs::read(root.join("001.png")).expect("001"), b"old 1");
        assert_eq!(report.held, [(again, "001".to_owned())]);
        assert!(!report.is_empty(), "there is something to say about it");
        assert_eq!(
            report.summary(),
            "1 photo not added: scene 001 already has another picture"
        );
    }

    /// The whole folder again with one picture made anew and the missing ones
    /// in it. The one new version sent all of them past the end, as other
    /// scenes' pictures.
    #[test]
    fn one_new_version_does_not_move_the_rest_of_the_folder() {
        let temp = Temp::new("one-anew");
        let root = lines(&temp, &["001", "002", "003", "004", "005"]);
        let mut folder: Vec<PathBuf> = (1..=3)
            .map(|n| temp.file(&format!("a/{n}.png"), format!("old {n}").as_bytes()))
            .collect();
        add_media(&root, &folder).expect("the first three");

        temp.file("a/2.png", b"new 2");
        folder.push(temp.file("a/4.png", b"4"));
        folder.push(temp.file("a/5.png", b"5"));
        let report = add_media(&root, &folder).expect("the folder again");

        assert_eq!(temp.names("film").len(), 10, "{report:?}");
        assert_eq!(fs::read(root.join("002.png")).expect("002"), b"old 2");
        assert_eq!(fs::read(root.join("004.png")).expect("004"), b"4");
        assert_eq!(fs::read(root.join("005.png")).expect("005"), b"5");
        assert_eq!(report.already.len(), 2);
        assert_eq!(report.held.len(), 1);
    }

    /// A second batch that counts from 1 again is not told apart from the first
    /// one made anew. While lines wait, guessing wrong puts pictures on the
    /// wrong ones, so it is said instead.
    #[test]
    fn a_second_batch_that_counts_from_one_is_not_guessed_onto_waiting_lines() {
        let temp = Temp::new("batches");
        let root = lines(&temp, &["001", "002", "003", "004"]);
        add_media(
            &root,
            &[temp.file("a/1.jpg", b"a1"), temp.file("a/2.jpg", b"a2")],
        )
        .expect("the first batch");

        let report = add_media(
            &root,
            &[temp.file("b/1.jpg", b"b1"), temp.file("b/2.jpg", b"b2")],
        )
        .expect("the second batch");

        assert_eq!(fs::read(root.join("001.jpg")).expect("001"), b"a1");
        assert_eq!(temp.names("film").len(), 6);
        assert_eq!(
            report.summary(),
            "2 photos not added: scenes 001 and 002 already have other pictures"
        );
    }

    /// With no line waiting there is nothing to put the wrong picture on, and
    /// the batch goes on the end as it always did.
    #[test]
    fn a_second_batch_that_counts_from_one_is_appended_when_nothing_waits() {
        let temp = Temp::new("batches-photos");
        let root = create_project(&temp.0.join("film")).expect("a new project");
        for batch in ["a", "b"] {
            let drop: Vec<PathBuf> = (1..=2)
                .map(|n| {
                    temp.file(
                        &format!("{batch}/{n}.jpg"),
                        format!("{batch}{n}").as_bytes(),
                    )
                })
                .collect();
            add_media(&root, &drop).expect("the batch");
        }

        assert_eq!(fs::read(root.join("001.jpg")).expect("001"), b"a1");
        assert_eq!(fs::read(root.join("003.jpg")).expect("003"), b"b1");
        assert_eq!(fs::read(root.join("004.jpg")).expect("004"), b"b2");
    }

    /// One photograph with no number in a numbered folder. It made the whole
    /// folder an order, and past the missing picture every one was wrong.
    #[test]
    fn a_photograph_with_no_number_goes_past_the_end_and_moves_nothing() {
        let temp = Temp::new("a-cover");
        let root = lines(&temp, &["001", "002", "003", "004"]);
        let drop: Vec<PathBuf> = ["1", "2", "4", "cover"]
            .iter()
            .map(|name| temp.file(&format!("a/{name}.jpg"), name.as_bytes()))
            .collect();

        add_media(&root, &drop).expect("the drop");

        assert_eq!(fs::read(root.join("004.jpg")).expect("004"), b"4");
        assert!(!root.join("003.jpg").exists(), "its picture did not come");
        assert_eq!(fs::read(root.join("005.jpg")).expect("005"), b"cover");
    }

    /// `3.jpg` beside `3.png`. Both were taken, one after the other, and every
    /// later picture was one scene out.
    #[test]
    fn two_photographs_with_one_number_take_one_scene() {
        let temp = Temp::new("twins");
        let root = lines(&temp, &["001", "002", "003"]);
        let drop: Vec<PathBuf> = ["1.png", "2.png", "2.jpg", "3.png"]
            .iter()
            .map(|name| temp.file(&format!("a/{name}"), name.as_bytes()))
            .collect();

        let report = add_media(&root, &drop).expect("the drop");

        assert_eq!(fs::read(root.join("002.jpg")).expect("002"), b"2.jpg");
        assert!(!root.join("002.png").exists());
        assert_eq!(fs::read(root.join("003.png")).expect("003"), b"3.png");
        assert_eq!(report.skipped.len(), 1);
        assert!(
            report.skipped[0].reason.contains("scene 002 too"),
            "{:?}",
            report.skipped
        );
    }

    /// `scene_4.png` says which scene as plainly as `4.png`.
    #[test]
    fn a_word_for_a_scene_before_the_number_is_the_number() {
        for name in [
            "scene_4",
            "Scene 004",
            "image-4",
            "Panel.4",
            "page#04",
            "SHOT4",
            "4",
        ] {
            assert_eq!(
                scene_number(Path::new(&format!("{name}.png"))),
                Some(4),
                "{name}"
            );
        }
        for name in [
            "IMG_0004",
            "scene",
            "scene four",
            "scene 4b",
            "4 scene",
            "photo",
            "पृष्ठ 4",
        ] {
            assert_eq!(
                scene_number(Path::new(&format!("{name}.png"))),
                None,
                "{name}"
            );
        }

        let temp = Temp::new("words");
        let root = lines(&temp, &["001", "002", "003", "004"]);
        let drop: Vec<PathBuf> = [1, 2, 4]
            .iter()
            .map(|n| temp.file(&format!("a/scene_{n}.png"), format!("{n}").as_bytes()))
            .collect();
        add_media(&root, &drop).expect("the drop");
        assert_eq!(fs::read(root.join("004.png")).expect("004"), b"4");
        assert!(!root.join("003.png").exists());
    }

    /// Pictures 1, 2 and 4 into an empty project, and their lines afterwards.
    /// Picture 4 was called 003 and given line 3.
    #[test]
    fn a_missing_picture_leaves_its_number_free_for_its_line() {
        let temp = Temp::new("pictures-first");
        let root = create_project(&temp.0.join("film")).expect("a new project");
        let pictures: Vec<PathBuf> = [1, 2, 4]
            .iter()
            .map(|n| temp.file(&format!("a/{n}.png"), format!("picture {n}").as_bytes()))
            .collect();
        add_media(&root, &pictures).expect("the pictures");
        let words: Vec<PathBuf> = (1..=4)
            .map(|n| temp.file(&format!("b/{n}.txt"), format!("line {n}").as_bytes()))
            .collect();
        add_media(&root, &words).expect("the lines");

        for n in [1, 2, 4] {
            let picture = fs::read_to_string(root.join(format!("{n:03}.png"))).expect("a picture");
            let line = fs::read_to_string(root.join(format!("{n:03}.txt"))).expect("a line");
            assert_eq!(
                (picture, line),
                (format!("picture {n}"), format!("line {n}"))
            );
        }
        assert!(root.join("003.txt").exists() && !root.join("003.png").exists());

        // And carrying on from where a project ends, with one short again.
        let later: Vec<PathBuf> = [5, 7]
            .iter()
            .map(|n| temp.file(&format!("c/{n}.png"), format!("picture {n}").as_bytes()))
            .collect();
        add_media(&root, &later).expect("two more");
        assert_eq!(fs::read(root.join("007.png")).expect("007"), b"picture 7");
    }

    /// A photograph with no number is not handed a line that has one, when the
    /// numbers are what the drop goes by.
    #[test]
    fn a_numbered_line_is_not_guessed_onto_a_photograph_without_a_number() {
        let temp = Temp::new("line-two");
        let root = create_project(&temp.0.join("film")).expect("a new project");
        let mut drop: Vec<PathBuf> = ["1.jpg", "3.jpg", "boy.jpg"]
            .iter()
            .map(|name| temp.file(&format!("a/{name}"), name.as_bytes()))
            .collect();
        drop.extend(
            (1..=3).map(|n| temp.file(&format!("a/{n}.txt"), format!("line {n}").as_bytes())),
        );

        add_media(&root, &drop).expect("the drop");

        assert_eq!(fs::read(root.join("002.txt")).expect("line 2"), b"line 2");
        assert!(!root.join("002.jpg").exists());
        assert_eq!(fs::read(root.join("004.jpg")).expect("the boy"), b"boy.jpg");
        assert!(!root.join("004.txt").exists());
    }

    /// Six hundred random drops on projects that are part done: pictures made
    /// anew, the same ones again, files with no number, two of one number. No
    /// scene is ever given a picture numbered for another one, nothing that was
    /// there changes, and every file is accounted for (D-257).
    #[test]
    fn no_drop_puts_a_picture_on_another_ones_scene() {
        let mut state = 0x51_7c_c1_b7_27_22_0a_95_u64;
        let mut roll = |sides: u64| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state % sides
        };
        for round in 0..600 {
            let temp = Temp::new(&format!("part-done-{round}"));
            let root = temp.0.join("film");
            fs::create_dir_all(&root).expect("a project");
            let mut before = Vec::new();
            for n in 1..=7 {
                before.push((format!("{n:03}.txt"), format!("line {n}")));
                // The last one always waits.
                if n < 7 && roll(2) == 0 {
                    before.push((format!("{n:03}.png"), format!("picture {n}")));
                }
            }
            for (name, body) in &before {
                temp.file(&format!("film/{name}"), body.as_bytes());
            }
            let mut drop = Vec::new();
            // Some of the folder, from anywhere in it.
            for n in 1 + roll(8)..=8 {
                let word = ["", "scene_", "Image ", "00"][usize::try_from(roll(4)).unwrap_or(0)];
                let body = match roll(4) {
                    0 => continue,
                    1 => format!("picture {n}"),
                    _ => format!("a new picture {n}"),
                };
                drop.push(temp.file(&format!("in/{word}{n}.png"), body.as_bytes()));
                if roll(6) == 0 {
                    let twin = format!("another picture {n}");
                    drop.push(temp.file(&format!("in/{n}.jpg"), twin.as_bytes()));
                }
            }
            if roll(3) == 0 {
                drop.push(temp.file("in/a cover.png", b"no number"));
            }
            if drop.is_empty() {
                continue;
            }

            let report = add_media(&root, &drop).expect("the drop");

            let accounted = report.files().count()
                + report.skipped.len()
                + report.already.len()
                + report.held.len();
            assert_eq!(accounted, drop.len(), "round {round}: {report:?}");
            for (name, body) in &before {
                assert_eq!(
                    &fs::read_to_string(root.join(name)).expect("still there"),
                    body,
                    "round {round}"
                );
            }
            for name in temp.names("film") {
                let path = Path::new(&name);
                if kind_of(path) != Some(Kind::Image) {
                    continue;
                }
                let body = fs::read_to_string(root.join(&name)).expect("a picture");
                let its_own = body
                    .rsplit_once(' ')
                    .and_then(|(_, n)| n.parse::<usize>().ok());
                match its_own {
                    Some(n) => assert_eq!(
                        scene_number(path),
                        Some(n),
                        "round {round}: {name} holds {body:?} — {drop:?}"
                    ),
                    None => assert!(
                        // Onto a waiting line only where that moved nothing.
                        !report.by_number || !root.join(path.with_extension("txt")).exists(),
                        "round {round}: the cover is on a line — {drop:?}"
                    ),
                }
            }
        }
    }

    /// The folder dropped again once the missing pictures were made: the ones
    /// already here are left alone and only the new ones are copied.
    #[test]
    fn a_folder_dropped_again_brings_only_what_is_new() {
        let temp = Temp::new("again");
        let root = lines(&temp, &["001", "002", "003"]);
        let one = temp.file("a/1.jpg", b"one");
        let three = temp.file("a/3.jpg", b"three");
        add_media(&root, &[one.clone(), three.clone()]).expect("the first time");

        let two = temp.file("a/2.jpg", b"two");
        let report = add_media(&root, &[one, two, three]).expect("the second time");

        assert_eq!(report.images.len(), 1, "{report:?}");
        assert_eq!(report.already.len(), 2);
        let summary = report.summary();
        assert!(
            summary.contains("2 photos already on their own scenes"),
            "{summary}"
        );
        assert_eq!(fs::read(root.join("002.jpg")).expect("002"), b"two");
        assert_eq!(temp.names("film").len(), 6);

        // And a third time, with nothing new in it: nothing is added and
        // nothing is wrong. It used to add every picture again as a scene.
        let again: Vec<PathBuf> = (1..=3).map(|n| temp.0.join(format!("a/{n}.jpg"))).collect();
        let report = add_media(&root, &again).expect("the third time");
        assert!(report.images.is_empty() && !report.is_empty());
        assert_eq!(report.summary(), "3 photos already on their own scenes");
        assert_eq!(temp.names("film").len(), 6);
    }

    /// Pictures numbered for a later part, on lines numbered from 001: no
    /// number names a line, so they are taken in order.
    #[test]
    fn numbers_that_name_no_line_are_an_order_and_nothing_more() {
        let temp = Temp::new("part-two");
        let root = lines(&temp, &["001", "002"]);

        add_media(
            &root,
            &[temp.file("a/301.jpg", b"x"), temp.file("a/302.jpg", b"y")],
        )
        .expect("the drop");

        assert_eq!(fs::read(root.join("001.jpg")).expect("001"), b"x");
        assert_eq!(fs::read(root.join("002.jpg")).expect("002"), b"y");
    }

    /// The lines dropped a second time with their pictures. The copy refused
    /// `001.txt` and stopped the whole drop after one picture.
    #[test]
    fn a_line_that_is_already_there_does_not_stop_the_drop() {
        let temp = Temp::new("twice");
        let root = lines(&temp, &["001", "002"]);
        let sources: Vec<PathBuf> = [("1.jpg", "p1"), ("2.jpg", "p2"), ("001.txt", "again")]
            .iter()
            .map(|(name, body)| temp.file(&format!("a/{name}"), body.as_bytes()))
            .collect();

        let report = add_media(&root, &sources).expect("the drop");

        assert_eq!(report.images.len(), 2);
        assert_eq!(fs::read(root.join("001.txt")).expect("the line"), b"001");
        assert_eq!(report.skipped.len(), 1, "{:?}", report.skipped);
        assert!(report.skipped[0].reason.contains("already has its words"));
        assert_eq!(report.filled.len(), 2, "both are spoken, not silent");
    }

    /// A block at a time has to find a difference past the first block, and
    /// a length that differs, and agree on files larger than one block.
    #[test]
    fn two_files_are_the_same_only_when_every_byte_is() {
        let temp = Temp::new("bytes");
        let body = vec![7u8; (1 << 16) * 3 + 11];
        let mut late = body.clone();
        *late.last_mut().expect("a byte") = 8;
        let a = temp.file("a", &body);
        assert!(same_bytes(&a, &temp.file("b", &body)));
        assert!(!same_bytes(&a, &temp.file("c", &late)));
        assert!(!same_bytes(&a, &temp.file("d", &body[1..])));
        assert!(!same_bytes(&a, &temp.0.join("missing")));
        assert!(same_bytes(&temp.file("e", b""), &temp.file("f", b"")));
    }

    /// Four hundred random drops on random projects: every numbered picture is
    /// on its own number's scene, nothing that was there has changed, and every
    /// file handed over is either in the project or accounted for (D-236).
    #[test]
    fn whatever_is_dropped_lands_on_its_own_number_and_nothing_goes_missing() {
        let mut state = 0x9e37_79b9_7f4a_7c15_u64;
        let mut roll = |sides: u64| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state % sides
        };
        for round in 0..400 {
            let temp = Temp::new(&format!("random-{round}"));
            let root = temp.0.join("film");
            fs::create_dir_all(&root).expect("a project");
            let width = 3 + usize::try_from(roll(2)).unwrap_or(0);
            let mut before = Vec::new();
            for n in 1..=8 {
                if roll(3) > 0 {
                    let name = format!("{n:0width$}.txt");
                    temp.file(&format!("film/{name}"), format!("here {n}").as_bytes());
                    before.push((name, format!("here {n}")));
                }
            }
            let mut drop = Vec::new();
            let mut pictures = Vec::new();
            for n in 1..=8 {
                let zeros = 1 + usize::try_from(roll(4)).unwrap_or(0);
                if roll(2) == 0 {
                    pictures.push(n);
                    drop.push(temp.file(
                        &format!("in/{n:0zeros$}.jpg"),
                        format!("picture {n}").as_bytes(),
                    ));
                }
                if roll(3) == 0 {
                    drop.push(temp.file(
                        &format!("in/{n:0zeros$}.txt"),
                        format!("line {n}").as_bytes(),
                    ));
                }
            }

            let report = add_media(&root, &drop).expect("the drop");

            let accounted = report.files().count()
                + report.skipped.len()
                + report.already.len()
                + report.audio_without_image
                + report.script_without_image;
            assert_eq!(accounted, drop.len(), "round {round}: {report:?}");
            for (name, body) in &before {
                assert_eq!(
                    &fs::read_to_string(root.join(name)).expect("still there"),
                    body,
                    "round {round}"
                );
            }
            if !report.by_number {
                continue;
            }
            for n in pictures {
                let found = temp
                    .names("film")
                    .into_iter()
                    .find(|name| {
                        kind_of(Path::new(name)) == Some(Kind::Image)
                            && scene_number(Path::new(name)) == Some(n)
                    })
                    .unwrap_or_else(|| panic!("round {round}: no picture on scene {n}"));
                assert_eq!(
                    fs::read_to_string(root.join(&found)).expect("a picture"),
                    format!("picture {n}"),
                    "round {round}"
                );
                // And the words beside it, where there are any, are its own.
                let stem = stem_of(Path::new(&found));
                if let Ok(words) = fs::read_to_string(root.join(format!("{stem}.txt"))) {
                    assert!(
                        words.ends_with(&format!(" {n}")),
                        "round {round}: {words:?} is under picture {n} — {before:?}, {report:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn a_clock_is_not_a_scene_number() {
        assert_eq!(scene_number(Path::new("0504.txt")), Some(504));
        assert_eq!(scene_number(Path::new("1734922222.jpg")), None);
        assert_eq!(scene_number(Path::new("+7.txt")), None);
        assert_eq!(scene_number(Path::new("IMG_7.jpg")), None);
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
