//! The one place in spoonstill that spawns a process (D-011, D-012).
//!
//! # Argument vectors, never shell strings
//!
//! Every argument is an [`OsString`]. There is no method on [`FfmpegCommand`]
//! that takes a whole command line, and no code path here reaches `sh -c` or
//! `cmd /c`. That is not a convention — `tests/no_shell_strings.rs` reads this
//! crate's own source and fails if a second module learns to spawn.
//!
//! It matters because D-052 treats hostile input as normal: `ünïcode spaced
//! 名前.jpg` is a fixture, not an edge case. Through an argument vector that
//! filename is data and can never become syntax. Through a formatted string it
//! is one apostrophe away from being a command.
//!
//! # What is retained, and why
//!
//! Raw stderr is captured in full, always — even when `-progress` is parsed.
//! A parser-classified log level is not a substitute for exit status plus
//! output validation, because the interesting FFmpeg failures do not announce
//! themselves at `error` level. D-041's silent concat is exactly that shape.
//!
//! # Cancellation (D-045)
//!
//! Graceful, then forced, then clean: [`FfmpegChild::quit`] writes `q` to
//! FFmpeg's stdin and lets it finalize; [`FfmpegChild::cancel`] escalates to
//! [`FfmpegChild::kill`] once a deadline passes. `q`-on-stdin rather than a
//! signal because there is no portable way to send SIGINT to a child on
//! Windows, and D-071 puts Windows in scope from M1.

use std::ffi::{OsStr, OsString};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crate::error::MediaError;

/// One spawn at a time, across every thread (D-228).
///
/// macOS has no `pipe2`. `std` makes a child's three pipes with `pipe` and
/// marks each close-on-exec a call later, so a second thread that forks inside
/// that window hands *its* child the first one's pipe ends. The first child's
/// pipes then stay open for as long as that stranger lives: its stdin never
/// ends, and the threads draining its stdout and stderr never reach the end.
///
/// Between two encoders that is a short wait, and nobody saw it. With a helper
/// that lives as long as the render (D-227) it is a render that never returns.
/// Measured: an eight-scene film whose every segment was written sat at 0% CPU
/// for ten minutes, joining the reader of a helper that had already exited,
/// while the helper started beside it held that pipe's other end as fd 21.
///
/// Holding this across `Command::spawn` puts the making of the pipes, the
/// marking and the fork in one critical section, so no child started here can
/// inherit another's. Every process this workspace starts is started here.
static SPAWNING: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// The first gap between two looks at a child (D-149).
///
/// `std::process::Child` has no portable timed wait, so waiting is a poll —
/// and a poll interval is a **floor under every child this program starts**.
/// The old constant's own comment said the interval *"is irrelevant against a
/// multi-second encode"*, which is true of an encode and false of everything
/// else: `still validate` spawns two `ffprobe` calls per scene and touches no
/// encoder at all, so a probe that finishes in 23 ms was noticed at 40.
const FIRST_POLL: Duration = Duration::from_millis(1);

/// The longest gap, which is what a long encode settles at.
///
/// The 20 ms is kept, because the original reasoning for it is still right:
/// against a four-second segment the interval buys nothing and a tight loop
/// would spend a core watching. What changed is that a child now has to *last*
/// before it pays that price.
const MAX_POLL: Duration = Duration::from_millis(20);

/// How much of a child's life we are willing to spend not noticing it ended.
///
/// One eighth: a look is never further from the last one than an eighth of how
/// long this child has already run. That makes the *latency* proportional to
/// the wait rather than fixed, which is the actual shape of the problem — a
/// 25 ms probe and a four-second encode want completely different intervals and
/// neither wants a constant.
const POLL_SHARE: u32 = 8;

/// The gap before the next look at a child (D-149).
///
/// `clamp(waited / 8, 1 ms, 20 ms)`, and `waited` is the time this loop has
/// **slept**, not the clock — so the schedule is a function of how many times
/// it has been asked and can be asserted exactly. A test that read the clock
/// would fail on a shared runner for reasons that are not defects.
///
/// A plain doubling from 1 ms was tried first and is not enough: 1, 2, 4, 8,
/// 16 reaches the 20 ms ceiling after **31 ms of cumulative wait**, which is
/// exactly where a probe lives, so it gives most of the win back. Measured
/// numbers for all three schedules are in D-149.
///
/// Deliberately not configurable, for the reason the old constant gave: tuning
/// it would mean someone was using it as a scheduler.
#[derive(Debug, Clone, Copy)]
struct Backoff {
    waited: Duration,
}

impl Backoff {
    const fn new() -> Self {
        Backoff {
            waited: Duration::ZERO,
        }
    }

    /// The gap this look will wait, and the state for the one after it.
    fn next(&mut self) -> Duration {
        let gap = (self.waited / POLL_SHARE).clamp(FIRST_POLL, MAX_POLL);
        self.waited += gap;
        gap
    }

    fn sleep(&mut self) {
        std::thread::sleep(self.next());
    }
}

/// Cap on retained stderr per child.
///
/// FFmpeg can emit megabytes of per-frame warnings on a damaged input. Keeping
/// all of it would let one bad file in a 500-scene batch exhaust memory, so the
/// tail is kept — which is where the cause always is — and the truncation is
/// announced rather than silent.
const STDERR_CAP: usize = 256 * 1024;

/// A command under construction. Arguments only; never a command line.
#[derive(Debug, Clone)]
pub struct FfmpegCommand {
    program: PathBuf,
    args: Vec<OsString>,
    /// Whether to attach `-progress pipe:1`, set when the caller wants events.
    progress: bool,
}

impl FfmpegCommand {
    /// Start building an invocation of `program`.
    #[must_use]
    pub fn new(program: impl Into<PathBuf>) -> Self {
        Self {
            program: program.into(),
            args: Vec::new(),
            progress: false,
        }
    }

    /// Append one argument.
    ///
    /// Takes `AsRef<OsStr>` rather than `AsRef<str>` on purpose: a path on
    /// either platform can contain bytes that are not valid UTF-8, and forcing
    /// them through `String` would either lose them or refuse the file.
    pub fn arg(&mut self, arg: impl AsRef<OsStr>) -> &mut Self {
        self.args.push(arg.as_ref().to_os_string());
        self
    }

    /// Append several arguments.
    pub fn args<I, S>(&mut self, args: I) -> &mut Self
    where
        I: IntoIterator<Item = S>,
        S: AsRef<OsStr>,
    {
        for arg in args {
            self.arg(arg);
        }
        self
    }

    /// Append an input file. Exists so `-i` and its path cannot drift apart.
    pub fn input(&mut self, path: &Path) -> &mut Self {
        self.arg("-i").arg(path)
    }

    /// Request machine-readable progress on stdout.
    pub fn with_progress(&mut self) -> &mut Self {
        self.progress = true;
        self
    }

    /// The arguments, in order, for tests and for the cache key.
    #[must_use]
    pub fn arguments(&self) -> &[OsString] {
        &self.args
    }

    /// The program that will be executed.
    #[must_use]
    pub fn program(&self) -> &Path {
        &self.program
    }

    /// A safely escaped, paste-ready form of this command.
    ///
    /// For humans and logs only — it is never parsed, never re-executed, and
    /// never the thing that reaches the OS. Modelled on lossless-cut's
    /// `LastCommands` panel: when a render fails at scene 147 the operator's
    /// first move is to run that exact command in a terminal, and if we make
    /// them reconstruct it by hand they will reconstruct it wrong.
    #[must_use]
    pub fn display(&self) -> String {
        let mut out = shell_quote(&self.program.as_os_str().to_string_lossy());
        if self.progress {
            out.push_str(" -progress pipe:1");
        }
        for arg in &self.args {
            out.push(' ');
            out.push_str(&shell_quote(&arg.to_string_lossy()));
        }
        out
    }

    /// Spawn the child, taking its pipes and starting the retention threads.
    ///
    /// # Errors
    ///
    /// [`MediaError::BinaryMissing`] when the program cannot be executed —
    /// reported with the exact path tried, because a missing bundled binary and
    /// a missing `PATH` entry need different fixes.
    pub fn spawn(&self) -> Result<FfmpegChild, MediaError> {
        self.spawn_inner(false).map(|(child, _)| child)
    }

    /// Spawn the child and stream its stdout one UTF-8 line at a time, while
    /// still retaining stderr on its own thread. Used by the local voice kit
    /// both to report live picture-reading progress and to talk to a warm
    /// render-scoped worker over stdin/stdout without leaving orphan processes.
    ///
    /// # Errors
    ///
    /// As [`FfmpegCommand::spawn`].
    pub fn spawn_lines(&self) -> Result<(FfmpegChild, Receiver<String>), MediaError> {
        let (child, rx) = self.spawn_inner(true)?;
        // `spawn_inner(true)` always builds the line channel.
        let (_, fallback) = channel();
        Ok((child, rx.unwrap_or(fallback)))
    }

    fn spawn_inner(
        &self,
        stream_lines: bool,
    ) -> Result<(FfmpegChild, Option<Receiver<String>>), MediaError> {
        let display = self.display();
        let mut command = Command::new(&self.program);
        if self.progress {
            command.arg("-progress").arg("pipe:1");
        }
        command.args(&self.args);
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        hide_console_window(&mut command);

        let spawned = {
            let _one_at_a_time = SPAWNING
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            command.spawn()
        };
        let mut child = spawned.map_err(|source| {
            if source.kind() == std::io::ErrorKind::NotFound {
                MediaError::BinaryMissing {
                    tool: tool_name(&self.program),
                    tried: self.program.clone(),
                    source,
                }
            } else {
                MediaError::Spawn {
                    command: display.clone(),
                    source,
                }
            }
        })?;

        // Both pipes are drained on their own threads from the moment the child
        // starts. Reading them in sequence after `wait()` deadlocks the moment
        // either fills its OS buffer, and a filter graph that is warning per
        // frame fills stderr in seconds.
        let stderr = child.stderr.take().map(spawn_stderr_reader);
        let (progress_tx, progress_rx) = channel();
        let mut lines_rx = None;

        // stdout is machine-readable progress, line-streamed output, or the
        // tool's whole answer — `ffprobe` writes its JSON there. Every form is
        // drained on a thread; none is ever left unread.
        let (progress_thread, stdout) = match child.stdout.take() {
            Some(stdout) if stream_lines => {
                let (line_tx, rx) = channel();
                lines_rx = Some(rx);
                (Some(spawn_line_reader(stdout, line_tx)), None)
            }
            Some(stdout) if self.progress => {
                (Some(spawn_progress_reader(stdout, progress_tx)), None)
            }
            Some(stdout) => (None, Some(spawn_stdout_reader(stdout))),
            None => (None, None),
        };

        Ok((
            FfmpegChild {
                child,
                program: program_name(&self.program),
                display,
                stderr,
                stdout,
                progress_rx,
                progress_thread,
            },
            lines_rx,
        ))
    }
}

/// A program's own name, for a message that has to say which one failed
/// (D-150).
///
/// The file name of the path we actually launched. `tools::locate` resolves a
/// bare name to an absolute path (D-103), so the whole path is the wrong thing
/// to put in a sentence and the last component is the right one.
fn program_name(program: &Path) -> String {
    program
        .file_stem()
        .or_else(|| program.file_name())
        .map_or_else(
            || program.display().to_string(),
            |n| n.to_string_lossy().into_owned(),
        )
}

/// A running child, retained rather than waited on immediately.
///
/// Retention is the point: a handle that only offers "run to completion" cannot
/// implement D-045's ladder, cannot report progress, and cannot be supervised
/// by a queue that owns several of them.
#[derive(Debug)]
pub struct FfmpegChild {
    child: Child,
    /// The program's own name — `ffmpeg`, `ffprobe`, `edge-tts` (D-150).
    program: String,
    display: String,
    stderr: Option<JoinHandle<String>>,
    stdout: Option<JoinHandle<Vec<u8>>>,
    progress_rx: Receiver<Progress>,
    progress_thread: Option<JoinHandle<()>>,
}

/// One `-progress` report from a running encode.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Progress {
    /// Frames written so far.
    pub frame: Option<u64>,
    /// Output timestamp in microseconds.
    pub out_time_us: Option<i64>,
    /// Encoding speed as a multiple of realtime.
    pub speed: Option<f64>,
    /// True on the final report of the run.
    pub done: bool,
}

/// What a finished child left behind.
#[derive(Debug)]
pub struct Finished {
    /// Exit status as reported by the OS.
    pub status: ExitStatus,
    /// Raw stdout. Empty when `-progress` was requested instead.
    pub stdout: Vec<u8>,
    /// Raw stderr, retained in full up to [`STDERR_CAP`].
    pub stderr: String,
    /// The paste-ready command, carried so callers can report it.
    pub command: String,
    /// Which program this was — `ffmpeg`, `ffprobe`, `edge-tts` (D-150).
    ///
    /// Carried rather than parsed back out of [`Self::command`], which is
    /// shell-quoted and would have to be un-quoted to be read.
    pub program: String,
}

/// A cancellation flag shared with whoever handles Ctrl-C (D-045).
///
/// Deliberately trivial: the interesting part of cancellation is the ladder in
/// [`FfmpegChild::cancel`] and the cleanup each caller does, not the
/// signalling.
///
/// It lives here rather than in `scene` because by D-186 four things consult
/// it — the scene render, the join, the importer's probe pool and the speech
/// provider — and three of them are nowhere near a scene. `scene::Cancel`
/// still resolves, so nothing that names it had to move.
#[derive(Debug, Clone, Default)]
pub struct Cancel(Arc<AtomicBool>);

impl Cancel {
    /// A fresh, unset flag.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }
    /// Request cancellation. Safe to call from a signal handler.
    pub fn request(&self) {
        self.0.store(true, Ordering::SeqCst);
    }
    /// Whether cancellation has been requested.
    #[must_use]
    pub fn is_requested(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }

    /// Sleep for `total`, or until cancellation is asked for.
    ///
    /// D-094's backoff between speech attempts grows to seconds, and a pause
    /// that cannot be interrupted is a pause an operator waits out after
    /// pressing Stop. Checked at [`CANCEL_POLL`], which is the cadence
    /// everything else here looks at the flag.
    pub fn sleep(&self, total: Duration) {
        let deadline = Instant::now() + total;
        while Instant::now() < deadline && !self.is_requested() {
            std::thread::sleep(CANCEL_POLL.min(deadline.saturating_duration_since(Instant::now())));
        }
    }
}

/// How long a cancelled child may take to finalize before it is killed.
///
/// FFmpeg needs a moment to flush and close the MP4 after `q`. Two seconds is
/// generous for that and short enough that a user pressing Ctrl-C does not
/// wonder whether it worked.
pub const CANCEL_GRACE: Duration = Duration::from_secs(2);

/// How often a wait looks at the cancellation flag.
///
/// The cadence `scene.rs` has polled at since D-045, and the ceiling
/// `Backoff` settles on: against work measured in seconds a 20 ms wait is not
/// a cost, and nothing here busy-waits — the thread is asleep between looks.
pub const CANCEL_POLL: Duration = Duration::from_millis(20);

impl FfmpegChild {
    /// The paste-ready form of the command that started this child.
    #[must_use]
    pub fn display(&self) -> &str {
        &self.display
    }

    /// Progress reports, if `-progress` was requested.
    #[must_use]
    pub fn progress(&self) -> &Receiver<Progress> {
        &self.progress_rx
    }

    /// Ask FFmpeg to stop and finalize its output, the way `q` at the terminal
    /// does. Graceful: the file it has written so far is closed properly.
    ///
    /// # Errors
    ///
    /// Returns the underlying error if stdin has already been closed — which
    /// simply means the child is already on its way out.
    pub fn quit(&mut self) -> std::io::Result<()> {
        if let Some(mut stdin) = self.child.stdin.take() {
            stdin.write_all(b"q")?;
            stdin.flush()?;
        }
        Ok(())
    }

    /// Take the child's stdin, to feed it frames (D-225). Once taken,
    /// [`FfmpegChild::quit`] cannot ask for a graceful stop; the feeder ends
    /// the input instead, which FFmpeg finishes on just the same.
    pub fn take_stdin(&mut self) -> Option<std::process::ChildStdin> {
        self.child.stdin.take()
    }

    /// Force the child to stop. Nothing is finalized.
    ///
    /// # Errors
    ///
    /// Returns the underlying error if the child cannot be signalled.
    pub fn kill(&mut self) -> std::io::Result<()> {
        self.child.kill()
    }

    /// Whether the child has exited, without blocking.
    ///
    /// # Errors
    ///
    /// Returns the underlying error if the child cannot be inspected.
    pub fn try_status(&mut self) -> std::io::Result<Option<ExitStatus>> {
        self.child.try_wait()
    }

    /// Wait for the child to exit, however long it takes.
    ///
    /// # Errors
    ///
    /// Returns [`MediaError::Spawn`] if the child cannot be waited on.
    pub fn wait(mut self) -> Result<Finished, MediaError> {
        let status = self.child.wait().map_err(|source| MediaError::Spawn {
            command: self.display.clone(),
            source,
        })?;
        Ok(self.finish(status))
    }

    /// Wait up to `limit`, then give up and report a timeout.
    ///
    /// The child is killed on timeout rather than left running: an orphaned
    /// FFmpeg holding a partial file is exactly the "valid-looking stub" that
    /// D-045 forbids.
    ///
    /// # Errors
    ///
    /// [`MediaError::Timeout`] if `limit` expires first.
    pub fn wait_until(mut self, limit: Duration) -> Result<Finished, MediaError> {
        let deadline = Instant::now() + limit;
        let mut backoff = Backoff::new();
        loop {
            match self.child.try_wait() {
                Ok(Some(status)) => return Ok(self.finish(status)),
                Ok(None) => {}
                Err(source) => {
                    return Err(MediaError::Spawn {
                        command: self.display.clone(),
                        source,
                    });
                }
            }
            if Instant::now() >= deadline {
                let _ = self.kill();
                let _ = self.child.wait();
                return Err(MediaError::Timeout {
                    command: self.display.clone(),
                    waited: limit,
                });
            }
            backoff.sleep();
        }
    }

    /// Wait up to `limit`, giving up early if cancellation is asked for.
    ///
    /// [`FfmpegChild::wait_until`] consults a clock and nothing else, which is
    /// why the join could not be stopped (D-181) and why an in-flight
    /// `edge-tts` call ran to completion after Stop (D-186). This is that wait
    /// with the flag added, in **one** place: `scene.rs` has had its own loop
    /// since D-045 and keeps it, because that loop also drains progress and
    /// cannot be expressed here — but a third copy for speech and a fourth for
    /// the join is exactly the drift this codebase keeps paying for (D-111).
    ///
    /// On cancellation the child goes through D-045's ladder — ask, wait,
    /// force — before this returns, so nothing is left holding a temporary.
    /// The killed child's stderr is dropped: on this path it is FFmpeg saying
    /// it is exiting, and the error already names the command.
    ///
    /// # Errors
    ///
    /// [`MediaError::Cancelled`] if the flag was set, [`MediaError::Timeout`]
    /// if `limit` expired first, and whatever the wait itself reports.
    pub fn wait_until_cancellable(
        self,
        limit: Duration,
        cancel: &Cancel,
    ) -> Result<Finished, MediaError> {
        self.wait_until_cancellable_with(limit, cancel, CANCEL_GRACE)
    }

    /// [`FfmpegChild::wait_until_cancellable`], with the ladder's grace stated.
    ///
    /// The grace exists for FFmpeg, which reads the `q` it is sent and needs a
    /// moment to finish the file it is writing. A program that reads nothing
    /// on stdin — `edge-tts` — cannot use it, so for that program the grace is
    /// pure waiting: two seconds after every Stop that lands mid-request
    /// (found as a flaky test, D-206). Pass `Duration::ZERO` for such a child
    /// and it is forced at once.
    ///
    /// # Errors
    ///
    /// As [`FfmpegChild::wait_until_cancellable`].
    pub fn wait_until_cancellable_with(
        mut self,
        limit: Duration,
        cancel: &Cancel,
        grace: Duration,
    ) -> Result<Finished, MediaError> {
        let deadline = Instant::now() + limit;
        loop {
            if cancel.is_requested() {
                let command = self.display.clone();
                let _ = self.cancel(grace);
                return Err(MediaError::Cancelled { command });
            }
            match self.child.try_wait() {
                Ok(Some(status)) => return Ok(self.finish(status)),
                Ok(None) => {}
                Err(source) => {
                    return Err(MediaError::Spawn {
                        command: self.display.clone(),
                        source,
                    });
                }
            }
            if Instant::now() >= deadline {
                let _ = self.kill();
                let _ = self.child.wait();
                return Err(MediaError::Timeout {
                    command: self.display.clone(),
                    waited: limit,
                });
            }
            std::thread::sleep(CANCEL_POLL);
        }
    }

    /// D-045's ladder in one call: ask nicely, wait, then force.
    ///
    /// Returns once the child is genuinely gone. Cleaning up whatever it wrote
    /// is the caller's job, because only the caller knows which path was the
    /// real output and which was the temporary one.
    pub fn cancel(mut self, grace: Duration) -> Finished {
        let _ = self.quit();
        let deadline = Instant::now() + grace;
        let mut backoff = Backoff::new();
        loop {
            match self.child.try_wait() {
                Ok(Some(status)) => return self.finish(status),
                Ok(None) => {}
                Err(_) => break,
            }
            if Instant::now() >= deadline {
                break;
            }
            backoff.sleep();
        }
        let _ = self.kill();
        let status = self.child.wait().ok();
        match status {
            Some(status) => self.finish(status),
            // The child is gone but the OS would not tell us how. Report the
            // stderr we retained anyway; it is the part with the answer in it.
            None => {
                let (stdout, stderr) = self.collect_output();
                Finished {
                    status: ExitStatus::default(),
                    stdout,
                    stderr,
                    command: self.display.clone(),
                    program: self.program.clone(),
                }
            }
        }
    }

    fn finish(&mut self, status: ExitStatus) -> Finished {
        let (stdout, stderr) = self.collect_output();
        Finished {
            status,
            stdout,
            stderr,
            command: self.display.clone(),
            program: self.program.clone(),
        }
    }

    /// Join every retention thread. Called once, after the child has exited, so
    /// the pipes are at EOF and no join can block.
    fn collect_output(&mut self) -> (Vec<u8>, String) {
        if let Some(handle) = self.progress_thread.take() {
            let _ = handle.join();
        }
        let stdout = self
            .stdout
            .take()
            .and_then(|h| h.join().ok())
            .unwrap_or_default();
        let stderr = self
            .stderr
            .take()
            .and_then(|h| h.join().ok())
            .unwrap_or_default();
        (stdout, stderr)
    }
}

impl Finished {
    /// Turn a non-zero exit into a [`MediaError`] carrying the retained stderr.
    ///
    /// # Errors
    ///
    /// [`MediaError::Exit`] when the status is not success.
    pub fn ok(self) -> Result<Self, MediaError> {
        if self.status.success() {
            Ok(self)
        } else {
            Err(MediaError::Exit {
                program: self.program,
                command: self.command,
                code: self.status.code(),
                stderr: self.stderr,
            })
        }
    }
}

fn spawn_stderr_reader(stderr: std::process::ChildStderr) -> JoinHandle<String> {
    std::thread::spawn(move || {
        let mut buffer = Vec::with_capacity(8 * 1024);
        let mut reader = BufReader::new(stderr);
        let mut chunk = [0_u8; 8 * 1024];
        let mut truncated = false;
        while let Ok(read) = reader.read(&mut chunk) {
            if read == 0 {
                break;
            }
            buffer.extend_from_slice(&chunk[..read]);
            if buffer.len() > STDERR_CAP {
                // Keep the tail: the cause of an FFmpeg failure is at the end,
                // and the head is banner and stream metadata.
                let excess = buffer.len() - STDERR_CAP;
                buffer.drain(..excess);
                truncated = true;
            }
        }
        let mut text = String::from_utf8_lossy(&buffer).into_owned();
        if truncated {
            text.insert_str(0, "[earlier stderr dropped — retained the last 256 KiB]\n");
        }
        text
    })
}

fn spawn_stdout_reader(stdout: std::process::ChildStdout) -> JoinHandle<Vec<u8>> {
    std::thread::spawn(move || {
        let mut buffer = Vec::with_capacity(8 * 1024);
        let mut reader = BufReader::new(stdout);
        let _ = reader.read_to_end(&mut buffer);
        buffer
    })
}

fn spawn_line_reader(stdout: std::process::ChildStdout, tx: Sender<String>) -> JoinHandle<()> {
    std::thread::spawn(move || {
        let mut reader = BufReader::new(stdout);
        let mut line = Vec::new();
        // Read as bytes, not as `lines()`: that ends at the first line that
        // is not UTF-8, and a child whose pipe is no longer read stops at the
        // next full buffer. A stray byte costs one character of one line.
        while matches!(reader.read_until(b'\n', &mut line), Ok(n) if n > 0) {
            let text = String::from_utf8_lossy(&line);
            // A receiver that has gone away is no reason to stop reading
            // either: the pipe is drained to its end, so a child still
            // writing never blocks on a full one.
            let _ = tx.send(text.trim_end_matches(['\n', '\r']).to_owned());
            line.clear();
        }
    })
}

fn spawn_progress_reader(
    stdout: std::process::ChildStdout,
    tx: Sender<Progress>,
) -> JoinHandle<()> {
    std::thread::spawn(move || {
        let reader = BufReader::new(stdout);
        let mut current = Progress::default();
        for line in reader.lines().map_while(Result::ok) {
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            let value = value.trim();
            match key.trim() {
                "frame" => current.frame = value.parse().ok(),
                "out_time_us" => current.out_time_us = value.parse().ok(),
                "speed" => current.speed = value.trim_end_matches('x').trim().parse().ok(),
                "progress" => {
                    current.done = value == "end";
                    // A send failure means the consumer stopped listening,
                    // which is normal when a render is cancelled.
                    if tx.send(std::mem::take(&mut current)).is_err() {
                        return;
                    }
                }
                _ => {}
            }
        }
    })
}

/// Best-effort tool name for an error message.
fn tool_name(program: &Path) -> &'static str {
    let name = program
        .file_stem()
        .map(|s| s.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    if name.contains("ffprobe") {
        "ffprobe"
    } else {
        "ffmpeg"
    }
}

/// Whether an argument can be shown with no quoting at all.
///
/// Deliberately narrow, and the same on both platforms: a `\` puts a Windows
/// path on the quoted side, which is where it belongs.
fn needs_no_quoting(arg: &str) -> bool {
    !arg.is_empty()
        && arg
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "._-/:=+,@".contains(c))
}

/// Quote one argument for a POSIX shell. Display only.
///
/// Carries the same exemption as [`windows_quote`], for the same reason and in
/// the opposite direction: on Windows [`shell_quote`] never reaches this, so
/// the lib build has it as dead code. D-128 kept both dialects compiled
/// everywhere so the tests can run both on whatever machine is to hand — and
/// an exemption written for only one of them makes that true on only one of
/// them. Without this, `-D warnings` fails the Windows build.
#[cfg_attr(windows, allow(dead_code))]
fn posix_quote(arg: &str) -> String {
    if needs_no_quoting(arg) {
        arg.to_owned()
    } else {
        // Single quotes, with the standard escape for an embedded one: close
        // the quote, emit an escaped quote, reopen.
        format!("'{}'", arg.replace('\'', r"'\''"))
    }
}

/// Quote one argument the way a Windows terminal reads it. Display only.
///
/// **Not the same rule** (D-128). PowerShell's single quotes are literal, which
/// is right for a Windows path full of backslashes, but an embedded quote is
/// escaped by **doubling** it, not with POSIX's `'\''`. Emitting the POSIX
/// form gave a Windows operator a line that would not paste — and a filename
/// with an apostrophe in it is `Dad's photos`, not an exotic case.
///
/// PowerShell rather than `cmd.exe` because it is what the shipped installer is
/// written in and what a modern Windows terminal opens; `cmd` has no single
/// quoting at all, so no one form can serve both.
///
/// Compiled everywhere, not only on Windows, so that the tests below can run
/// **both** dialects on whatever machine is to hand — D-071 puts Windows in
/// scope and nothing has ever been run there, so a rule that only exists on a
/// platform nobody tests is a rule nobody checks.
#[cfg_attr(not(windows), allow(dead_code))]
fn windows_quote(arg: &str) -> String {
    if needs_no_quoting(arg) {
        arg.to_owned()
    } else {
        format!("'{}'", arg.replace('\'', "''"))
    }
}

/// Quote one argument for display, in the shell the operator is most likely to
/// paste it into. Never used to build a real invocation.
fn shell_quote(arg: &str) -> String {
    #[cfg(windows)]
    {
        windows_quote(arg)
    }
    #[cfg(not(windows))]
    {
        posix_quote(arg)
    }
}

/// Keep FFmpeg from flashing a console window on Windows (D-071).
#[cfg(windows)]
fn hide_console_window(command: &mut Command) {
    use std::os::windows::process::CommandExt;
    /// `CREATE_NO_WINDOW`, from the Win32 process creation flags.
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    command.creation_flags(CREATE_NO_WINDOW);
}

/// No-op away from Windows; the flag has no meaning there.
#[cfg(not(windows))]
fn hide_console_window(_command: &mut Command) {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arguments_are_kept_as_a_vector_in_order() {
        let mut c = FfmpegCommand::new("ffmpeg");
        c.arg("-y").input(Path::new("a b.jpg")).arg("out.mp4");
        let args: Vec<String> = c
            .arguments()
            .iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert_eq!(args, vec!["-y", "-i", "a b.jpg", "out.mp4"]);
    }

    /// The display form is for a human's terminal. A path that would be four
    /// words unquoted must come back as one.
    #[test]
    fn the_display_form_is_paste_ready() {
        let mut c = FfmpegCommand::new("ffmpeg");
        c.input(Path::new("ünïcode spaced 名前.jpg")).arg("out.mp4");
        let shown = c.display();
        assert!(shown.contains("'ünïcode spaced 名前.jpg'"), "{shown}");
        assert!(shown.starts_with("ffmpeg -i "), "{shown}");
    }

    /// Quoting for display must not be forgeable by the filename itself.
    ///
    /// The escape belongs to the platform, because [`display`] does (D-128):
    /// POSIX closes the quote and reopens it, PowerShell doubles the
    /// apostrophe. Both dialects are checked directly, on every platform, by
    /// `an_embedded_apostrophe_is_escaped_the_way_each_shell_reads_it`. What
    /// this test adds is that `display` reaches **whichever one belongs
    /// here** — the version that hardcoded the POSIX form passed on macOS for
    /// months and failed the first Windows CI leg that ever ran it.
    ///
    /// [`display`]: FfmpegCommand::display
    #[test]
    fn display_quoting_survives_a_hostile_filename() {
        let hostile = "it's; rm -rf $(pwd) `x`.jpg";
        let mut c = FfmpegCommand::new("ffmpeg");
        c.input(Path::new(hostile));
        let shown = c.display();

        let escaped = if cfg!(windows) { "it''s" } else { r"it'\''s" };
        assert!(shown.contains(escaped), "apostrophe not escaped: {shown}");

        // And the whole hostile string is inside one pair of quotes, so a paste
        // cannot execute any of it. Asserting the entire quoted form rather
        // than the absence of a fragment: the old test passed if the dangerous
        // text was simply missing, which a truncating bug would also satisfy.
        assert!(
            shown.contains(&format!("'{escaped}; rm -rf $(pwd) `x`.jpg'")),
            "the hostile filename is not contained in one quoted run: {shown}"
        );
    }

    #[test]
    fn plain_arguments_are_not_needlessly_quoted() {
        assert_eq!(shell_quote("-frames:v"), "-frames:v");
        assert_eq!(shell_quote("scale=1920:1080"), "scale=1920:1080");
        assert_eq!(shell_quote("out.mp4"), "out.mp4");
        assert_eq!(shell_quote(""), "''");
    }

    /// A filter chain is one argument, however many commas and quotes it has.
    #[test]
    fn a_filter_chain_stays_a_single_argument() {
        let filter = "zoompan=z='1+0.1*on':d=30,setsar=1";
        let mut c = FfmpegCommand::new("ffmpeg");
        c.arg("-vf").arg(filter);
        assert_eq!(c.arguments().len(), 2);
        assert_eq!(c.arguments()[1].to_string_lossy(), filter);
    }

    /// The specific path is what distinguishes a packaging bug from a missing
    /// PATH entry, so it must survive into the error.
    #[test]
    fn a_missing_binary_names_the_path_it_tried() {
        let c = FfmpegCommand::new("/nonexistent/spoonstill/bin/ffmpeg");
        let err = c.spawn().expect_err("must not find that binary");
        assert!(matches!(err, MediaError::BinaryMissing { .. }));
        assert!(
            err.to_string()
                .contains("/nonexistent/spoonstill/bin/ffmpeg")
        );
    }

    #[test]
    fn a_missing_probe_binary_is_named_as_ffprobe() {
        let c = FfmpegCommand::new("/nonexistent/bin/ffprobe");
        let err = c.spawn().expect_err("must not find that binary");
        assert!(err.to_string().starts_with("ffprobe"), "{err}");
    }

    #[test]
    fn progress_lines_parse_into_reports() {
        let (tx, rx) = channel();
        let text = "frame=42\nout_time_us=1400000\nspeed=2.5x\nprogress=continue\n\
                    frame=112\nprogress=end\n";
        // Exercise the parser without a process, by feeding it the same lines.
        std::thread::spawn(move || {
            let mut current = Progress::default();
            for line in text.lines() {
                let Some((k, v)) = line.split_once('=') else {
                    continue;
                };
                match k {
                    "frame" => current.frame = v.parse().ok(),
                    "out_time_us" => current.out_time_us = v.parse().ok(),
                    "speed" => current.speed = v.trim_end_matches('x').parse().ok(),
                    "progress" => {
                        current.done = v == "end";
                        let _ = tx.send(std::mem::take(&mut current));
                    }
                    _ => {}
                }
            }
        });
        let first = rx.recv().unwrap();
        assert_eq!(first.frame, Some(42));
        assert_eq!(first.speed, Some(2.5));
        assert!(!first.done);
        let last = rx.recv().unwrap();
        assert_eq!(last.frame, Some(112));
        assert!(last.done);
    }

    /// D-128. Two shells, two rules, and the display form has to be right for
    /// the one the operator will paste into.
    ///
    /// Both are tested on every platform on purpose. D-071 puts Windows in
    /// scope and nothing has ever been run there, so a rule that only compiles
    /// on Windows is a rule nobody checks.
    #[test]
    fn an_argument_is_quoted_for_the_shell_it_will_be_pasted_into() {
        // Nothing that needs quoting is left alone by either.
        for plain in ["ffmpeg", "-i", "input.mp4", "scale=1920:1080", "a/b/c.jpg"] {
            assert_eq!(posix_quote(plain), plain);
            assert_eq!(windows_quote(plain), plain);
        }

        // A space is the ordinary case, and both quote it.
        assert_eq!(posix_quote("RANDOM vidoe "), "'RANDOM vidoe '");
        assert_eq!(windows_quote("RANDOM vidoe "), "'RANDOM vidoe '");

        // A Windows path: backslashes are literal inside single quotes in both,
        // which is exactly why single quotes are the right choice here.
        let windows = r"C:\Users\vijay\Desktop\my film\001.jpg";
        assert_eq!(windows_quote(windows), format!("'{windows}'"));

        // The one that differs, and the reason this decision exists. POSIX
        // closes the quote, escapes one, and reopens; PowerShell doubles it.
        assert_eq!(posix_quote("Dad's photos"), r"'Dad'\''s photos'");
        assert_eq!(windows_quote("Dad's photos"), "'Dad''s photos'");

        // Emitting the POSIX form to PowerShell is what used to happen, and it
        // is not merely ugly — it does not parse.
        assert_ne!(
            posix_quote("Dad's photos"),
            windows_quote("Dad's photos"),
            "if these ever agree, one of them is wrong"
        );

        // An empty argument is still an argument.
        assert_eq!(posix_quote(""), "''");
        assert_eq!(windows_quote(""), "''");
    }

    /// D-149. The claim is the **schedule**, not a wall-clock number: a timing
    /// assertion on a shared runner fails for reasons that are not defects.
    ///
    /// A child that exits inside one shipped interval is therefore noticed
    /// inside one shipped interval, because the first five looks all happen
    /// before 20 ms have passed at all.
    #[test]
    fn the_wait_between_looks_starts_short_and_settles_long() {
        let mut backoff = Backoff::new();
        let waits: Vec<u128> = (0..12).map(|_| backoff.next().as_millis()).collect();
        assert_eq!(waits, vec![1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1]);

        // The number that matters: how many times a child is looked at inside
        // one of the old fixed intervals. Once, before this — at the end of it.
        let mut backoff = Backoff::new();
        let mut waited = Duration::ZERO;
        let mut looks = 0;
        while waited < MAX_POLL {
            waited += backoff.next();
            looks += 1;
        }
        assert!(
            looks >= 15,
            "only {looks} looks inside one old interval — a probe that finishes \
             early is still not noticed early"
        );
    }

    /// The ceiling is reached, and only after the child has proved it is long.
    #[test]
    fn a_long_child_settles_at_the_ceiling_and_a_short_one_never_gets_there() {
        let mut backoff = Backoff::new();
        let mut waited = Duration::ZERO;
        let mut looks_to_ceiling = 0;
        while backoff.next() < MAX_POLL {
            waited = backoff.waited;
            looks_to_ceiling += 1;
            assert!(looks_to_ceiling < 1000, "the gap never reached the ceiling");
        }
        // A four-second encode spends nearly all of its wait at 20 ms, which is
        // the original constant's reasoning and is still right.
        assert!(
            waited >= Duration::from_millis(100),
            "the ceiling arrived after only {waited:?} — that is a probe, not an encode"
        );
        assert!(
            waited < Duration::from_millis(500),
            "a child had to run {waited:?} before the loop stopped busy-looking"
        );
    }

    /// It settles and stays there. A schedule that kept doubling would turn a
    /// long encode's last look into a wait measured in minutes.
    #[test]
    fn the_wait_never_grows_past_the_ceiling() {
        let mut backoff = Backoff::new();
        for _ in 0..64 {
            assert!(backoff.next() <= MAX_POLL);
        }
        assert_eq!(backoff.next(), MAX_POLL);
    }

    /// Printed by the stand-in child and looked for by its parent. Distinctive
    /// enough that the test harness's own chatter around it cannot supply it.
    const STAND_IN_MARK: &str = "stand-in-child-spoke";

    /// A child to wait on, that exists on every platform this project targets.
    ///
    /// `/bin/echo` and `/bin/sleep` were the obvious choice and are wrong:
    /// Windows has neither, and has no `echo` or `sleep` *binary* at all —
    /// both are `cmd` builtins, and reaching for a shell to get at them is the
    /// one thing `no_shell_strings.rs` forbids. D-155, and D-128's rule
    /// arriving in the test module: Windows is a different platform, not a
    /// different spelling.
    ///
    /// So the stand-in is **this test binary**, re-run with `--exact` against
    /// one of the two ignored helpers below. It is the one program guaranteed
    /// to be there wherever these tests run, it needs no shell, and its
    /// arguments stay a vector like every other invocation here.
    ///
    /// A helper renamed out from under this still fails loudly rather than
    /// passing: a filter that matches nothing runs no tests and exits 0, so
    /// the marker below is what is asserted, and the sleeping child would exit
    /// at once instead of outliving the wait.
    fn stand_in(helper: &str) -> FfmpegCommand {
        let exe = std::env::current_exe().expect("the test binary knows its own path");
        let mut command = FfmpegCommand::new(exe);
        command
            .arg("--exact")
            .arg(helper)
            .arg("--ignored")
            .arg("--nocapture");
        command
    }

    /// Not a test: the fast child of the first test below, selected by name.
    #[test]
    #[ignore = "spawned as a stand-in child by a_child_that_exits_at_once_is_still_reported_exactly"]
    fn stand_in_child_prints_and_exits() {
        println!("{STAND_IN_MARK}");
    }

    /// Not a test: the endless child of the second test below, selected by name.
    #[test]
    #[ignore = "spawned as a stand-in child by a_child_that_never_exits_still_times_out"]
    fn stand_in_child_outlives_its_parents_patience() {
        std::thread::sleep(Duration::from_secs(30));
    }

    /// A fast child is still waited on correctly — the backoff changed when we
    /// look, not what we conclude.
    #[test]
    fn a_child_that_exits_at_once_is_still_reported_exactly() {
        let finished = stand_in("command::tests::stand_in_child_prints_and_exits")
            .spawn()
            .expect("the stand-in child starts")
            .wait_until(Duration::from_secs(30))
            .expect("it exits");
        assert!(finished.status.success());
        let spoken = String::from_utf8_lossy(&finished.stdout);
        assert!(
            spoken.contains(STAND_IN_MARK),
            "a child that had already exited was reported with no output: {spoken:?}"
        );
    }

    /// And a child that never exits still times out and is killed, which is the
    /// property the loop exists for (D-045).
    #[test]
    fn a_child_that_never_exits_still_times_out() {
        let error = stand_in("command::tests::stand_in_child_outlives_its_parents_patience")
            .spawn()
            .expect("the stand-in child starts")
            .wait_until(Duration::from_millis(250))
            .expect_err("it must not be waited on forever");
        assert!(matches!(error, MediaError::Timeout { .. }), "{error:?}");
    }

    /// D-186. A wait that is looking at the flag stops when it is set.
    ///
    /// The stand-in child sleeps for thirty seconds; the flag is set before
    /// the wait begins, so this returns on the first look. An **upper** bound
    /// on the wall clock is normally the unsafe direction on a shared runner
    /// (D-130) — five seconds of slack against an operation that should take
    /// one poll is what makes it safe here, and against `wait_until` it fails
    /// by running the full thirty.
    #[test]
    fn a_wait_that_watches_the_flag_stops_when_it_is_set() {
        let cancel = Cancel::new();
        cancel.request();

        let started = Instant::now();
        let error = stand_in("command::tests::stand_in_child_outlives_its_parents_patience")
            .spawn()
            .expect("the stand-in child starts")
            .wait_until_cancellable(Duration::from_secs(30), &cancel)
            .expect_err("a cancelled wait does not come back with a child's output");
        let waited = started.elapsed();

        assert!(
            matches!(error, MediaError::Cancelled { .. }),
            "expected a cancellation, got: {error}"
        );
        assert!(
            waited < Duration::from_secs(5),
            "the wait took {waited:?} — it is not looking at the flag"
        );
    }

    /// And a child nobody stopped is still waited on exactly as before.
    ///
    /// Without this, a `wait_until_cancellable` that always returned
    /// `Cancelled` would satisfy the test above perfectly (D-116).
    #[test]
    fn a_wait_that_watches_the_flag_still_waits() {
        let finished = stand_in("command::tests::stand_in_child_prints_and_exits")
            .spawn()
            .expect("the stand-in child starts")
            .wait_until_cancellable(Duration::from_secs(30), &Cancel::new())
            .expect("it exits");
        assert!(finished.status.success());
        assert!(
            String::from_utf8_lossy(&finished.stdout).contains(STAND_IN_MARK),
            "a child that ran to completion was reported with no output"
        );
    }

    /// The pause between retries can be interrupted (D-186).
    ///
    /// D-094's backoff grows to seconds, and a pause nothing can break into
    /// is a pause an operator waits out after pressing Stop. Both directions,
    /// because a `sleep` that returned immediately would pass the first
    /// assertion and break every retry in the tree.
    #[test]
    fn a_pause_between_attempts_can_be_interrupted() {
        let cancel = Cancel::new();
        cancel.request();
        let started = Instant::now();
        cancel.sleep(Duration::from_secs(60));
        let waited = started.elapsed();
        assert!(
            waited < Duration::from_secs(5),
            "an already-cancelled pause took {waited:?}"
        );

        // Set while the pause is running, not before it.
        let cancel = Cancel::new();
        let other = cancel.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(50));
            other.request();
        });
        let started = Instant::now();
        cancel.sleep(Duration::from_secs(60));
        assert!(
            started.elapsed() < Duration::from_secs(10),
            "a pause interrupted half way through ran to the end"
        );

        // And a pause nobody interrupts is a pause.
        let started = Instant::now();
        Cancel::new().sleep(Duration::from_millis(120));
        assert!(
            started.elapsed() >= Duration::from_millis(100),
            "the pause did not happen at all, so nothing ever waits between \
             attempts and D-094's backoff is gone"
        );
    }

    /// D-228. Children started in the same instant must not be handed each
    /// other's pipes. `cat` ends when its input does, so one whose input was
    /// closed and is still running has that input held open somewhere else —
    /// and the only somewhere else is a child started beside it.
    #[cfg(unix)]
    #[test]
    fn children_started_together_do_not_hold_each_others_pipes() {
        const TOGETHER: usize = 8;
        for round in 0..12 {
            let barrier = Arc::new(std::sync::Barrier::new(TOGETHER));
            let starting: Vec<_> = (0..TOGETHER)
                .map(|_| {
                    let barrier = Arc::clone(&barrier);
                    std::thread::spawn(move || {
                        barrier.wait();
                        FfmpegCommand::new("/bin/cat").spawn()
                    })
                })
                .collect();
            let mut children: Vec<FfmpegChild> = starting
                .into_iter()
                .map(|h| h.join().expect("the thread ran").expect("cat starts"))
                .collect();
            // Forwards on one round and backwards on the next, so a pipe held
            // by a child started earlier is caught as surely as one held by a
            // child started later.
            if round % 2 == 1 {
                children.reverse();
            }
            let mut stuck = None;
            for (index, child) in children.iter_mut().enumerate() {
                drop(child.take_stdin());
                let deadline = Instant::now() + Duration::from_secs(5);
                loop {
                    match child.try_status() {
                        Ok(Some(_)) => break,
                        Ok(None) if Instant::now() < deadline => {
                            std::thread::sleep(Duration::from_millis(2));
                        }
                        _ => {
                            stuck = Some(index);
                            break;
                        }
                    }
                }
                if stuck.is_some() {
                    break;
                }
            }
            // Every one is stopped before any is joined, so a failure is a
            // failed test rather than a hung one.
            for child in &mut children {
                let _ = child.kill();
            }
            for child in children {
                let _ = child.wait();
            }
            assert_eq!(
                stuck, None,
                "round {round}: a child whose input was closed kept running, \
                 so another child holds the other end of its pipe"
            );
        }
    }
}
