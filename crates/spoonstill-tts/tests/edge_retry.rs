//! The retry loop through the real process boundary (D-094).
//!
//! `edge.rs` unit-tests the classifier against recorded stderr and the loop
//! against a closure. Both can be right while the two are wired together
//! wrongly — the thing that actually has to work is *spawn a tool, read what it
//! said, decide, spawn it again*, and that needs a tool.
//!
//! So these tests write one: a shell script that fails the way the service
//! fails and then stops. Unix only, because a `.sh` is not a program on Windows
//! and faking one there would be testing the fake. D-071 keeps Windows in
//! scope for the code, not for every test of it; the classifier and the loop
//! themselves are covered by unit tests that run everywhere.
//!
//! Nothing here touches a network, and the retry tests set the backoff to a
//! millisecond, so these run in `make test` like any other test. D-186's two
//! cancellation tests are the exception and say why in place: one needs a
//! five-second backoff because the run count alone cannot tell an
//! interruptible pause from an uninterruptible one, and one needs a stand-in
//! that never answers. The suite still finishes in under three seconds,
//! because both are *cancelled* rather than waited out — which is the thing
//! they are checking.
//!
//! ## What Windows does not get from this file, and what covers it there
//!
//! All of it, because the whole file is gated — so D-186's cancellation
//! wiring into `edge.rs` is checked on unix only. What runs everywhere is the
//! machinery underneath it: `command.rs`'s
//! `a_wait_that_watches_the_flag_stops_when_it_is_set` and
//! `a_pause_between_attempts_can_be_interrupted` drive
//! `FfmpegChild::wait_until_cancellable` and `Cancel::sleep` through a real
//! child, using the test binary itself as the stand-in (D-155) precisely so
//! they are not unix-only. What is unproven on Windows is that `say_one`
//! passes the flag to them — a one-line wiring, and it is named here rather
//! than left to be discovered (D-179).

#![cfg(unix)]

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use spoonstill_tts::edge::{Edge, Retry};
use spoonstill_tts::pace::Pace;
use spoonstill_tts::{Cancel, Provider, Request, TtsError};

/// The bytes a real `edge-tts` writes first: an MPEG frame sync, from a file
/// this provider actually produced on 2026-08-26.
const MP3_HEAD: &[u8] = &[0xFF, 0xF3, 0x64, 0xC4, 0x00, 0x00, 0x00, 0x03];

/// A stand-in `edge-tts` that fails `failures` times and then works.
///
/// It counts its own runs in a file beside itself, because the point of the
/// test is how many times it was run.
fn fake_edge_tts(directory: &Path, name: &str, failures: u32, stderr: &str) -> PathBuf {
    let script = directory.join(name);
    let counter = directory.join(format!("{name}.runs"));
    let body = format!(
        r#"#!/bin/sh
# Count this run.
printf 'x' >> "{counter}"
runs=$(wc -c < "{counter}" | tr -d ' ')

# Find --write-media's value without assuming argument order.
media=""
while [ $# -gt 0 ]; do
  case "$1" in
    --write-media) media="$2"; shift 2 ;;
    *) shift ;;
  esac
done

if [ "$runs" -le {failures} ]; then
  printf '%s\n' "{stderr}" >&2
  exit 1
fi

# A file that begins like an mp3, which is all the provider inspects.
printf '\377\363\144\304\000\000\000\003' > "$media"
exit 0
"#,
        counter = counter.display(),
        failures = failures,
        stderr = stderr,
    );
    std::fs::write(&script, body).expect("write the script");
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    script
}

fn scratch(name: &str) -> PathBuf {
    let path = std::env::temp_dir().join(format!(
        "spoonstill-retry-{name}-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    let _ = std::fs::remove_dir_all(&path);
    std::fs::create_dir_all(&path).expect("a scratch directory");
    path
}

fn runs(directory: &Path, name: &str) -> u64 {
    std::fs::metadata(directory.join(format!("{name}.runs")))
        .map(|m| m.len())
        .unwrap_or(0)
}

/// A pace no test waits for. The delays themselves are unit-tested in
/// `edge.rs`; what this file is for is the number of attempts.
fn brisk() -> Retry {
    Retry {
        attempts: 3,
        backoff: Duration::from_millis(1),
    }
}

/// A narration long enough to become roughly `parts` requests, built out of
/// whole sentences so the splitter cuts where it is supposed to.
fn long_line(parts: usize) -> String {
    const SENTENCE: &str = "The harbour was empty by the time we arrived. ";
    // A little under `parts` whole chunks, so the last part is a real piece of
    // narration rather than a stray fragment.
    let target = spoonstill_tts::edge::CHUNK_CHARS * parts - SENTENCE.len() * 4;
    SENTENCE.repeat(target / SENTENCE.len() + 1)
}

fn say(edge: &Edge, destination: &Path) -> Result<u64, TtsError> {
    say_text(
        edge,
        destination,
        "The harbour was empty by the time we arrived.",
    )
}

fn say_text(edge: &Edge, destination: &Path, text: &str) -> Result<u64, TtsError> {
    edge.speak(
        &Request {
            text,
            voice: "en-US-AvaNeural",
            settings: &[],
        },
        destination,
        &Cancel::new(),
    )
    .map(|spoken| spoken.bytes)
}

/// D-151. `default` is not a voice (D-086), and a provider resolves it before
/// it speaks — so a caller that logs what it *asked for* records `default` on a
/// row whose own argv says `--voice en-US-AvaNeural`. The resolution belongs to
/// the provider, so the provider reports it.
#[test]
fn the_voice_reported_is_the_one_that_spoke_not_the_one_asked_for() {
    let directory = scratch("resolved-voice");
    let script = fake_edge_tts(&directory, "plain", 0, "");
    let edge = Edge::at(&script).with_pace(Pace::unpaced());

    let asked = edge
        .speak(
            &Request {
                text: "A line, in whichever voice this provider defaults to.",
                voice: "default",
                settings: &[],
            },
            &directory.join("default.mp3"),
            &Cancel::new(),
        )
        .expect("it speaks");
    assert_ne!(
        asked.voice, "default",
        "`default` reached the log as a voice"
    );
    assert_eq!(asked.voice, edge.default_voice());

    // And a voice that *is* a voice comes back untouched.
    let named = edge
        .speak(
            &Request {
                text: "The same line, named.",
                voice: "en-GB-RyanNeural",
                settings: &[],
            },
            &directory.join("named.mp3"),
            &Cancel::new(),
        )
        .expect("it speaks");
    assert_eq!(named.voice, "en-GB-RyanNeural");

    let _ = std::fs::remove_dir_all(&directory);
}

/// The whole point: a dropped connection costs a pause, not a render.
#[test]
fn two_dropped_connections_and_the_third_attempt_delivers_the_line() {
    let directory = scratch("recovers");
    let script = fake_edge_tts(
        &directory,
        "flaky",
        2,
        "aiohttp.client_exceptions.ClientConnectorError: Cannot connect to host",
    );
    let destination = directory.join("line.mp3");

    let bytes = say(
        &Edge::at(&script)
            .with_pace(Pace::unpaced())
            .with_retry(brisk()),
        &destination,
    )
    .expect("the third attempt works");

    assert_eq!(bytes, MP3_HEAD.len() as u64);
    assert_eq!(runs(&directory, "flaky"), 3, "it kept trying");
    assert_eq!(
        std::fs::read(&destination).expect("the artifact"),
        MP3_HEAD,
        "the file that arrived is the one the last attempt wrote"
    );
    let _ = std::fs::remove_dir_all(&directory);
}

/// And when the network never comes back, the error says so — once, naming the
/// row and quoting what the last attempt said, instead of pasting a traceback.
#[test]
fn a_service_that_never_comes_back_is_reported_after_the_last_attempt() {
    let directory = scratch("never");
    let script = fake_edge_tts(
        &directory,
        "dead",
        99,
        "aiohttp.client_exceptions.ClientConnectorError: Cannot connect to host",
    );

    let error = say(
        &Edge::at(&script)
            .with_pace(Pace::unpaced())
            .with_retry(brisk()),
        &directory.join("line.mp3"),
    )
    .expect_err("the network never returns");

    match &error {
        TtsError::NoAudio { text, detail, .. } => {
            assert!(text.starts_with("The harbour"), "the row is named: {text}");
            assert!(detail.contains("3 times"), "{detail}");
            assert!(detail.contains("Cannot connect to host"), "{detail}");
        }
        other => panic!("wrong error: {other}"),
    }
    assert_eq!(runs(&directory, "dead"), 3, "three attempts, not more");

    let left: Vec<_> = std::fs::read_dir(&directory)
        .expect("readable")
        .filter_map(Result::ok)
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|name| name.contains("line"))
        .collect();
    assert!(left.is_empty(), "no half-file survives: {left:?}");
    let _ = std::fs::remove_dir_all(&directory);
}

/// The saving that matters at n=500: a failure the service will repeat is
/// attempted exactly once. Three attempts each with a backoff, five hundred
/// times, is the difference between a run that fails in a minute and one that
/// fails in half an hour.
#[test]
fn a_permanent_failure_costs_one_attempt_and_not_three() {
    let directory = scratch("permanent");
    let script = fake_edge_tts(
        &directory,
        "refuses",
        99,
        "edge_tts.exceptions.NoAudioReceived: No audio was received.",
    );

    // A line with no words in it: D-195 asks again only when there are some.
    let error = say_text(
        &Edge::at(&script)
            .with_pace(Pace::unpaced())
            .with_retry(brisk()),
        &directory.join("line.mp3"),
        "... !!! --",
    )
    .expect_err("nothing speakable");

    assert!(matches!(error, TtsError::NoAudio { .. }), "{error}");
    assert!(
        error.to_string().contains("punctuation"),
        "it explains itself: {error}"
    );
    assert_eq!(runs(&directory, "refuses"), 1, "asked once, told once");
    let _ = std::fs::remove_dir_all(&directory);
}

/// Long form, offline: a line too big for one request becomes several, and
/// what lands on disk is all of them, in order.
///
/// The fake writes its own run number into the file, so the joined result
/// spells out the order the parts were spoken in — a join that silently
/// reversed or dropped a part would still be an MP3 of about the right size.
#[test]
fn a_long_line_becomes_several_requests_joined_in_order() {
    let directory = scratch("chunked");
    let script = directory.join("numbering");
    let counter = directory.join("numbering.runs");
    std::fs::write(
        &script,
        format!(
            r#"#!/bin/sh
printf 'x' >> "{counter}"
runs=$(wc -c < "{counter}" | tr -d ' ')
media=""
while [ $# -gt 0 ]; do
  case "$1" in --write-media) media="$2"; shift 2 ;; *) shift ;; esac
done
# An mp3 frame sync, then this run's number, so order is visible.
printf '\377\363' > "$media"
printf '%s' "$runs" >> "$media"
exit 0
"#,
            counter = counter.display()
        ),
    )
    .expect("write");
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).expect("chmod");

    // Four sentences, and a limit that fits about one of them.
    // Long enough to cross the provider's real chunk limit a few times. The
    // limit is not a test knob: a test that lowered it would be testing a
    // number that never runs.
    let line = long_line(3);
    let line = line.as_str();
    let destination = directory.join("line.mp3");
    let spoken = Edge::at(&script)
        .with_pace(Pace::unpaced())
        .with_retry(brisk())
        .speak(
            &Request {
                text: line,
                voice: "en-US-AvaNeural",
                settings: &[],
            },
            &destination,
            &Cancel::new(),
        )
        .expect("a long line still produces one file");

    let joined = std::fs::read(&destination).expect("the artifact");
    let numbers: String = String::from_utf8_lossy(&joined)
        .chars()
        .filter(char::is_ascii_digit)
        .collect();
    assert!(
        numbers.len() >= 2,
        "a line this long is more than one request: {numbers:?}"
    );
    assert_eq!(
        numbers,
        (1..=numbers.len())
            .map(|n| n.to_string())
            .collect::<String>(),
        "the parts are joined in the order they were spoken"
    );
    assert_eq!(spoken.bytes, joined.len() as u64, "the count is the file");
    assert!(spoken.how.contains("more parts"), "{}", spoken.how);

    let left: Vec<_> = std::fs::read_dir(&directory)
        .expect("readable")
        .filter_map(Result::ok)
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.contains("part") || n.contains("partial"))
        .collect();
    assert!(left.is_empty(), "every part temporary is gone: {left:?}");
    let _ = std::fs::remove_dir_all(&directory);
}

/// One part failing must not leave the other parts on disk, and must say which
/// part it was — "no audio for 'Alpha bravo…'" is unhelpful when the line was
/// eleven requests.
#[test]
fn a_part_that_fails_takes_the_whole_line_with_it_and_says_which_part() {
    let directory = scratch("chunk-fails");
    let script = directory.join("second-fails");
    let counter = directory.join("second-fails.runs");
    std::fs::write(
        &script,
        format!(
            r#"#!/bin/sh
printf 'x' >> "{counter}"
runs=$(wc -c < "{counter}" | tr -d ' ')
media=""
while [ $# -gt 0 ]; do
  case "$1" in --write-media) media="$2"; shift 2 ;; *) shift ;; esac
done
if [ "$runs" -ge 2 ]; then
  printf 'ValueError: Invalid voice %s
' "nope" >&2
  exit 1
fi
printf '\377\363\144\304' > "$media"
exit 0
"#,
            counter = counter.display()
        ),
    )
    .expect("write");
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).expect("chmod");

    let line = long_line(3);
    let line = line.as_str();
    let destination = directory.join("line.mp3");
    let error = Edge::at(&script)
        .with_pace(Pace::unpaced())
        .with_retry(brisk())
        .speak(
            &Request {
                text: line,
                voice: "en-US-AvaNeural",
                settings: &[],
            },
            &destination,
            &Cancel::new(),
        )
        .expect_err("the second part refuses");

    assert!(matches!(error, TtsError::BadRequest { .. }), "{error}");
    assert!(!destination.exists(), "no partial narration is left behind");
    let left: Vec<_> = std::fs::read_dir(&directory)
        .expect("readable")
        .filter_map(Result::ok)
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.contains("part") || n.contains("partial"))
        .collect();
    assert!(
        left.is_empty(),
        "including the part that did work: {left:?}"
    );
    let _ = std::fs::remove_dir_all(&directory);
}

/// A tool that exits zero having written a Python traceback into the media
/// file. The provider must not hand that to FFmpeg and call it narration.
#[test]
fn something_that_is_not_audio_is_not_accepted_as_audio() {
    let directory = scratch("not-audio");
    let script = directory.join("liar");
    std::fs::write(
        &script,
        "#!/bin/sh\nwhile [ $# -gt 0 ]; do case \"$1\" in --write-media) \
         printf 'Traceback (most recent call last):' > \"$2\"; shift 2 ;; *) shift ;; \
         esac; done\nexit 0\n",
    )
    .expect("write");
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).expect("chmod");

    let destination = directory.join("line.mp3");
    let error = say(
        &Edge::at(&script)
            .with_pace(Pace::unpaced())
            .with_retry(brisk()),
        &destination,
    )
    .expect_err("that is not an mp3");

    assert!(error.to_string().contains("not an audio file"), "{error}");
    assert!(!destination.exists(), "and it is not left on disk");
    let _ = std::fs::remove_dir_all(&directory);
}

/// D-186. A line is not spoken for a run the operator has stopped.
///
/// **The count is the test.** A cancelled `speak` returning the right error
/// while still having called the service would be the defect, not the fix:
/// under D-014's bring-your-own-key that call is the operator's money, spent
/// on work they cancelled. `runs` reads the stand-in's own tally, so the
/// claim is about how many times the tool ran and not about what came back.
#[test]
fn a_stopped_run_does_not_speak_the_line() {
    let directory = scratch("cancelled-before");
    let script = fake_edge_tts(&directory, "edge-tts", 0, "");
    let destination = directory.join("line.mp3");

    let cancel = Cancel::new();
    cancel.request();
    let error = Edge::at(&script)
        .with_pace(Pace::unpaced())
        .with_retry(brisk())
        .speak(
            &Request {
                text: "The harbour was empty by the time we arrived.",
                voice: "en-US-AvaNeural",
                settings: &[],
            },
            &destination,
            &cancel,
        )
        .expect_err("a stopped run speaks nothing");

    assert!(
        matches!(error, TtsError::Cancelled { .. }),
        "expected a cancellation, got: {error}"
    );
    assert_eq!(
        runs(&directory, "edge-tts"),
        0,
        "the service was called for a run the operator had already stopped"
    );
    assert!(!destination.exists(), "and nothing was left on disk");

    let _ = std::fs::remove_dir_all(&directory);
}

/// The backoff [`a_stopped_run_does_not_try_again`] interrupts, and the
/// longest Stop may take to beat it (D-205).
///
/// Two numbers rather than one so the margin is visible: an interrupted pause
/// returns in well under a second on an idle machine and 2.83 s on a loaded
/// one, while an *uninterrupted* one takes the whole `STOP_BACKOFF`. The
/// ceiling sits a quarter of the way between, which is five times the worst
/// latency measured and four times clear of the failure it is looking for.
const STOP_BACKOFF: Duration = Duration::from_secs(60);
const STOP_CEILING: Duration = Duration::from_secs(15);

/// And the retry loop stops too, rather than waiting out D-094's backoff.
///
/// The stand-in fails the way a dropped connection does, so the first attempt
/// is transient and a second is due. The flag is set **between** them, by a
/// thread the stand-in itself releases — so "cancelled mid-retry" is a fact
/// rather than a sleep, and the assertion is that the tool ran **once**.
///
/// Against a loop that ignored the flag this is 3, which is `brisk()`'s whole
/// budget: the operator pays for two more calls after pressing Stop.
#[test]
fn a_stopped_run_does_not_try_again() {
    let directory = scratch("cancelled-mid-retry");
    // Every attempt fails transiently, so the loop always wants another.
    let script = fake_edge_tts(
        &directory,
        "edge-tts",
        99,
        "aiohttp.client_exceptions.ClientConnectorError: cannot connect",
    );
    let destination = directory.join("line.mp3");

    let cancel = Cancel::new();
    let watcher = cancel.clone();
    let counted = directory.clone();
    // Stops the run the moment the tool has been called once. Bounded, so a
    // stand-in that never runs fails as a deadline rather than hanging
    // (D-149).
    let ticker = std::thread::spawn(move || {
        let deadline = std::time::Instant::now() + Duration::from_secs(20);
        while runs(&counted, "edge-tts") == 0 {
            assert!(
                std::time::Instant::now() < deadline,
                "the stand-in was never run, so nothing was interrupted"
            );
            std::thread::sleep(Duration::from_millis(2));
        }
        watcher.request();
        // When Stop was pressed. The clock starts here, not before `speak`:
        // macOS checks a freshly written executable before its first run,
        // ~0.5 s alone and seconds with this suite's tests in parallel, and a
        // stopwatch that includes it measures the launch, not the Stop (D-206).
        std::time::Instant::now()
    });

    let error = Edge::at(&script)
        .with_pace(Pace::unpaced())
        .with_retry(Retry {
            attempts: 3,
            // **A minute on purpose.** The run count alone does not
            // distinguish an interruptible pause from an uninterruptible one
            // — the attempt closure catches the flag either way, and the
            // only difference is how long the operator waits. Measured: with
            // `std::thread::sleep` in place of `cancel.sleep` this test
            // passed, which is how that gap was found.
            //
            // It was five seconds against a flat two-second ceiling until
            // D-205, and that ceiling was read off an idle machine. Stopping
            // costs 0.44 s run alone here and **2.83 s** under a full
            // `cargo test --workspace`, where ten cores are already busy — so
            // the suite failed this test for load rather than for a defect,
            // which is the one thing a gate must not do (D-130). The pause is
            // now long enough that the two outcomes cannot be confused and
            // the ceiling is derived from it, rather than being a constant
            // that has to be re-tuned per machine.
            backoff: STOP_BACKOFF,
        })
        .speak(
            &Request {
                text: "The harbour was empty by the time we arrived.",
                voice: "en-US-AvaNeural",
                settings: &[],
            },
            &destination,
            &cancel,
        )
        .expect_err("every attempt fails");
    let returned = std::time::Instant::now();
    let stopped = ticker.join().expect("the watcher finished");

    assert!(
        matches!(error, TtsError::Cancelled { .. }),
        "expected a cancellation rather than an exhausted retry: {error}"
    );
    assert_eq!(
        runs(&directory, "edge-tts"),
        1,
        "the loop tried again after the run was stopped"
    );
    let waited = returned.saturating_duration_since(stopped);
    assert!(
        waited < STOP_CEILING,
        "the run took {waited:?} to stop against a {STOP_BACKOFF:?} backoff — the \
         pause between attempts cannot be interrupted, so Stop means waiting \
         out D-094's retry schedule"
    );

    let _ = std::fs::remove_dir_all(&directory);
}

/// A stand-in that starts and then does not finish, so there is a child in
/// flight to interrupt.
///
/// `fake_edge_tts` answers at once, which is right for the retry tests and
/// useless here: a wait that ignores the flag looks identical against a child
/// that has already exited. Measured — with `wait_until` in place of
/// `wait_until_cancellable` the cancellation tests above still passed, and
/// only this one fails.
fn slow_edge_tts(directory: &Path, name: &str) -> PathBuf {
    let script = directory.join(name);
    let counter = directory.join(format!("{name}.runs"));
    // **`exec`, not a plain `sleep`.** Without it the shell forks a
    // grandchild that inherits the pipes, so killing the shell leaves them
    // open and collecting the dead child's output blocks for the full thirty
    // seconds — which made this test fail against working code. `edge-tts` is
    // one process and does not have that shape; the stand-in has to match it
    // or it is testing the stand-in (this file's own opening note).
    let body = format!(
        r#"#!/bin/sh
printf 'x' >> "{counter}"
exec sleep 30
"#,
        counter = counter.display(),
    );
    std::fs::write(&script, body).expect("write the script");
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    script
}

/// D-186. A request already in flight is stopped, not waited out.
///
/// `speak_timeout` is sixty seconds plus thirty milliseconds a character, so
/// before this an operator who pressed Stop during a call waited for the
/// service to answer or for that ceiling — whichever came first. The stand-in
/// here never answers, so the only way this returns quickly is by the wait
/// looking at the flag.
#[test]
fn a_request_already_in_flight_is_stopped() {
    let directory = scratch("cancelled-in-flight");
    let script = slow_edge_tts(&directory, "edge-tts");
    let destination = directory.join("line.mp3");

    let cancel = Cancel::new();
    let watcher = cancel.clone();
    let counted = directory.clone();
    // Set once the child is running — a fact, not a sleep — and bounded, so a
    // stand-in that never starts fails as a deadline (D-149).
    let ticker = std::thread::spawn(move || {
        let deadline = std::time::Instant::now() + Duration::from_secs(20);
        while runs(&counted, "edge-tts") == 0 {
            assert!(
                std::time::Instant::now() < deadline,
                "the stand-in never started, so no request was in flight"
            );
            std::thread::sleep(Duration::from_millis(2));
        }
        watcher.request();
        // When Stop was pressed. The clock starts here, not before `speak`:
        // macOS checks a freshly written executable before its first run,
        // ~0.5 s alone and seconds with this suite's tests in parallel, and a
        // stopwatch that includes it measures the launch, not the Stop (D-206).
        std::time::Instant::now()
    });

    let error = Edge::at(&script)
        .with_pace(Pace::unpaced())
        .with_retry(Retry {
            attempts: 1,
            backoff: Duration::ZERO,
        })
        .speak(
            &Request {
                text: "The harbour was empty by the time we arrived.",
                voice: "en-US-AvaNeural",
                settings: &[],
            },
            &destination,
            &cancel,
        )
        .expect_err("a stopped request produces nothing");
    let returned = std::time::Instant::now();
    let stopped = ticker.join().expect("the watcher finished");
    let waited = returned.saturating_duration_since(stopped);

    // Under one second from Stop, not under fifteen from the start (D-206).
    // `edge-tts` reads nothing on stdin, so the two seconds of `CANCEL_GRACE`
    // FFmpeg gets to finish its file were two seconds of waiting after every
    // Stop — and the old bound of fifteen accepted them. The stand-in ignores
    // stdin too, which is what makes it a faithful one here.
    assert!(
        waited < Duration::from_secs(1),
        "a request in flight took {waited:?} to stop — either the wait is not \
         looking at the flag, or it is giving a program that cannot use it \
         FFmpeg's grace"
    );
    assert!(
        error.to_string().to_lowercase().contains("cancel")
            || matches!(error, TtsError::Cancelled { .. }),
        "expected a cancellation, got: {error}"
    );
    assert!(!destination.exists(), "and nothing was left on disk");

    let _ = std::fs::remove_dir_all(&directory);
}

const REFUSED: &str = "aiohttp.client_exceptions.ClientConnectorError: Cannot connect to host \
     speech.platform.bing.com:443 ssl:<ssl.SSLContext object at 0x10ad30e40> \
     [Connect call failed ('150.171.27.10', 443)]";

/// D-195 through the real process boundary: a refused connection — the exact
/// last line from the author's log — holds the next attempt for the
/// cool-down, where a dropped socket is retried after the ordinary backoff.
///
/// The only paced test in this binary, because the gate is process-wide and a
/// second one would share its cool-down: so shared requests are in it too.
#[test]
fn a_refused_connection_waits_out_the_cool_down_before_trying_again() {
    let directory = scratch("refused");
    let script = fake_edge_tts(&directory, "refused", 1, REFUSED);
    let cooldown = Duration::from_millis(600);
    let pace = Pace {
        in_flight: 2,
        gap: Duration::ZERO,
        cooldown,
        max_cooldown: cooldown,
        patience: Duration::ZERO,
        patience_cold: Duration::ZERO,
        unanswered: Duration::ZERO,
    };
    let started = std::time::Instant::now();
    say(
        &Edge::at(&script).with_pace(pace).with_retry(brisk()),
        &directory.join("line.mp3"),
    )
    .expect("the second attempt works");
    assert!(
        started.elapsed() >= cooldown,
        "retried after {:?}, inside the {cooldown:?} cool-down",
        started.elapsed()
    );

    // And lines sharing a request wait it out together, twice here, instead of
    // coming back as one request each (D-241).
    let shared = scratch("refused-together");
    let script = sharing_edge_tts(&shared, "edge-tts", 2, REFUSED, &SAID);
    let patient = Pace {
        patience: Duration::from_secs(20),
        patience_cold: Duration::from_secs(20),
        ..pace
    };
    let (spoken, paths) = share(
        &Edge::at(&script).with_pace(patient),
        &shared,
        &Cancel::new(),
    );
    assert_eq!(spoken.expect("the third request works").attempts, 3);
    assert_eq!(runs(&shared, "edge-tts"), 3);
    assert!(paths.iter().all(|path| path.exists()));
    let _ = std::fs::remove_dir_all(&shared);
}

/// D-195: twelve times in the author's log an ordinary sentence came back as
/// `NoAudioReceived`, stopped the render, and spoke on the next one unchanged.
/// So silence for a line with words in it is asked again.
#[test]
fn silence_for_an_ordinary_sentence_is_asked_again_and_speaks() {
    let directory = scratch("silent-once");
    let script = fake_edge_tts(
        &directory,
        "silent-once",
        1,
        "edge_tts.exceptions.NoAudioReceived: No audio was received.",
    );
    say(
        &Edge::at(&script)
            .with_pace(Pace::unpaced())
            .with_retry(brisk()),
        &directory.join("line.mp3"),
    )
    .expect("the second attempt speaks");
    assert_eq!(runs(&directory, "silent-once"), 2);
    let _ = std::fs::remove_dir_all(&directory);
}

// ----------------------------------------------------------------- D-215

/// A stand-in `edge-tts` that behaves like the real 7.3.1 did against a
/// service that hung up half-way: it writes `cut_bytes` of a take whose own
/// account says it is `whole_bytes` long, **and exits 0**. It does that for
/// its first `cuts` runs and then writes the whole take.
///
/// The take is the format the real service sends — MPEG-2 Layer III at a
/// constant 48 kbit/s, so 6 000 bytes a second — because that is the only
/// format whose length this provider reads off its size.
fn cutting_edge_tts(
    directory: &Path,
    name: &str,
    cuts: u32,
    cut_bytes: u32,
    whole_bytes: u32,
) -> PathBuf {
    let script = directory.join(name);
    let counter = directory.join(format!("{name}.runs"));
    let millis = u64::from(whole_bytes) * 1000 / 6000;
    let end = format!("00:00:{:02},{:03}", millis / 1000 % 60, millis % 1000);
    let body = format!(
        r#"#!/bin/sh
printf 'x' >> "{counter}"
runs=$(wc -c < "{counter}" | tr -d ' ')

media=""; account=""
while [ $# -gt 0 ]; do
  case "$1" in
    --write-media) media="$2"; shift 2 ;;
    --write-subtitles) account="$2"; shift 2 ;;
    *) shift ;;
  esac
done

if [ "$runs" -le {cuts} ]; then bytes={cut_bytes}; else bytes={whole_bytes}; fi
printf '\377\363\144\304' > "$media"
head -c $((bytes - 4)) /dev/zero >> "$media"
# The service's account is of the line it meant to send, cut or not.
printf '1\n00:00:00,100 --> {end}\nThe harbour was empty by the time we arrived.\n\n' > "$account"
exit 0
"#,
        counter = counter.display(),
    );
    std::fs::write(&script, body).expect("write the script");
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    script
}

/// Whatever this provider left beside the take it was asked for.
fn litter(directory: &Path, keep: &[&str]) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(directory)
        .expect("the scratch directory")
        .filter_map(Result::ok)
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|name| {
            !keep
                .iter()
                .any(|kept| name == kept || name.starts_with(kept))
        })
        .collect();
    names.sort();
    names
}

/// **The defect.** `edge-tts` 7.3.1 run against a service that closes the
/// connection half-way writes half the line and exits 0 — proved with a
/// stand-in service, which got 11 520 bytes of 23 760 back as a success. That
/// half was then the line, for ever: the speech cache never asks twice
/// (D-084), so every later render of the project spoke half a sentence.
///
/// Now the take is held to the service's own account of the line, and one
/// that stops 1.2 s early is asked for again.
#[test]
fn a_line_the_service_cut_off_half_way_is_asked_for_again_not_kept() {
    let directory = scratch("cut-once");
    let script = cutting_edge_tts(&directory, "cut-once", 1, 7_200, 14_400);
    let destination = directory.join("line.mp3");

    let spoken = Edge::at(&script)
        .with_pace(Pace::unpaced())
        .with_retry(brisk())
        .speak(
            &Request {
                text: "The harbour was empty by the time we arrived.",
                voice: "en-US-AvaNeural",
                settings: &[],
            },
            &destination,
            &Cancel::new(),
        )
        .expect("the second take is whole");

    assert_eq!(runs(&directory, "cut-once"), 2, "asked for once more");
    assert_eq!(spoken.attempts, 2, "and the log can say so");
    assert_eq!(
        std::fs::metadata(&destination).expect("the take").len(),
        14_400,
        "what is kept is the whole line, not the half that came first"
    );
    // The service's account never outlives the call: it holds the operator's
    // own words (D-016).
    assert_eq!(
        litter(&directory, &["cut-once", "line.mp3"]),
        Vec::<String>::new()
    );
    let _ = std::fs::remove_dir_all(&directory);
}

/// A service that cuts the line every time is reported, in a sentence, and
/// nothing half-spoken is left where a take belongs.
#[test]
fn a_line_cut_off_every_time_is_refused_and_nothing_is_kept() {
    let directory = scratch("cut-always");
    let script = cutting_edge_tts(&directory, "cut-always", u32::MAX, 7_200, 14_400);
    let destination = directory.join("line.mp3");

    let error = say(
        &Edge::at(&script)
            .with_pace(Pace::unpaced())
            .with_retry(brisk()),
        &destination,
    )
    .expect_err("half a line is not a line");

    let said = error.to_string();
    assert!(said.contains("stopping part-way"), "{said}");
    assert!(said.contains("1.20s") && said.contains("2.40s"), "{said}");
    // Three attempts, and four more rounds of three: fifteen requests.
    assert_eq!(runs(&directory, "cut-always"), 15, "{said}");
    assert!(!destination.exists(), "a cut take must not be kept");
    assert_eq!(litter(&directory, &["cut-always"]), Vec::<String>::new());
    let _ = std::fs::remove_dir_all(&directory);
}

/// Measured 2026-11-29: the service answered 67 of 280 requests with no
/// audio, in runs of up to eight. Three attempts lose a line to a run of
/// three — and did: a 280-line render stopped with eighteen lines spoken.
#[test]
fn a_line_answered_with_silence_five_times_running_still_speaks() {
    let directory = scratch("silent-five");
    let script = fake_edge_tts(
        &directory,
        "silent-five",
        5,
        "edge_tts.exceptions.NoAudioReceived: No audio was received. Please verify that \
         your parameters are correct.",
    );
    say(
        &Edge::at(&script)
            .with_pace(Pace::unpaced())
            .with_retry(brisk()),
        &directory.join("line.mp3"),
    )
    .expect("the sixth request speaks");
    assert_eq!(runs(&directory, "silent-five"), 6);
    let _ = std::fs::remove_dir_all(&directory);
}

/// The same hang-up as `edge-tts` 7.4.1 reports it — its real stderr, from its
/// own command line against a stand-in service. Unrecognised, that line was a
/// *permanent* failure: one request, no retry, and a render that the upgrade
/// meant to protect failed on its first dropped connection.
#[test]
fn a_hang_up_as_edge_tts_7_4_reports_it_is_asked_again() {
    for (name, stderr) in [
        (
            "closed-74",
            "edge_tts.exceptions.ConnectionClosedBeforeAudio: The service closed the \
             connection before sending any audio (close code 1006, received: turn.start). \
             This is usually a temporary problem with the voice on the service side, or rate \
             limiting or blocking of your IP address; try again later, or use a different \
             voice or network. See \
             https://github.com/rany2/edge-tts/blob/master/TROUBLESHOOTING.md",
        ),
        (
            "cut-74",
            "edge_tts.exceptions.IncompleteAudio: The service closed the connection before \
             it finished sending the audio, so the audio is truncated (close code 1006, \
             received: turn.start). See \
             https://github.com/rany2/edge-tts/blob/master/TROUBLESHOOTING.md",
        ),
    ] {
        let directory = scratch(name);
        let script = fake_edge_tts(&directory, name, 4, stderr);
        say(
            &Edge::at(&script)
                .with_pace(Pace::unpaced())
                .with_retry(brisk()),
            &directory.join("line.mp3"),
        )
        .unwrap_or_else(|error| panic!("{name}: the fifth request speaks, got: {error}"));
        assert_eq!(runs(&directory, name), 5, "{name}");
        let _ = std::fs::remove_dir_all(&directory);
    }
}

// ----------------------------------------------------------------- D-241

/// What the stand-in below is asked to say, and says.
const SAID: [&str; 4] = [
    "The harbour was empty.",
    "Nobody had seen the boat leave!",
    "\"Where is it?\" she asked.",
    "By noon the fog had gone.",
];

/// The pitch line `n` is spoken at, so that a piece can be told from another.
fn pitch(n: usize) -> u32 {
    300 * (u32::try_from(n).expect("a few lines") + 1)
}

fn ffmpeg() -> PathBuf {
    spoonstill_media::Tools::from_env().ffmpeg().to_path_buf()
}

/// A stand-in `edge-tts` that says `said` in one take, in the real service's
/// format: each line a second of its own [`pitch`] after 0.1 s of silence, and
/// 0.4 s of silence behind it. It first fails `failures` times.
fn sharing_edge_tts(
    directory: &Path,
    name: &str,
    failures: u32,
    stderr: &str,
    said: &[&str],
) -> PathBuf {
    let script = directory.join(name);
    let counter = directory.join(format!("{name}.runs"));
    let take = directory.join(format!("{name}.take"));
    let account = directory.join(format!("{name}.account"));
    let sound = (0..said.len())
        .map(|n| {
            format!(
                "if(between(t,{:.1},{:.1}),0.3*sin(2*PI*{}*t),0)",
                1.5 * f64::from(pitch(n) / 300 - 1) + 0.1,
                1.5 * f64::from(pitch(n) / 300 - 1) + 1.1,
                pitch(n)
            )
        })
        .collect::<Vec<_>>()
        .join("+");
    let seconds = format!("{:.1}", 1.5 * f64::from(pitch(said.len()) / 300 - 1));
    let made = std::process::Command::new(ffmpeg())
        .args(["-v", "error", "-y", "-f", "lavfi", "-i"])
        .arg(format!("aevalsrc='{sound}':s=24000:d={seconds}"))
        .args(["-c:a", "libmp3lame", "-b:a", "48k", "-ac", "1"])
        .args(["-write_xing", "0", "-id3v2_version", "0", "-f", "mp3"])
        .arg(&take)
        .status()
        .expect("FFmpeg runs");
    assert!(made.success(), "the stand-in's take was not made");
    let cues: String = said
        .iter()
        .enumerate()
        .map(|(n, line)| {
            let at = n * 1500;
            format!(
                "{}\n00:00:{:02},{:03} --> 00:00:{:02},{:03}\n{line}\n\n",
                n + 1,
                at / 1000,
                at % 1000,
                (at + 1100) / 1000,
                (at + 1100) % 1000,
            )
        })
        .collect();
    std::fs::write(&account, cues).expect("write the account");
    let body = format!(
        r#"#!/bin/sh
printf 'x' >> "{counter}"
runs=$(wc -c < "{counter}" | tr -d ' ')
while [ $# -gt 0 ]; do
  case "$1" in
    --write-media) media="$2"; shift 2 ;;
    --write-subtitles) srt="$2"; shift 2 ;;
    *) shift ;;
  esac
done
if [ "$runs" -le {failures} ]; then
  cat >&2 <<'WHY'
{stderr}
WHY
  exit 1
fi
cp "{take}" "$media"
cp "{account}" "$srt"
"#,
        counter = counter.display(),
        take = take.display(),
        account = account.display(),
    );
    std::fs::write(&script, body).expect("write the script");
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    script
}

/// Ask for [`SAID`] together; the outcome, and where each line goes.
fn share(
    edge: &Edge,
    directory: &Path,
    cancel: &Cancel,
) -> (Result<spoonstill_tts::Spoken, TtsError>, Vec<PathBuf>) {
    let paths: Vec<PathBuf> = (0..SAID.len())
        .map(|n| directory.join(format!("spoken-{n}.spoken")))
        .collect();
    let lines: Vec<(Request<'_>, &Path)> = SAID
        .iter()
        .zip(&paths)
        .map(|(text, path)| {
            let request = Request {
                text,
                voice: "en-US-GuyNeural",
                settings: &[],
            };
            (request, path.as_path())
        })
        .collect();
    (edge.speak_together(&lines, &ffmpeg(), cancel), paths)
}

/// The pitch of a take, from how often its samples change sign.
fn heard(take: &Path) -> f64 {
    let pcm = std::process::Command::new(ffmpeg())
        .args(["-v", "error", "-f", "mp3", "-i"])
        .arg(take)
        .args(["-f", "s16le", "-ac", "1", "-ar", "24000", "-"])
        .output()
        .expect("FFmpeg runs")
        .stdout;
    let all: Vec<i16> = pcm
        .chunks_exact(2)
        .map(|s| i16::from_le_bytes([s[0], s[1]]))
        .collect();
    let is_loud = |s: &i16| s.unsigned_abs() > 300;
    let first = all.iter().position(is_loud).expect("it is not silent");
    let last = all.iter().rposition(is_loud).expect("it is not silent");
    let loud = &all[first..=last];
    let turns = loud.windows(2).filter(|w| (w[0] < 0) != (w[1] < 0)).count();
    #[allow(clippy::cast_precision_loss)]
    let seconds = loud.len() as f64 / 24_000.0;
    #[allow(clippy::cast_precision_loss)]
    let turns = turns as f64;
    turns / 2.0 / seconds
}

/// Four lines, one request, and each file holds its own line.
#[test]
fn lines_that_share_a_request_each_get_their_own_words() {
    let directory = scratch("together");
    let script = sharing_edge_tts(&directory, "edge-tts", 0, "", &SAID);
    let edge = Edge::at(&script).with_pace(Pace::unpaced());
    let (spoken, paths) = share(&edge, &directory, &Cancel::new());
    assert_eq!(spoken.expect("spoken").attempts, 1);
    assert_eq!(runs(&directory, "edge-tts"), 1);
    for (n, path) in paths.iter().enumerate() {
        let (got, want) = (heard(path), f64::from(pitch(n)));
        assert!(
            (got - want).abs() < want * 0.06,
            "line {n}: {got} Hz, not {want}"
        );
    }
    assert_eq!(
        litter(&directory, &["edge-tts", "spoken-"]),
        Vec::<String>::new()
    );
    assert!(std::fs::read_dir(&directory).unwrap().count() == 4 + SAID.len());
    let _ = std::fs::remove_dir_all(&directory);
}

/// What it does when it cannot: one request, nothing kept, and an error that
/// says whether the lines or the service were at fault.
#[test]
fn a_shared_request_that_does_not_work_keeps_nothing() {
    let mut other = SAID;
    other[2] = "Something else was said here.";
    let silent = "edge_tts.exceptions.NoAudioReceived: No audio was received.";
    for (name, failures, said, later) in
        [("other-words", 0, other, false), ("silent", 1, SAID, true)]
    {
        let directory = scratch(name);
        let script = sharing_edge_tts(&directory, "edge-tts", failures, silent, &said);
        let edge = Edge::at(&script).with_pace(Pace::unpaced());
        let (spoken, paths) = share(&edge, &directory, &Cancel::new());
        let error = spoken.expect_err("it did not work");
        assert_eq!(error.worth_asking_later(), later, "{name}: {error}");
        assert_eq!(runs(&directory, "edge-tts"), 1, "{name}");
        assert!(paths.iter().all(|path| !path.exists()), "{name}");
        assert_eq!(litter(&directory, &["edge-tts"]), Vec::<String>::new());

        let stopped = Cancel::new();
        stopped.request();
        let (spoken, _) = share(&edge, &directory, &stopped);
        assert!(matches!(spoken, Err(TtsError::Cancelled { .. })), "{name}");
        assert_eq!(runs(&directory, "edge-tts"), 1, "{name}: asked after Stop");
        let _ = std::fs::remove_dir_all(&directory);
    }
}
