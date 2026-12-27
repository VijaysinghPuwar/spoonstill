//! Shared support for the integration tests.
//!
//! Test media is built here in Rust rather than by `scripts/gen-fixtures.sh`,
//! for two reasons. The matrix needs durations and sizes the M0 fixture set
//! does not contain; and D-071 puts Windows in scope from M1, where a bash
//! script is not a dependency the test suite may take.
//!
//! Everything is cached under `target/` and written with a temporary-then-
//! rename, so the parallel test threads inside one binary cannot race each
//! other into a half-written file.

#![allow(dead_code)]

use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime};

use spoonstill_media::command::FfmpegCommand;
use spoonstill_media::tools::Tools;

/// Generous ceiling for a single test render.
pub const RENDER_TIMEOUT: Duration = Duration::from_secs(180);

/// The binaries under test.
pub fn tools() -> Tools {
    Tools::from_env()
}

/// Workspace root, from this crate's manifest directory.
pub fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .expect("workspace root is two levels above the media manifest")
        .to_path_buf()
}

/// Where generated test media is cached between runs.
pub fn media_dir() -> PathBuf {
    let dir = workspace_root()
        .join("target")
        .join("spoonstill-test-media");
    std::fs::create_dir_all(&dir).expect("create the test media directory");
    dir
}

/// How many earlier runs' output to keep under one test's directory.
pub const KEEP_RUNS: usize = 3;

/// How recently a run directory must have been touched to be left alone
/// whatever its age rank. A directory written to inside this window may belong
/// to a session that is still going, and the cost of being wrong is that
/// session's evidence.
///
/// Ten minutes rather than an hour, and the number comes from a measurement:
/// the longest-running test process in this crate is
/// `caption_hostile_text` at **34 s**, and the whole media suite is 66 s. A
/// live run's directory is touched as it writes, so ten minutes is more than
/// an order of magnitude clear of anything real. An hour was tried first and
/// is too generous to be a bound — a single afternoon of mutation testing left
/// **58** `motion-matrix` runs and 188 MB, none of them collectable.
pub const SWEEP_GRACE: Duration = Duration::from_secs(10 * 60);

/// A name for this test process, unique against every other one.
///
/// The pid alone is not enough: pids are recycled, and a recycled one would
/// name a directory a previous run had already filled. The wall clock alone is
/// not enough either — two processes can start inside the same millisecond.
/// Together they are unique in practice, and they read as what they are.
fn run_id() -> &'static str {
    static ID: OnceLock<String> = OnceLock::new();
    ID.get_or_init(|| {
        let millis = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .map(|since| since.as_millis())
            .unwrap_or_default();
        format!("run-{}-{millis}", std::process::id())
    })
}

/// A directory for one test's outputs in **one invocation** of it (D-180).
///
/// This used to be `target/spoonstill-test-out/<test>`, a fixed path wiped on
/// entry — so two concurrent copies of one test in one checkout deleted each
/// other's output mid-flight. Measured before it was changed: a second copy of
/// `the_production_recipe_at_1080p_is_frame_exact`, started the moment the
/// first copy's `.partial-` file appeared, gave `[101, 0]` three times out of
/// three, the first copy's `ffprobe` failing on a temporary the second copy's
/// `remove_dir_all` had taken. That matters here because this author runs
/// several models in parallel terminals against one tree: while it stood, any
/// test result from any of those sessions could be wrong in either direction.
///
/// The run id goes **under** the test name rather than above it, so the
/// directory a human looks in is still the one named after the test that
/// failed. Artifacts survive the panic that produced them, which a `TempDir`
/// would not — that is the whole reason to keep writing under `target/`.
///
/// Emptied on entry still, so a rerun cannot pass on a file left behind. The
/// id makes that unconditional rather than merely likely.
pub fn out_dir(test: &str) -> PathBuf {
    let per_test = workspace_root()
        .join("target")
        .join("spoonstill-test-out")
        .join(test);
    sweep_old_runs(&per_test);

    let dir = per_test.join(run_id());
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create the test output directory");
    dir
}

/// Keep the last [`KEEP_RUNS`] runs of one test and collect the rest.
///
/// Both guards are load-bearing and neither is sufficient alone. Without a
/// count, `target/` grows without bound — the fixed path at least held one
/// generation, and this must not trade a race for a disk. Without the grace
/// window, a busy afternoon of four parallel sessions would let one session
/// delete another's output the moment a fourth run started, which is the
/// defect this function exists inside a fix for. A delayed collection is the
/// right way round (D-178).
///
/// Anything here that is not a run directory is from the layout before D-180.
/// It is collected on the same terms rather than left to sit forever.
fn sweep_old_runs(per_test: &Path) {
    sweep_old_runs_within(per_test, KEEP_RUNS, SWEEP_GRACE);
}

/// [`sweep_old_runs`] with its two bounds stated rather than read from a
/// constant, so a test can exhibit a case this machine cannot: every run
/// directory here is seconds old, so the shipped grace window means a test
/// calling the real thing would assert the right property on an input that
/// cannot exhibit the behaviour — D-116's trap, and D-144's answer to it.
pub fn sweep_old_runs_within(per_test: &Path, keep: usize, grace: Duration) {
    let Ok(entries) = std::fs::read_dir(per_test) else {
        return;
    };
    let now = SystemTime::now();
    let old_enough = |when: SystemTime| now.duration_since(when).is_ok_and(|age| age >= grace);

    let mut runs: Vec<(SystemTime, PathBuf)> = Vec::new();
    for entry in entries.flatten() {
        let Ok(when) = entry.metadata().and_then(|m| m.modified()) else {
            continue;
        };
        if entry.file_name().to_string_lossy().starts_with("run-") {
            runs.push((when, entry.path()));
        } else if old_enough(when) {
            let path = entry.path();
            let _ = std::fs::remove_dir_all(&path);
            let _ = std::fs::remove_file(&path);
        }
    }

    runs.sort_by_key(|(when, _)| *when);
    let surplus = runs.len().saturating_sub(keep);
    for (when, path) in runs.into_iter().take(surplus) {
        if old_enough(when) {
            let _ = std::fs::remove_dir_all(path);
        }
    }
}

/// Run an FFmpeg command to completion, panicking with its stderr on failure.
pub fn run(command: FfmpegCommand) -> String {
    let finished = command
        .clone()
        .spawn()
        .expect("ffmpeg must be on PATH, or SPOONSTILL_FFMPEG must name it")
        .wait_until(RENDER_TIMEOUT)
        .expect("ffmpeg finished within the timeout");
    assert!(
        finished.status.success(),
        "ffmpeg failed\n  {}\n{}",
        finished.command,
        finished.stderr
    );
    finished.stderr
}

/// Every in-flight build gets its own temporary. See [`build_cached`].
static BUILD_SEQUENCE: AtomicU64 = AtomicU64::new(0);

/// Write a file through a temporary, so a concurrent reader never sees a
/// partial one and a crashed run leaves no half-built fixture.
///
/// The temporary is unique **per call**, not per process. Three tests in one
/// binary ask for `still(4000, 3000)` at once, and keying the temporary on the
/// process id alone gave all three threads the same path: three FFmpeg
/// processes writing one file, and then a rename of a file another thread
/// still had open. POSIX renames that quite happily, so it passed on macOS
/// forever; Windows refuses with a sharing violation, the `let _ =` swallowed
/// it, and the assert below fired on a fixture nothing had managed to build.
/// This is the exact class of Windows-only mistake D-071 predicted the CI job
/// would surface first — and the three concurrent tests are its regression
/// test, now that the job runs on every push.
fn build_cached(path: &Path, build: impl FnOnce(&Path)) -> PathBuf {
    if path.exists() {
        return path.to_path_buf();
    }
    let temporary = path.with_extension(format!(
        "building-{}-{}.{}",
        std::process::id(),
        BUILD_SEQUENCE.fetch_add(1, Ordering::Relaxed),
        path.extension().unwrap_or_default().to_string_lossy()
    ));
    build(&temporary);
    // Another thread may have won the race; either file is equally valid.
    let _ = std::fs::rename(&temporary, path);
    let _ = std::fs::remove_file(&temporary);
    assert!(path.exists(), "failed to build {}", path.display());
    path.to_path_buf()
}

/// A synthetic still of exactly `width` x `height`.
///
/// `testsrc2` gives sharp edges and gradients, which is what makes zoom
/// stepping (D-032) and black-edge bleed (D-034) visible rather than subtle.
pub fn still(width: u32, height: u32) -> PathBuf {
    let path = media_dir().join(format!("still-{width}x{height}.jpg"));
    build_cached(&path, |temporary| {
        let mut c = FfmpegCommand::new(tools().ffmpeg());
        c.args(["-hide_banner", "-loglevel", "error", "-y", "-f", "lavfi"])
            .arg("-i")
            .arg(format!("testsrc2=size={width}x{height}:rate=1"))
            .args(["-frames:v", "1"])
            .arg(temporary);
        run(c);
    });
    path
}

/// A black still with one white rectangle in its exact centre (D-220).
///
/// What the recap camera is measured with: the rectangle's width on screen is
/// the zoom, read off one row of pixels, so "the shot opens at its own size"
/// is a number a test can check rather than a look somebody judged.
pub fn boxed_still(width: u32, height: u32, box_width: u32, box_height: u32) -> PathBuf {
    let path = media_dir().join(format!(
        "boxed-{width}x{height}-{box_width}x{box_height}.png"
    ));
    build_cached(&path, |temporary| {
        let mut c = FfmpegCommand::new(tools().ffmpeg());
        c.args(["-hide_banner", "-loglevel", "error", "-y", "-f", "lavfi"])
            .arg("-i")
            .arg(format!(
                "color=black:s={width}x{height},drawbox=x={}:y={}:w={box_width}:h={box_height}:color=white:t=fill",
                (width - box_width) / 2,
                (height - box_height) / 2,
            ))
            .args(["-frames:v", "1"])
            .arg(temporary);
        run(c);
    });
    path
}

/// The luma of one row of every frame of `video`, frame by frame.
///
/// Decoded to grey and written to a file beside the video rather than read
/// from a pipe, because the one process boundary (D-011) hands back stderr.
pub fn row_luma(video: &Path, width: u32, row: u32) -> Vec<Vec<u8>> {
    let raw = video.with_extension("row.gray");
    let mut c = FfmpegCommand::new(tools().ffmpeg());
    c.args(["-hide_banner", "-loglevel", "error", "-y"])
        .input(video)
        .arg("-vf")
        .arg(format!("format=gray,crop={width}:1:0:{row}"))
        .args(["-f", "rawvideo"])
        .arg(&raw);
    run(c);
    let bytes = std::fs::read(&raw).expect("the decoded row is readable");
    let _ = std::fs::remove_file(&raw);
    bytes.chunks(width as usize).map(<[u8]>::to_vec).collect()
}

/// The luma of every frame of `video`, all of it, in full range: black is 0.
pub fn luma(video: &Path, width: u32, height: u32) -> Vec<Vec<u8>> {
    let raw = video.with_extension("luma.gray");
    let mut c = FfmpegCommand::new(tools().ffmpeg());
    c.args(["-hide_banner", "-loglevel", "error", "-y"])
        .input(video)
        .args(["-vf", "format=gray", "-f", "rawvideo"])
        .arg(&raw);
    run(c);
    let bytes = std::fs::read(&raw).expect("decoded frames readable");
    let _ = std::fs::remove_file(&raw);
    bytes
        .chunks_exact((width * height) as usize)
        .map(<[u8]>::to_vec)
        .collect()
}

/// The genuinely odd-dimension still that makes the D-033 test non-vacuous.
///
/// `ffmpeg-findings.md` §8b: FFmpeg rounds to even at three independent points,
/// each silently. So this asserts the result rather than trusting it — an even
/// fixture would make the SAR test pass for the wrong reason forever.
pub fn odd_still() -> PathBuf {
    let path = media_dir().join("still-1999x1001-odd.jpg");
    build_cached(&path, |temporary| {
        let mut c = FfmpegCommand::new(tools().ffmpeg());
        c.args(["-hide_banner", "-loglevel", "error", "-y", "-f", "lavfi"])
            .arg("-i")
            .arg("testsrc2=size=2000x1002:rate=1")
            // exact=1, or crop aligns to chroma boundaries and rounds to even.
            .arg("-vf")
            .arg("crop=1999:1001:exact=1")
            // yuvj444p, or 4:2:0 cannot represent odd dimensions and rounds.
            .args(["-pix_fmt", "yuvj444p", "-frames:v", "1"])
            .arg(temporary);
        run(c);
    });

    let probe = spoonstill_media::probe(&tools(), &path, Duration::from_secs(30))
        .expect("the odd still probes");
    let video = probe.video().expect("the odd still has a video stream");
    assert_eq!(
        (video.width, video.height),
        (Some(1999), Some(1001)),
        "the odd-dimension fixture came out even. An even fixture makes the D-033 \
         SAR test vacuous — it would assert SAR 1:1 on a source that could never \
         have produced a bad SAR. See ffmpeg-findings.md §8b."
    );
    path
}

/// A narration track of exactly `seconds`, at the profile's sample rate.
pub fn narration(seconds: f64) -> PathBuf {
    let millis = (seconds * 1000.0).round() as u64;
    let path = media_dir().join(format!("narration-{millis}ms.wav"));
    build_cached(&path, |temporary| {
        let mut c = FfmpegCommand::new(tools().ffmpeg());
        c.args(["-hide_banner", "-loglevel", "error", "-y", "-f", "lavfi"])
            .arg("-i")
            .arg(format!("sine=frequency=220:duration={seconds}"))
            .args(["-ac", "2", "-ar", "48000"])
            .arg(temporary);
        run(c);
    });
    path
}

/// Copy a file to a deliberately hostile name (D-052).
pub fn copy_to(source: &Path, dir: &Path, name: &str) -> PathBuf {
    std::fs::create_dir_all(dir).expect("create the directory");
    let target = dir.join(name);
    std::fs::copy(source, &target).unwrap_or_else(|e| panic!("copy to {}: {e}", target.display()));
    target
}

/// The most a black border can read, with the encoder's own rounding.
pub const VIDEO_BLACK: u32 = 18;

/// Minimum luma across all four 4-pixel borders, for each requested frame.
///
/// A black edge — the D-034 failure — reads as 16 here, not 0: a segment is
/// limited-range video. [`VIDEO_BLACK`] is the line. Verified non-vacuous by
/// `the_black_edge_probe_catches_a_real_letterbox` in `motion_matrix.rs`; the
/// darkest border of a sound render in that matrix reads 22.
///
/// All four borders are checked in a single decode: each is cropped, scaled to
/// a common size with nearest-neighbour so no interpolation can blend a thin
/// black edge into its bright neighbour, and stacked into one image whose
/// minimum luma is therefore the minimum across every border.
pub fn border_luma_minima(path: &Path, width: u32, height: u32, frames: &[u32]) -> Vec<u32> {
    let selector = frames
        .iter()
        .map(|n| format!("eq(n\\,{n})"))
        .collect::<Vec<_>>()
        .join("+");
    let graph = format!(
        "[0:v]select='{selector}',split=4[a][b][c][d];\
         [a]crop={width}:4:0:0,scale=64:64:flags=neighbor[t];\
         [b]crop={width}:4:0:{bottom},scale=64:64:flags=neighbor[bo];\
         [c]crop=4:{height}:0:0,scale=64:64:flags=neighbor[l];\
         [d]crop=4:{height}:{right}:0,scale=64:64:flags=neighbor[r];\
         [t][bo][l][r]vstack=inputs=4,signalstats,\
         metadata=print:key=lavfi.signalstats.YMIN",
        bottom = height.saturating_sub(4),
        right = width.saturating_sub(4),
    );

    let mut c = FfmpegCommand::new(tools().ffmpeg());
    c.args(["-hide_banner", "-v", "info"])
        .input(path)
        .arg("-filter_complex")
        .arg(&graph)
        .args(["-fps_mode", "passthrough", "-f", "null", "-"]);
    let stderr = run(c);

    let minima: Vec<u32> = stderr
        .lines()
        .filter_map(|line| line.split("lavfi.signalstats.YMIN=").nth(1))
        .filter_map(|value| value.trim().parse().ok())
        .collect();

    assert_eq!(
        minima.len(),
        frames.len(),
        "expected one luma reading per requested frame {frames:?}, got {minima:?} \
         for {}. A missing reading means the frame was never decoded, which would \
         make this probe silently pass.",
        path.display()
    );
    minima
}
