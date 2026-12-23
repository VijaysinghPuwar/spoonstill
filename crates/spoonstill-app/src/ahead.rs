//! Which lines are spoken in one request (D-241).
//!
//! A render tells the cache every line it will want, in film order. A worker
//! that needs a line not spoken yet takes the first lines of the film that
//! nobody has, as many as the provider says one request carries, and asks for
//! them together. They need not be its own: while its own is on the way in
//! somebody else's request it starts the next, so that [`SHARES`] are always
//! running.
//!
//! A shared request is tried, never relied on. When one fails its lines are
//! free again, and one that has failed enough is asked for alone, by the path
//! that has always spoken them, with its retries, its waiting and its errors.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use spoonstill_media::scene::Cancel;
use spoonstill_tts::{Provider, Request, Spoken, TtsError};

/// Shared requests at once: what the gate lets through (D-195).
const SHARES: usize = 2;

/// Failed shares after which a line is only asked for alone. The service
/// faltering counts once; lines that could not be told apart count this many.
/// Three, because another try costs one request and giving up costs eight.
const TRIES: u8 = 3;

/// How long a group rests after the service first falters on it; twice that
/// the next time. The groups behind it go first. Asked again at once, three
/// groups of the author's film failed twice within eleven seconds.
const REST: Duration = Duration::from_secs(10);

/// Groups given up on, one after another, before this render stops sharing:
/// that is the voice tool or the voice, not the lines.
const GIVEN_UP: u32 = 3;

/// One line of the film.
#[derive(Debug, Clone)]
pub(crate) struct Line {
    pub(crate) key: u64,
    pub(crate) text: String,
    pub(crate) provider: String,
    pub(crate) voice: String,
    pub(crate) settings: Vec<(String, String)>,
}

impl Line {
    fn request(&self) -> Request<'_> {
        Request {
            text: &self.text,
            voice: &self.voice,
            settings: &self.settings,
        }
    }
}

/// The lines of one render, and which are being spoken.
#[derive(Debug, Default)]
pub(crate) struct Ahead {
    /// In film order, each once.
    lines: Vec<Line>,
    rest: Duration,
    state: Mutex<State>,
    changed: Condvar,
}

#[derive(Debug, Default)]
struct State {
    /// Being spoken, by whoever.
    claimed: HashSet<u64>,
    /// In the cache.
    spoken: HashSet<u64>,
    failed: HashMap<u64, u8>,
    resting: HashMap<u64, Instant>,
    shares: usize,
    /// Whether a share has worked. Until one has, nothing rests: a machine
    /// that is offline is told so in seconds (D-195).
    answered: bool,
    given_up: u32,
}

/// Lines one worker is speaking. Dropping it frees them.
#[derive(Debug)]
pub(crate) struct Claim<'a> {
    ahead: &'a Ahead,
    keys: Vec<u64>,
    /// The lines to ask for together; empty when there is only the one.
    group: Vec<&'a Line>,
}

impl Ahead {
    /// `lines` in film order, of which `spoken` says some are in the cache.
    pub(crate) fn of(lines: impl IntoIterator<Item = Line>, spoken: impl Fn(u64) -> bool) -> Self {
        let mut seen = HashSet::new();
        let lines: Vec<Line> = lines
            .into_iter()
            .filter(|line| seen.insert(line.key))
            .collect();
        seen.retain(|key| spoken(*key));
        Ahead {
            lines,
            rest: REST,
            state: Mutex::new(State {
                spoken: seen,
                ..State::default()
            }),
            changed: Condvar::new(),
        }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Something to do for a worker that needs line `key`: a group of lines to
    /// ask for together, which may not have `key` in it, or `key` alone.
    ///
    /// `None` when there is nothing: `spoken` says the line is in the cache,
    /// or the run was stopped.
    pub(crate) fn claim(
        &self,
        key: u64,
        provider: &dyn Provider,
        spoken: impl Fn(u64) -> bool,
        cancel: &Cancel,
    ) -> Option<Claim<'_>> {
        let mut state = self.lock();
        loop {
            if cancel.is_requested() || spoken(key) {
                return None;
            }
            let free = !state.claimed.contains(&key);
            let (group, shares) = self.next_group(key, provider, &state);
            // Alone, when no group will ever have it.
            let alone = free && !shares;
            let ready = state.shares < SHARES && !group.is_empty();
            if alone || ready {
                let group = if alone { Vec::new() } else { group };
                let keys: Vec<u64> = if alone {
                    // And from now on: nothing here hears whether it spoke.
                    state.failed.insert(key, TRIES);
                    vec![key]
                } else {
                    group.iter().map(|line| line.key).collect()
                };
                state.shares += usize::from(!alone);
                state.claimed.extend(&keys);
                return Some(Claim {
                    ahead: self,
                    keys,
                    group,
                });
            }
            // No longer than a cancellation poll (D-186).
            state = self
                .changed
                .wait_timeout(state, Duration::from_millis(100))
                .map_or_else(|e| e.into_inner().0, |(state, _)| state);
        }
    }

    /// The first group of lines nobody has that is not resting, and whether
    /// `key` is in a group, whichever.
    fn next_group(&self, key: u64, provider: &dyn Provider, state: &State) -> (Vec<&Line>, bool) {
        if state.given_up >= GIVEN_UP {
            return (Vec::new(), false);
        }
        let now = Instant::now();
        let on_its_way = state.claimed.contains(&key);
        let free: Vec<&Line> = self
            .lines
            .iter()
            .filter(|line| {
                line.provider.eq_ignore_ascii_case(provider.id())
                    && !state.spoken.contains(&line.key)
                    && !state.claimed.contains(&line.key)
                    && state.failed.get(&line.key).is_none_or(|n| *n < TRIES)
            })
            .collect();
        let mut first = Vec::new();
        let mut shares = false;
        let mut rest = free.as_slice();
        while !rest.is_empty() {
            // More than a request holds.
            let requests: Vec<Request<'_>> =
                rest.iter().take(64).map(|line| line.request()).collect();
            let fits = provider.fit_together(&requests).clamp(1, requests.len());
            let (group, after) = rest.split_at(fits);
            rest = after;
            if group.len() < 2 {
                continue;
            }
            let resting = |line: &&Line| state.resting.get(&line.key).is_some_and(|t| *t > now);
            if first.is_empty() && !group.iter().any(resting) {
                first = group.to_vec();
            }
            shares |= group.iter().any(|line| line.key == key);
            if !first.is_empty() && (shares || on_its_way) {
                break;
            }
        }
        (first, shares)
    }
}

impl Claim<'_> {
    /// How many lines to ask for together, or zero for the one line alone.
    pub(crate) fn shared(&self) -> usize {
        self.group.len()
    }

    /// Ask for the lines together, once.
    pub(crate) fn speak(
        self,
        provider: &dyn Provider,
        path: impl Fn(u64) -> PathBuf,
        ffmpeg: &Path,
        cancel: &Cancel,
    ) -> Result<Spoken, TtsError> {
        let paths: Vec<PathBuf> = self.group.iter().map(|line| path(line.key)).collect();
        let lines: Vec<(Request<'_>, &Path)> = self
            .group
            .iter()
            .zip(&paths)
            .map(|(line, path)| (line.request(), path.as_path()))
            .collect();
        let outcome = provider.speak_together(&lines, ffmpeg, cancel);
        let mut state = self.ahead.lock();
        match &outcome {
            Ok(_) => {
                state.spoken.extend(&self.keys);
                state.answered = true;
                state.given_up = 0;
            }
            Err(error) => {
                let more = if error.worth_asking_later() { 1 } else { TRIES };
                let mut worst = 0;
                for key in &self.keys {
                    let failed = state.failed.entry(*key).or_default();
                    *failed = failed.saturating_add(more);
                    worst = worst.max(*failed);
                }
                state.given_up += u32::from(worst >= TRIES);
                if state.answered && worst < TRIES {
                    let until = Instant::now() + self.ahead.rest * u32::from(worst);
                    state
                        .resting
                        .extend(self.keys.iter().map(|key| (*key, until)));
                }
            }
        }
        outcome
    }
}

impl Drop for Claim<'_> {
    fn drop(&mut self) {
        let mut state = self.ahead.lock();
        state.shares -= usize::from(!self.group.is_empty());
        for key in &self.keys {
            state.claimed.remove(key);
        }
        drop(state);
        self.ahead.changed.notify_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use spoonstill_tts::{Availability, Voice};
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// Whole or not there, as every provider leaves a take: a worker that sees
    /// the file reads it at once.
    fn put(path: &Path, text: &str) {
        let partial = path.with_extension("partial");
        std::fs::write(&partial, text).expect("written");
        std::fs::rename(&partial, path).expect("moved into place");
    }

    /// A provider that carries `carries` lines at a time and answers as told.
    struct Fake {
        carries: usize,
        answer: Option<bool>,
        asked: AtomicUsize,
        /// Lines in all of them.
        carried: AtomicUsize,
        /// Under way now, and the most there have been.
        now: AtomicUsize,
        most: AtomicUsize,
    }

    impl Fake {
        fn new(carries: usize, answer: Option<bool>) -> Self {
            Fake {
                carries,
                answer,
                asked: AtomicUsize::new(0),
                carried: AtomicUsize::new(0),
                now: AtomicUsize::new(0),
                most: AtomicUsize::new(0),
            }
        }
    }

    impl Provider for Fake {
        fn id(&self) -> &str {
            "fake"
        }
        fn availability(&self) -> Availability {
            Availability::Ready
        }
        fn voices(&self) -> Result<Vec<Voice>, TtsError> {
            Ok(Vec::new())
        }
        fn speak(&self, _: &Request<'_>, _: &Path, _: &Cancel) -> Result<Spoken, TtsError> {
            unreachable!("these tests share")
        }
        fn fit_together(&self, lines: &[Request<'_>]) -> usize {
            lines.len().min(self.carries)
        }
        fn speak_together(
            &self,
            lines: &[(Request<'_>, &Path)],
            _: &Path,
            _: &Cancel,
        ) -> Result<Spoken, TtsError> {
            self.asked.fetch_add(1, Ordering::SeqCst);
            self.carried.fetch_add(lines.len(), Ordering::SeqCst);
            let now = self.now.fetch_add(1, Ordering::SeqCst) + 1;
            self.most.fetch_max(now, Ordering::SeqCst);
            // Long enough that every other worker is waiting on it.
            std::thread::sleep(Duration::from_millis(30));
            self.now.fetch_sub(1, Ordering::SeqCst);
            if let Some(later) = self.answer {
                return Err(TtsError::NoAudio {
                    provider: "fake".to_owned(),
                    text: String::new(),
                    detail: String::new(),
                    later,
                });
            }
            for (line, path) in lines {
                put(path, line.text);
            }
            Ok(Spoken {
                bytes: 1,
                how: String::new(),
                voice: String::new(),
                attempts: 1,
            })
        }
    }

    fn lines(count: u64) -> Vec<Line> {
        (0..count)
            .map(|key| Line {
                key,
                text: format!("line {key}"),
                provider: "fake".to_owned(),
                voice: "default".to_owned(),
                settings: Vec::new(),
            })
            .collect()
    }

    fn scratch(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("spoonstill-ahead-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("a scratch folder");
        dir
    }

    /// What `audio::say` does for one line, returning the lines asked alone.
    fn want(ahead: &Ahead, key: u64, fake: &Fake, dir: &Path) -> Option<u64> {
        let path = |key: u64| dir.join(key.to_string());
        let cancel = Cancel::new();
        while let Some(claim) = ahead.claim(key, fake, |k| path(k).exists(), &cancel) {
            if claim.shared() == 0 {
                put(&path(key), &format!("line {key}"));
                return Some(key);
            }
            let _ = claim.speak(fake, path, Path::new("ffmpeg"), &cancel);
        }
        None
    }

    /// Eight workers taking `count` lines in order, as the render's pool does.
    fn film(ahead: &Ahead, count: u64, fake: &Fake, dir: &Path) -> Vec<u64> {
        let next = AtomicUsize::new(0);
        let alone = Mutex::new(Vec::new());
        std::thread::scope(|scope| {
            for _ in 0..8 {
                scope.spawn(|| {
                    loop {
                        let key = next.fetch_add(1, Ordering::SeqCst) as u64;
                        if key >= count {
                            return;
                        }
                        let said_alone = want(ahead, key, fake, dir);
                        alone.lock().unwrap().extend(said_alone);
                        // Whoever spoke it, it is this line and nobody else's.
                        let said = std::fs::read_to_string(dir.join(key.to_string()));
                        assert_eq!(said.expect("spoken by now"), format!("line {key}"));
                    }
                });
            }
        });
        let state = ahead.lock();
        assert!(state.claimed.is_empty() && state.shares == 0, "{state:?}");
        drop(state);
        let mut alone = alone.into_inner().unwrap();
        alone.sort_unstable();
        alone
    }

    #[test]
    fn a_film_is_spoken_in_whole_groups_two_at_a_time() {
        let dir = scratch("groups");
        let fake = Fake::new(16, None);
        // Three lines come twice, as a line said again does.
        let ahead = Ahead::of(lines(3).into_iter().chain(lines(40)), |_| false);
        assert_eq!(film(&ahead, 40, &fake, &dir), Vec::<u64>::new());
        // 16, 16 and 8: forty requests before.
        assert_eq!(fake.asked.load(Ordering::SeqCst), 3);
        assert_eq!(fake.carried.load(Ordering::SeqCst), 40);
        assert!(fake.most.load(Ordering::SeqCst) <= SHARES);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn lines_already_spoken_are_not_asked_for_and_the_odd_one_goes_alone() {
        let dir = scratch("holes");
        for key in (0..9).filter(|key| ![1, 4, 8].contains(key)) {
            std::fs::write(dir.join(key.to_string()), format!("line {key}")).expect("written");
        }
        let fake = Fake::new(2, None);
        let ahead = Ahead::of(lines(9), |key| dir.join(key.to_string()).exists());
        assert_eq!(film(&ahead, 9, &fake, &dir), [8]);
        assert_eq!(fake.asked.load(Ordering::SeqCst), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_line_asked_for_alone_is_never_in_a_group_afterwards() {
        let fake = Fake::new(2, None);
        let ahead = Ahead::of(lines(3), |_| false);
        let nothing = |_: u64| false;
        let cancel = Cancel::new();
        let pair = ahead.claim(0, &fake, nothing, &cancel).expect("two lines");
        assert_eq!(pair.shared(), 2);
        // The third goes alone, and speaks; then the pair fails and is free.
        drop(ahead.claim(2, &fake, nothing, &cancel).expect("alone"));
        drop(pair);
        let again = ahead.claim(1, &fake, nothing, &cancel).expect("two lines");
        assert_eq!(again.keys, [0, 1]);
        drop(again);
        ahead.lock().spoken.insert(0);
        let last = ahead.claim(1, &fake, nothing, &cancel).expect("free");
        assert_eq!((last.shared(), last.keys.clone()), (0, vec![1]));
    }

    #[test]
    fn a_service_that_falters_costs_three_requests_and_then_every_line_goes_alone() {
        let dir = scratch("falters");
        let fake = Fake::new(8, Some(true));
        let ahead = Ahead::of(lines(8), |_| false);
        let started = Instant::now();
        assert_eq!(film(&ahead, 8, &fake, &dir), (0..8).collect::<Vec<_>>());
        assert_eq!(fake.asked.load(Ordering::SeqCst), 3);
        // It never answered, so nobody waited for it to feel better.
        assert!(started.elapsed() < REST);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_worker_whose_line_is_on_its_way_starts_the_next_group_and_no_third() {
        let ahead = Ahead::of(lines(12), |_| false);
        let fake = Fake::new(4, None);
        let cancel = Cancel::new();
        let first = ahead.claim(0, &fake, |_| false, &cancel).expect("a group");
        let second = ahead.claim(1, &fake, |_| false, &cancel).expect("a group");
        assert_eq!((first.keys[0], second.keys[0]), (0, 4));
        // The third waits: stopped on its second look, it has claimed nothing.
        let looks = AtomicUsize::new(0);
        let third = ahead.claim(
            2,
            &fake,
            |_| {
                if looks.fetch_add(1, Ordering::SeqCst) == 1 {
                    cancel.request();
                }
                false
            },
            &cancel,
        );
        assert!(third.is_none());
        assert_eq!(ahead.lock().shares, SHARES);
    }

    #[test]
    fn a_group_the_service_faltered_on_rests_while_the_next_ones_go() {
        let path = |_: u64| PathBuf::from("never");
        let nothing = |_: u64| false;
        let cancel = Cancel::new();
        let mut ahead = Ahead::of(lines(12), nothing);
        // Longer than any machine takes over this; it ends when told to.
        ahead.rest = Duration::from_secs(3600);
        ahead.lock().answered = true;
        let bad = Fake::new(4, Some(true));
        let mut order = Vec::new();
        for _ in 0..2 {
            let claim = ahead.claim(0, &bad, nothing, &cancel).expect("a group");
            order.push(claim.keys[0]);
            let _ = claim.speak(&bad, path, Path::new("ffmpeg"), &cancel);
        }
        // Line 0 is wanted, but its group rests: the next goes, then the next.
        assert_eq!(order, [0, 4]);
        let good = ahead.claim(0, &bad, nothing, &cancel).expect("a group");
        assert_eq!(good.keys[0], 8);
        ahead
            .lock()
            .resting
            .values_mut()
            .for_each(|until| *until = Instant::now());
        let again = ahead.claim(0, &bad, nothing, &cancel).expect("rested");
        assert_eq!((again.keys[0], again.shared()), (0, 4));
    }

    #[test]
    fn a_line_of_another_provider_is_never_in_the_group() {
        let mut mixed = lines(4);
        mixed[1].provider = "somebody-else".to_owned();
        let ahead = Ahead::of(mixed, |_| false);
        let fake = Fake::new(16, None);
        let claim = ahead.claim(0, &fake, |_| false, &Cancel::new());
        assert_eq!(claim.expect("a group").keys, [0, 2, 3]);
    }

    #[test]
    fn a_render_stops_sharing_when_lines_keep_not_coming_apart() {
        let dir = scratch("misfits");
        let fake = Fake::new(4, Some(false));
        let ahead = Ahead::of(lines(40), |_| false);
        assert_eq!(film(&ahead, 40, &fake, &dir).len(), 40);
        // One more may be under way when the third comes back.
        let asked = fake.asked.load(Ordering::SeqCst);
        assert!((3..=4).contains(&asked), "{asked}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_line_nobody_was_told_about_and_a_stopped_run() {
        // The Voice screen's preview: no film, so no neighbours.
        let ahead = Ahead::default();
        let fake = Fake::new(16, None);
        let claim = ahead
            .claim(7, &fake, |_| false, &Cancel::new())
            .expect("free");
        assert_eq!(claim.shared(), 0);
        // Its key is taken all the same, and Stop reaches whoever waits on it.
        let cancel = Cancel::new();
        cancel.request();
        assert!(ahead.claim(7, &fake, |_| false, &cancel).is_none());
        drop(claim);
        assert!(ahead.claim(7, &fake, |_| true, &Cancel::new()).is_none());
    }
}
