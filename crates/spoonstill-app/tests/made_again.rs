//! Films made a second time by real FFmpeg: from what the first render saved
//! (D-249), and with some of that damaged (D-252, D-253).
//!
//! `render_project` also writes to this machine's own log and reads its
//! settings, so each film here is made by this same program run again with a
//! home folder of its own: a test adds no row to anybody's activity log.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use spoonstill_app::surface::Cancel;
use spoonstill_app::{FilmError, FilmEvent, RenderProjectOptions, RenderedFilm, render_project};
use spoonstill_core::captions::SubtitleTheme;
use spoonstill_media::command::FfmpegCommand;
use spoonstill_media::tools::Tools;

/// Names the folder a film is made in, to the program that makes it.
const WORK: &str = "SPOONSTILL_TEST_WORK";
/// Said by that program at its end: a name that matched no test also exits 0.
const DONE: &str = "the film was made and looked at";

/// Run the test called `name` in a process with a home folder of its own.
fn in_a_home_of_its_own(name: &str) {
    let work = std::env::temp_dir().join(format!("spoonstill-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&work);
    let home = work.join("home");
    std::fs::create_dir_all(&home).expect("a home folder");
    let run = Command::new(std::env::current_exe().expect("this program"))
        .args([name, "--exact", "--ignored", "--nocapture"])
        .env(WORK, &work)
        .env("HOME", &home)
        .env("APPDATA", &home)
        .env("XDG_CONFIG_HOME", &home)
        .output()
        .expect("this program runs again");
    let said = String::from_utf8_lossy(&run.stdout);
    assert!(
        run.status.success() && said.contains(DONE),
        "{said}\n{}",
        String::from_utf8_lossy(&run.stderr)
    );
    let _ = std::fs::remove_dir_all(&work);
}

/// What FFmpeg makes of a `lavfi` source.
fn made(source: &str, out: &Path, more: &[&str]) {
    let mut command = FfmpegCommand::new(Tools::from_env().ffmpeg());
    command.args(["-y", "-loglevel", "error", "-f", "lavfi", "-i"]);
    command.arg(source).args(more).arg(out);
    finish(command);
}

fn finish(command: FfmpegCommand) {
    let finished = command
        .spawn()
        .expect("ffmpeg must be on PATH, or SPOONSTILL_FFMPEG must name it")
        .wait_until(Duration::from_secs(60))
        .expect("a picture or a tone in time");
    assert!(finished.status.success(), "{}", finished.stderr);
}

/// A folder of two scenes, one second and two, and the film made of it.
fn two_scenes(work: &Path) -> (PathBuf, RenderProjectOptions) {
    let project = work.join("lighthouse");
    std::fs::create_dir_all(&project).expect("a project folder");
    for (scene, seconds) in [("001", 1), ("002", 2)] {
        let still = "testsrc2=size=1280x720:rate=1";
        made(
            still,
            &project.join(format!("{scene}.png")),
            &["-frames:v", "1"],
        );
        let tone = format!("sine=frequency=440:duration={seconds}");
        made(
            &tone,
            &project.join(format!("{scene}.wav")),
            &["-ar", "48000"],
        );
    }
    let options = RenderProjectOptions {
        out: Some(work.join("film.mp4")),
        short_edge: Some(360),
        ..RenderProjectOptions::for_project(&project)
    };
    (project, options)
}

/// A square picture that says HELLOHELLO low in it, where the captions go.
/// Neither its size nor the place of the letters is a round number of anything.
fn a_sign(work: &Path, out: &Path) {
    const WIDE: usize = 1254;
    const DOT: usize = 8;
    let letters = [
        [
            "#...#", "#...#", "#...#", "#####", "#...#", "#...#", "#...#",
        ],
        [
            "#####", "#....", "#....", "####.", "#....", "#....", "#####",
        ],
        [
            "#....", "#....", "#....", "#....", "#....", "#....", "#####",
        ],
        [
            "#....", "#....", "#....", "#....", "#....", "#....", "#####",
        ],
        [
            ".###.", "#...#", "#...#", "#...#", "#...#", "#...#", ".###.",
        ],
    ];
    let mut luma = vec![40_u8; WIDE * WIDE];
    for (at, letter) in letters.iter().chain(&letters).enumerate() {
        for (row, dots) in letter.iter().enumerate() {
            for (column, _) in dots.char_indices().filter(|(_, c)| *c == '#') {
                let left = 365 + (at * 6 + column) * DOT;
                for line in 0..DOT {
                    let from = (1075 + row * DOT + line) * WIDE + left;
                    luma[from..from + DOT].fill(220);
                }
            }
        }
    }
    let raw = work.join("sign.pgm");
    let mut bytes = format!("P5 {WIDE} {WIDE} 255\n").into_bytes();
    bytes.extend(luma);
    std::fs::write(&raw, bytes).expect("a sign");
    let mut command = FfmpegCommand::new(Tools::from_env().ffmpeg());
    command.args(["-y", "-loglevel", "error"]).input(&raw);
    command.arg(out);
    finish(command);
}

fn film(
    options: &RenderProjectOptions,
    on: impl Fn(FilmEvent) + Sync,
) -> Result<RenderedFilm, FilmError> {
    render_project(options, &Cancel::new(), &on)
}

/// D-249. Where the writing in a picture is was saved to four digits and used
/// to all of them, so the second render of a film nobody had touched put a
/// caption a hair away from where the first had it, and drew the scene again:
/// seven of the 572 of a real film.
#[test]
fn a_film_nobody_touched_is_made_again_from_what_was_saved() {
    in_a_home_of_its_own("film_made_twice");
}

#[test]
#[ignore = "run by the test above it, with a home folder of its own"]
fn film_made_twice() {
    let Some(work) = std::env::var_os(WORK).map(PathBuf::from) else {
        return;
    };
    let project = work.join("harbour");
    std::fs::create_dir_all(&project).expect("a project folder");
    a_sign(&work, &project.join("001.png"));
    let tone = "sine=frequency=440:duration=4";
    made(tone, &project.join("001.wav"), &["-ar", "48000"]);
    // The move is said, or it hangs on the picture's bytes, which are this
    // FFmpeg's own: one of the moves takes the sign out of the captions' way.
    std::fs::write(
        project.join("scenes.csv"),
        "image,audio_file,zoom_direction,zoom_anchor,caption\n\
         001.png,001.wav,zoom-in,center,The baker's youngest son carried twenty loaves up the hill.\n",
    )
    .expect("its one scene");
    let options = RenderProjectOptions {
        out: Some(work.join("film.mp4")),
        short_edge: Some(360),
        subtitles: Some(true),
        subtitle_theme: Some(SubtitleTheme::Episode),
        ..RenderProjectOptions::for_project(&project)
    };
    let first = film(&options, |_| {}).expect("a film");
    let bytes = std::fs::read(&first.path).expect("the film");
    let again = film(&options, |_| {}).expect("the film again");
    assert_eq!((first.reused_segments, again.reused_segments), (0, 1));
    assert!(bytes == std::fs::read(&again.path).expect("the film"));

    // And its caption did step aside for the sign.
    let logs = std::fs::read_dir(project.join(".spoonstill").join("logs")).expect("its log");
    let said: String = logs
        .map(|log| std::fs::read_to_string(log.expect("a log").path()).expect("its lines"))
        .collect();
    let moved = said.matches("subtitles moved clear of writing").count();
    assert_eq!(moved, 2, "{said}");
    println!("{DONE}");
}

/// Put a hole in the picture of the longer scene, its header left whole: only
/// the join can tell (D-178).
fn damage(project: &Path) -> PathBuf {
    let saved = project.join(".spoonstill").join("segments");
    let mut segments: Vec<PathBuf> = std::fs::read_dir(&saved)
        .expect("the saved scenes")
        .map(|entry| entry.expect("a saved scene").path())
        .collect();
    segments.sort_by_key(|path| std::fs::metadata(path).expect("a size").len());
    assert_eq!(segments.len(), 2, "{segments:?}");
    let longer = segments.pop().expect("the longer one");
    let mut bytes = std::fs::read(&longer).expect("its bytes");
    let size = bytes.len();
    bytes[size / 3..size * 2 / 3].fill(0);
    std::fs::write(&longer, bytes).expect("damaged");
    longer
}

/// D-253. The picture of the damaged scene was replaced while the film was
/// being made, so the scene drawn again is another one with another name, and
/// the join has to be told of it. It used to be asked for the damaged file,
/// which had just been deleted, and the film failed.
#[test]
fn a_damaged_scene_whose_picture_changed_meanwhile_is_drawn_as_it_is_now() {
    in_a_home_of_its_own("film_whose_picture_changed");
}

#[test]
#[ignore = "run by the test above it, with a home folder of its own"]
fn film_whose_picture_changed() {
    let Some(work) = std::env::var_os(WORK).map(PathBuf::from) else {
        return;
    };
    let (project, options) = two_scenes(&work);
    film(&options, |_| {}).expect("a film");
    damage(&project);

    let replaced = AtomicBool::new(false);
    let again = film(&options, |event| {
        if matches!(event, FilmEvent::Joining { .. }) && !replaced.swap(true, Ordering::SeqCst) {
            let picture = "mandelbrot=size=1280x720:rate=1";
            made(picture, &project.join("002.png"), &["-frames:v", "1"]);
        }
    })
    .expect("the scene is drawn again and the film made");
    assert_eq!((again.frames, again.reused_segments), (90, 1));
    assert_eq!(again.reused_audio, 2);

    // To the byte, the film of that folder made from nothing.
    let bytes = std::fs::read(&again.path).expect("the film");
    std::fs::remove_dir_all(project.join(".spoonstill")).expect("nothing saved");
    let fresh = film(&options, |_| {}).expect("a film from nothing");
    assert!(bytes == std::fs::read(&fresh.path).expect("the film"));
    println!("{DONE}");
}

/// D-253. A damaged scene that cannot be deleted would only be found again, so
/// the run ends there and says what to do. It used to say that the file had
/// been discarded, and that the scene was being drawn again.
#[cfg(any(windows, target_os = "macos"))]
#[test]
fn a_damaged_scene_that_cannot_be_deleted_is_said_to_be_there_still() {
    in_a_home_of_its_own("film_whose_damaged_scene_stays");
}

#[cfg(any(windows, target_os = "macos"))]
#[test]
#[ignore = "run by the test above it, with a home folder of its own"]
fn film_whose_damaged_scene_stays() {
    let Some(work) = std::env::var_os(WORK).map(PathBuf::from) else {
        return;
    };
    let (project, options) = two_scenes(&work);
    film(&options, |_| {}).expect("a film");
    let damaged = damage(&project);

    let warned = AtomicBool::new(false);
    let outcome = undeletable(&damaged, || {
        film(&options, |event| {
            if matches!(event, FilmEvent::Warned { .. }) {
                warned.store(true, Ordering::SeqCst);
            }
        })
    });
    let error = outcome.expect_err("the damaged scene is still there");
    assert!(damaged.exists());
    assert!(!warned.load(Ordering::SeqCst), "nothing was drawn again");
    let said = error.to_string();
    assert!(said.contains("could not be deleted"), "{said}");
    assert!(!said.contains("discarded"), "{said}");
    println!("{DONE}");
}

/// While another program has it open, for one that does not share.
#[cfg(windows)]
fn undeletable<T>(file: &Path, work: impl FnOnce() -> T) -> T {
    use std::os::windows::fs::OpenOptionsExt;

    const FILE_SHARE_READ: u32 = 1;
    let _held = std::fs::OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .open(file)
        .expect("held open");
    work()
}

/// While it is locked, as Finder's Get Info does it.
#[cfg(target_os = "macos")]
fn undeletable<T>(file: &Path, work: impl FnOnce() -> T) -> T {
    let set = |flag: &str| {
        let changed = Command::new("/usr/bin/chflags")
            .arg(flag)
            .arg(file)
            .status();
        assert!(changed.expect("chflags runs").success(), "{flag}");
    };
    set("uchg");
    let outcome = work();
    set("nouchg");
    outcome
}
