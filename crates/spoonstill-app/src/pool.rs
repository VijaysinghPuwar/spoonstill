//! A bounded worker pool (D-044, D-045).
//!
//! D-044 is blunt about this: an unbounded fan-out over 500 scenes is a
//! defect, not an optimisation gone wrong. Five hundred concurrent FFmpeg
//! children would exhaust memory long before they exhausted the CPU — a 1080p
//! segment peaks near 780 MB (`ffmpeg-findings.md` §10b), so the 24 GB machine
//! this was measured on runs out at about thirty.
//!
//! So work is admitted through a fixed number of workers, and the number is a
//! product decision rather than an accident of how many items there are.
//!
//! ## What this pool guarantees
//!
//! - **Bounded.** At most `jobs` items are in flight, whatever the item count.
//! - **Order-preserving.** Results come back indexed by input position, so a
//!   film's segments concatenate in scene order no matter which worker
//!   finished first. Concurrency changes the *timing* of a render and nothing
//!   else — same inputs, same film, byte for byte (D-035).
//! - **Cancellable at the item boundary** (D-045): once cancellation is
//!   requested, no further item is admitted. Work already in flight stops
//!   through its own ladder — for a render, the FFmpeg quit/kill sequence in
//!   [`spoonstill_media::command`].
//!
//! ## Why threads rather than an async runtime
//!
//! The unit of work here is a child process that takes seconds. There is no
//! I/O concurrency problem to solve, so a runtime would add a dependency, a
//! colour to every function signature, and no throughput. `std::thread::scope`
//! lets a worker borrow the caller's data without an `Arc` around all of it.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Condvar, Mutex};

use spoonstill_media::scene::Cancel;

/// Most workers we will start without being asked to.
///
/// Four, and it is measured rather than chosen (`ffmpeg-findings.md` §10a).
/// Twelve 1080p scenes on this ten-core machine:
///
/// | `--jobs` | wall clock | speedup |
/// |---|---|---|
/// | 1 | 13.23 s | 1.00x |
/// | 2 | 8.56 s | 1.55x |
/// | 3 | 7.24 s | 1.83x |
/// | 4 | 7.17 s | 1.85x |
/// | 8 | 6.90 s | 1.92x |
///
/// The curve flattens at three, because x264 at `medium` already threads
/// internally — one worker was using 2.7 cores on its own, so extra workers
/// mostly compete with the threads of the ones already running. Memory does
/// **not** flatten: each concurrent segment peaks near 780 MB, so doubling
/// four to eight costs about 3 GB of resident memory to buy 4% of wall clock.
///
/// So the automatic default stops at four. `--jobs` is not capped — an
/// operator who knows their machine can ask for sixteen — and D-044's
/// RAM-derived capacity arrives at M3 with n=500 measurements behind it.
pub const MAX_AUTO_JOBS: usize = 4;

/// Roughly how much memory one concurrent 1080p segment needs, in bytes.
///
/// 780 MB, measured (`ffmpeg-findings.md` §10b). Not used to size the pool yet
/// — that is D-044's M3 deliverable — but recorded here as the number that
/// makes `--jobs 16` a decision about memory rather than about cores.
pub const SEGMENT_MEMORY_BYTES: u64 = 780 * 1024 * 1024;

/// How many workers to start when nobody said.
///
/// One per two cores, capped by [`MAX_AUTO_JOBS`], never zero. Half rather
/// than one per core because each worker is itself multi-threaded: at
/// `--jobs 1` the encoder was already using 2.7 of this machine's ten cores,
/// so one worker per core would oversubscribe by that factor and leave nothing
/// for the machine its operator is also using.
#[must_use]
pub fn default_jobs() -> usize {
    default_jobs_within(cores(), MAX_AUTO_JOBS)
}

/// The cap on [`MAX_AUTO_JOBS`]'s rule when a graphics card encodes (D-234).
///
/// Four was measured for x264, which threads inside each worker. With the
/// card encoding, a worker's processor share is the picture — zoompan, or a
/// living picture drawn on one thread (D-225) — and four of them left half of
/// an eight-core Ryzen 7 7700X idle. Measured there, 30 scenes of the
/// author's project, every scene rendered:
///
/// | encoder, camera, size | 4 at once | 8 at once | |
/// |---|---|---|---|
/// | NVENC, recap, 1440p | 73.0 s, CPU 48% | 54.1 s, CPU 79% | 1.35x |
/// | AMF, recap, 1440p | 75.6 s | 64.2 s | 1.18x |
/// | NVENC, classic, 1080p | 26.1 s | 22.4 s | 1.17x |
///
/// Eight, not one per two cores without end: a consumer NVIDIA card opens at
/// most eight encoder sessions at once on current drivers. A scene refused a
/// session is encoded on the processor (D-199) — slower, never lost. Memory
/// still has the last word (D-144): this widens the core rule, not the budget.
pub const MAX_AUTO_JOBS_GRAPHICS: usize = 8;

/// How many workers to start when nobody said, for a render whose video is
/// encoded by `graphics` (a card) or by the processor.
#[must_use]
pub fn default_jobs_for(graphics: bool) -> usize {
    default_jobs_within(
        cores(),
        if graphics {
            MAX_AUTO_JOBS_GRAPHICS
        } else {
            MAX_AUTO_JOBS
        },
    )
}

/// One per two `cores`, never more than `cap`, never zero.
#[must_use]
pub fn default_jobs_within(cores: usize, cap: usize) -> usize {
    cores.div_euclid(2).clamp(1, cap.max(1))
}

fn cores() -> usize {
    std::thread::available_parallelism().map_or(1, std::num::NonZeroUsize::get)
}

/// What a worker did, or why it did not.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome<T> {
    /// The worker ran and produced this.
    Done(T),
    /// The item was never admitted, and why.
    NotAdmitted(NotStarted),
}

/// Why an item was never admitted (D-174).
///
/// It carried no reason until it had two, and the caller's message still said
/// the only one it used to have: a single failed narration reported five
/// scenes as *"not started — the run was cancelled"* when nobody had cancelled
/// anything. A caller that has to infer this is a caller that will be wrong
/// again the next time a reason is added.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotStarted {
    /// Cancellation was requested before this item was admitted (D-045).
    Cancelled,
    /// An earlier item's first stage failed, so the run was already doomed and
    /// buying more narration would be buying it for a film nobody gets
    /// (D-014). Only [`pipeline`] produces this.
    EarlierFailure,
}

impl<T> Outcome<T> {
    /// The value, if there is one.
    pub fn done(self) -> Option<T> {
        match self {
            Outcome::Done(value) => Some(value),
            Outcome::NotAdmitted(_) => None,
        }
    }

    /// Whether this item never ran, for any reason.
    #[must_use]
    pub const fn was_skipped(&self) -> bool {
        matches!(self, Outcome::NotAdmitted(_))
    }
}

/// Run `work` over `items` with at most `jobs` in flight.
///
/// Results are returned in input order. `work` receives the item's index, so a
/// worker can name what it is doing without the caller threading an id through
/// the item type.
///
/// `jobs` is clamped to at least one and to at most the number of items —
/// starting five workers for three scenes is two threads that do nothing but
/// exist.
#[must_use]
pub fn run<T, R, F>(items: &[T], jobs: usize, cancel: &Cancel, work: F) -> Vec<Outcome<R>>
where
    T: Sync,
    R: Send,
    F: Fn(usize, &T) -> R + Sync,
{
    if items.is_empty() {
        return Vec::new();
    }

    let workers = jobs.clamp(1, items.len());
    let next = AtomicUsize::new(0);
    let results: Mutex<Vec<Option<R>>> = Mutex::new((0..items.len()).map(|_| None).collect());

    std::thread::scope(|scope| {
        for _ in 0..workers {
            scope.spawn(|| {
                loop {
                    // D-045's first rung: stop *admitting* work. Whatever is
                    // already running gets to finish or to be cancelled on its
                    // own terms; nothing new starts.
                    if cancel.is_requested() {
                        return;
                    }
                    let index = next.fetch_add(1, Ordering::SeqCst);
                    let Some(item) = items.get(index) else { return };

                    let value = work(index, item);

                    // The lock is held only to place a finished value, never
                    // across the work itself — otherwise this would be an
                    // elaborate way of running one job at a time.
                    if let Ok(mut slot) = results.lock() {
                        slot[index] = Some(value);
                    }
                }
            });
        }
    });

    results
        .into_inner()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .into_iter()
        .map(|value| value.map_or(Outcome::NotAdmitted(NotStarted::Cancelled), Outcome::Done))
        .collect()
}

/// One stage's results: one entry per input item, in input order.
///
/// A name rather than the type written out, because [`pipeline`] returns two of
/// them and the pair is unreadable inline.
pub type Staged<T, E> = Vec<Outcome<Result<T, E>>>;

/// Run two dependent stages over the same items, overlapping them (D-146).
///
/// Stage one runs `first_jobs` at a time; stage two runs `second_jobs` at a
/// time and starts on an item **as soon as that item's stage one finished** —
/// not when the whole of stage one has. That is the difference this function
/// exists for: a film's narrations are network-bound and its segments are
/// CPU-bound, and running them as two barriers left a quarter of every cold
/// render with the CPU idle (`findings.md` F-12).
///
/// ## What it guarantees
///
/// - **Both stages are bounded**, independently. At most `first_jobs` +
///   `second_jobs` items are in flight.
/// - **Both result vectors are in input order**, exactly as [`run`]'s is. The
///   overlap changes when work happens and nothing about what comes back.
/// - **Stage two only ever sees a stage one that succeeded.** An item whose
///   first stage failed is `NotAdmitted` in the second — its failure is in the
///   first vector, which the caller reports. Every `NotAdmitted` says **why**
///   it was not admitted (D-174), because there are two reasons and they read
///   very differently to the person holding the failure.
/// - **Cancellation stops admission in both** (D-045).
/// - **A stage-one failure stops admitting stage two.** Without it, one failed
///   narration at scene 1 would encode all 499 other segments before the run
///   was allowed to fail — work the old two-barrier shape never did, because
///   it failed at the barrier. What is *reported* is unchanged, since the
///   caller checks the first vector before the second.
///
/// The value from stage one is moved through the queue and handed back in the
/// first vector, so nothing is cloned and the caller still owns it afterwards.
#[must_use]
pub fn pipeline<T, A, B, E1, E2, F, G>(
    items: &[T],
    first_jobs: usize,
    second_jobs: usize,
    cancel: &Cancel,
    first: F,
    second: G,
) -> (Staged<A, E1>, Staged<B, E2>)
where
    T: Sync,
    A: Send,
    B: Send,
    E1: Send,
    E2: Send,
    F: Fn(usize, &T) -> Result<A, E1> + Sync,
    G: Fn(usize, &T, &A) -> Result<B, E2> + Sync,
{
    let order: Vec<usize> = (0..items.len()).collect();
    pipeline_in(
        items,
        &order,
        first_jobs,
        second_jobs,
        cancel,
        first,
        second,
    )
}

/// [`pipeline`], admitting stage one in `order` rather than input order
/// (D-199). Every guarantee above holds, and both result vectors are still in
/// **input** order; only *when* an item starts changes.
///
/// It exists because input order let a few slow items starve every fast one
/// behind them. A film whose narrations are mostly in the cache, with a few
/// lines the voice service is throttling, put all eight audio workers on those
/// few — and the 15 600 scenes ready behind them could not start, so the
/// graphics card sat idle for the whole throttle. Measured on the author's
/// project at forty times, 2026-10-07. Admitting the ready ones first keeps
/// the encoders busy while the slow ones wait.
///
/// `order` must hold every index of `items` exactly once; anything else is a
/// caller's bug and is caught in debug builds.
#[must_use]
pub fn pipeline_in<T, A, B, E1, E2, F, G>(
    items: &[T],
    order: &[usize],
    first_jobs: usize,
    second_jobs: usize,
    cancel: &Cancel,
    first: F,
    second: G,
) -> (Staged<A, E1>, Staged<B, E2>)
where
    T: Sync,
    A: Send,
    B: Send,
    E1: Send,
    E2: Send,
    F: Fn(usize, &T) -> Result<A, E1> + Sync,
    G: Fn(usize, &T, &A) -> Result<B, E2> + Sync,
{
    pipeline_requeuing(
        items,
        order,
        first_jobs,
        &Elastic::fixed(second_jobs),
        cancel,
        &Requeue::never(),
        first,
        second,
    )
}

/// What stage one does with a failure that could go the other way on a later
/// try (D-231).
///
/// Without this, any stage-one failure ends admission for the whole run —
/// right for a failure that will repeat, and ruinous for one that will not. On
/// 2026-12-18 a 720-scene film was started six times in three hours. Three of
/// those runs stopped on one or two lines the voice service had answered with
/// silence, with up to **621 scenes never started**, and each restart began
/// again from wherever that one line sat.
pub struct Requeue<'a, E> {
    /// Whether this failure is worth another try once the rest have had
    /// theirs. `false` for everything ends admission exactly as before.
    pub later: &'a (dyn Fn(&E) -> bool + Sync),
    /// How many more times one item is tried after its first failure.
    pub rounds: u32,
    /// How many such failures in a row, with **nothing succeeding between
    /// them**, mean the trouble is the run's and not the item's. The streak
    /// that trips it ends admission just as a lasting failure does, so a
    /// service that has gone away entirely still stops the run in minutes
    /// instead of failing every remaining item one at a time.
    pub streak: usize,
    /// How long after its failure an item waits before it is tried again.
    /// Only ever waited at the end of the run, when there is nothing else
    /// left to do; the operator's Stop interrupts it (D-186).
    pub pause: std::time::Duration,
    /// Told each time an item is sent to the back, with the failure that sent
    /// it — and only then, so a caller that says "asked again later" never
    /// says it of an item that will not be.
    pub requeued: &'a (dyn Fn(usize, &E) + Sync),
}

impl<E> Requeue<'_, E> {
    /// Every failure ends admission: what [`pipeline_in`] has always done.
    #[must_use]
    pub fn never() -> Self {
        Requeue {
            later: &|_| false,
            rounds: 0,
            streak: 1,
            pause: std::time::Duration::ZERO,
            requeued: &|_, _| {},
        }
    }
}

/// [`pipeline_in`], with failures `requeue` calls worth another try sent to
/// the back of the queue rather than ending the run (D-231).
///
/// Every guarantee of [`pipeline`] holds. What changes is what one stage-one
/// failure does:
///
/// - **One `requeue.later` accepts** goes to the back: every item still in
///   `order` is admitted first, and stage two carries on with all of them.
///   Once `order` is spent, the failed items are tried again, each at most
///   `requeue.rounds` more times and no sooner than `requeue.pause` after it
///   failed. Its slot holds the latest failure meanwhile, so an item the run
///   never got back to is still reported as the failure it was — never as
///   "not started" and never as a success.
/// - **`requeue.streak` of them in a row**, with no success between, ends
///   admission as any other failure does.
/// - **Anything else** ends admission at once, exactly as before.
#[must_use]
#[allow(clippy::too_many_arguments, clippy::too_many_lines)]
pub fn pipeline_requeuing<T, A, B, E1, E2, F, G>(
    items: &[T],
    order: &[usize],
    first_jobs: usize,
    second_jobs: &Elastic<'_>,
    cancel: &Cancel,
    requeue: &Requeue<'_, E1>,
    first: F,
    second: G,
) -> (Staged<A, E1>, Staged<B, E2>)
where
    T: Sync,
    A: Send,
    B: Send,
    E1: Send,
    E2: Send,
    F: Fn(usize, &T) -> Result<A, E1> + Sync,
    G: Fn(usize, &T, &A) -> Result<B, E2> + Sync,
{
    debug_assert_eq!(order.len(), items.len(), "the order names every item");
    debug_assert!(
        {
            let mut seen = vec![false; items.len()];
            order
                .iter()
                .all(|&i| i < seen.len() && !std::mem::replace(&mut seen[i], true))
        },
        "the order names each item once"
    );
    if items.is_empty() {
        return (Vec::new(), Vec::new());
    }

    let producers = first_jobs.clamp(1, items.len());
    let consumers = second_jobs
        .most
        .max(second_jobs.start)
        .clamp(1, items.len());
    let crew = Mutex::new(Crew {
        running: second_jobs.start.clamp(1, consumers),
        since: std::time::Instant::now(),
    });

    let next = AtomicUsize::new(0);
    let first_failed = AtomicBool::new(false);
    // Failures `requeue.later` accepted since the last success.
    let streak = AtomicUsize::new(0);
    // What to try again once `order` is spent: the item, when it failed, and
    // how many times it has been tried again already.
    let again: Mutex<std::collections::VecDeque<(usize, std::time::Instant, u32)>> =
        Mutex::new(std::collections::VecDeque::new());
    let firsts: Mutex<Vec<Option<Result<A, E1>>>> =
        Mutex::new((0..items.len()).map(|_| None).collect());
    let seconds: Mutex<Vec<Option<Result<B, E2>>>> =
        Mutex::new((0..items.len()).map(|_| None).collect());

    // The hand-off. `live` is how many producers are still running, and it is
    // the *only* thing that tells a consumer no more work is coming — a queue
    // that is empty right now says nothing about that.
    let handoff: Mutex<Handoff<A>> = Mutex::new(Handoff {
        ready: std::collections::VecDeque::new(),
        live: producers,
    });
    let arrived = Condvar::new();

    std::thread::scope(|scope| {
        for _ in 0..producers {
            scope.spawn(|| {
                let _leaving = Leaving {
                    handoff: &handoff,
                    arrived: &arrived,
                    first_done: second_jobs.first_done,
                };
                let _panicked = Panicked(&first_failed);
                loop {
                    // D-045's first rung, same as `run`: stop admitting.
                    // Also stop admitting if stage one has already failed.
                    if cancel.is_requested() || first_failed.load(Ordering::SeqCst) {
                        break;
                    }
                    let (index, tried_again) =
                        if let Some(&index) = order.get(next.fetch_add(1, Ordering::SeqCst)) {
                            (index, 0)
                        } else {
                            // `order` is spent, so what is left is the items
                            // that failed in a way worth trying again (D-231).
                            // A producer that finds none leaves: one that
                            // sends an item back is still running, and takes
                            // it up again itself.
                            let Some((index, failed_at, tried)) =
                                again.lock().ok().and_then(|mut queue| queue.pop_front())
                            else {
                                break;
                            };
                            cancel.sleep(requeue.pause.saturating_sub(failed_at.elapsed()));
                            if cancel.is_requested() || first_failed.load(Ordering::SeqCst) {
                                // Its slot already holds the failure, which
                                // is what it is reported as.
                                break;
                            }
                            (index, tried)
                        };
                    let Some(item) = items.get(index) else { break };

                    match first(index, item) {
                        Ok(value) => {
                            streak.store(0, Ordering::SeqCst);
                            if let Ok(mut handoff) = handoff.lock() {
                                handoff.ready.push_back((index, value));
                            }
                            arrived.notify_one();
                        }
                        Err(error) => {
                            if (requeue.later)(&error) {
                                let in_a_row = streak.fetch_add(1, Ordering::SeqCst) + 1;
                                if in_a_row >= requeue.streak.max(1) {
                                    first_failed.store(true, Ordering::SeqCst);
                                } else if tried_again < requeue.rounds
                                    && let Ok(mut queue) = again.lock()
                                {
                                    queue.push_back((
                                        index,
                                        std::time::Instant::now(),
                                        tried_again + 1,
                                    ));
                                    drop(queue);
                                    (requeue.requeued)(index, &error);
                                }
                            } else {
                                first_failed.store(true, Ordering::SeqCst);
                            }
                            // Kept whether or not it is tried again: a later
                            // success overwrites it, and an item the run never
                            // gets back to is reported as the failure it was.
                            if let Ok(mut slot) = firsts.lock() {
                                slot[index] = Some(Err(error));
                            }
                        }
                    }
                }
            });
        }

        for place in 0..consumers {
            let (handoff, arrived, crew) = (&handoff, &arrived, &crew);
            let (firsts, seconds) = (&firsts, &seconds);
            let (first_failed, second) = (&first_failed, &second);
            scope.spawn(move || {
                let _panicked = Panicked(first_failed);
                loop {
                    if !on_the_crew(place, second_jobs, crew, handoff, first_failed) {
                        return;
                    }
                    let Some((index, value)) = take(handoff, arrived) else {
                        return;
                    };

                    // Admitted or not, stage one's value goes back to the
                    // caller: it is the narration this run resolved, and the
                    // caller counts and reports it whatever happened next.
                    let skip = cancel.is_requested() || first_failed.load(Ordering::SeqCst);
                    if !skip {
                        let result = second(index, &items[index], &value);
                        if let Ok(mut slot) = seconds.lock() {
                            slot[index] = Some(result);
                        }
                    }
                    if let Ok(mut slot) = firsts.lock() {
                        slot[index] = Some(Ok(value));
                    }
                }
            });
        }
    });

    // One reason for the whole run, because both causes are run-level: a
    // producer breaks out of admission for one or the other, and every slot it
    // did not reach has the same answer. Cancellation wins where both hold —
    // the operator did that on purpose, and the caller already collapses a
    // cancelled run to one line.
    let why = if cancel.is_requested() {
        NotStarted::Cancelled
    } else {
        NotStarted::EarlierFailure
    };
    (into_outcomes(firsts, why), into_outcomes(seconds, why))
}

/// How many stage-two workers may run, decided while they run (D-243).
///
/// The count used to be settled once, before anything started. On 2026-12-21 a
/// 381-scene film began while other programs and the voice held most of a
/// 16 GB machine: two workers fitted, two were started, and two ran for the
/// next two hours, long after the voice had finished and given its memory
/// back. Five fitted for most of that time, and five are 1.7 times as fast.
pub struct Elastic<'a> {
    /// Workers that run from the start, whatever `room` says.
    pub start: usize,
    /// The most that ever run at once. Equal to `start` for a fixed count.
    pub most: usize,
    /// How long after one change the next is considered: long enough for a
    /// new worker to have taken the memory it is going to take, so the next
    /// reading counts it.
    pub every: std::time::Duration,
    /// Asked with the number running now.
    pub room: &'a (dyn Fn(usize) -> Room + Sync),
    /// Told the new number each time it changes.
    pub changed: &'a (dyn Fn(usize) + Sync),
    /// Called once, when stage one has nothing more to do and before stage two
    /// is finished, so what only stage one needed can be let go of.
    pub first_done: &'a (dyn Fn() + Sync),
}

/// What [`Elastic::room`] found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Room {
    /// Another worker fits.
    More,
    /// As many as there should be.
    Enough,
    /// Too many: one should stop once its item is finished.
    Fewer,
}

impl Elastic<'_> {
    /// The same number of workers from beginning to end.
    #[must_use]
    pub fn fixed(jobs: usize) -> Self {
        Elastic {
            start: jobs,
            most: jobs,
            every: std::time::Duration::ZERO,
            room: &|_| Room::Enough,
            changed: &|_| {},
            first_done: &|| {},
        }
    }
}

/// The running count, and when it last changed.
struct Crew {
    running: usize,
    since: std::time::Instant,
}

/// What stage one has finished and stage two has not started.
struct Handoff<A> {
    ready: std::collections::VecDeque<(usize, A)>,
    /// Producers still running. Zero means the queue will never refill.
    live: usize,
}

/// Counts a stage-one worker out however it ends, a panic included.
///
/// Only the count tells a stage-two worker that no more is coming, and one that
/// a panic had left too high kept them waiting for good: a render that never
/// ended, and that Stop could not end (D-253).
struct Leaving<'a, A> {
    handoff: &'a Mutex<Handoff<A>>,
    arrived: &'a Condvar,
    first_done: &'a (dyn Fn() + Sync),
}

impl<A> Drop for Leaving<'_, A> {
    fn drop(&mut self) {
        // Last one out tells every waiting consumer that nothing more is
        // coming. Under the lock, so a consumer cannot check `live` and then
        // miss the notification.
        let last = {
            let mut handoff = self
                .handoff
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            handoff.live -= 1;
            handoff.live == 0
        };
        self.arrived.notify_all();
        if last {
            (self.first_done)();
        }
    }
}

/// Ends admission when the worker holding it panics. The panic is raised again
/// once every worker has left, so none should start another hour of scenes
/// first.
struct Panicked<'a>(&'a AtomicBool);

impl Drop for Panicked<'_> {
    fn drop(&mut self) {
        if std::thread::panicking() {
            self.0.store(true, Ordering::SeqCst);
        }
    }
}

/// Wait until the worker at `place` is one of those that should be running;
/// `false` when there is nothing left for it to do (D-243), or nothing more is
/// to be started: the one worker that was running may be the one that panicked,
/// and then nobody empties the queue.
///
/// Places are filled from the bottom, so the count says which run: every
/// place below it. Only the first one not running asks whether there is room
/// for it, and only the last one running asks whether there is still room, so
/// one reading changes the count by one. The first place always runs.
fn on_the_crew<A>(
    place: usize,
    jobs: &Elastic<'_>,
    crew: &Mutex<Crew>,
    handoff: &Mutex<Handoff<A>>,
    over: &AtomicBool,
) -> bool {
    /// How often a waiting worker looks again. It sleeps rather than waiting
    /// on `arrived`, which wakes one waiter for each finished item: one that
    /// is not running would take that wake-up from one that is.
    const LOOK: std::time::Duration = std::time::Duration::from_millis(50);
    if place == 0 || jobs.most <= jobs.start {
        return true;
    }
    loop {
        if over.load(Ordering::SeqCst) {
            return false;
        }
        // Nothing to join for: no item is waiting, and perhaps none will be.
        let waiting = {
            let Ok(guard) = handoff.lock() else {
                return false;
            };
            if guard.ready.is_empty() && guard.live == 0 {
                return false;
            }
            !guard.ready.is_empty()
        };
        let Ok(mut now) = crew.lock() else {
            return false;
        };
        let settled = now.since.elapsed() >= jobs.every;
        let running = now.running;
        let changed = if place + 1 == running && settled && (jobs.room)(running) == Room::Fewer {
            now.running = running - 1;
            true
        } else if place == running && settled && waiting && (jobs.room)(running) == Room::More {
            now.running = running + 1;
            true
        } else {
            false
        };
        if changed {
            now.since = std::time::Instant::now();
        }
        let count = now.running;
        drop(now);
        if changed {
            (jobs.changed)(count);
        }
        if place < count {
            return true;
        }
        std::thread::sleep(LOOK);
    }
}

/// Wait for the next finished item, or `None` when there will not be one.
fn take<A>(handoff: &Mutex<Handoff<A>>, arrived: &Condvar) -> Option<(usize, A)> {
    let mut guard = handoff.lock().ok()?;
    loop {
        if let Some(pair) = guard.ready.pop_front() {
            return Some(pair);
        }
        if guard.live == 0 {
            return None;
        }
        guard = arrived.wait(guard).ok()?;
    }
}

fn into_outcomes<R>(slots: Mutex<Vec<Option<R>>>, why: NotStarted) -> Vec<Outcome<R>> {
    slots
        .into_inner()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .into_iter()
        .map(|value| value.map_or(Outcome::NotAdmitted(why), Outcome::Done))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicU32;
    use std::time::Duration;

    /// The property the whole design rests on: what comes back is in input
    /// order, whatever order the workers finished in. Segments concatenate by
    /// this ordering, so getting it wrong would scramble a film rather than
    /// slow it down.
    /// D-199: stage one is admitted in the order given — the ready scenes
    /// before the ones waiting on the voice service — while both result
    /// vectors stay in input order, so the film is assembled exactly as before.
    #[test]
    fn an_admission_order_changes_when_and_not_what() {
        let items: Vec<u32> = (0..6).collect();
        let order = [3, 5, 0, 1, 2, 4];
        let admitted = Mutex::new(Vec::new());
        let (firsts, seconds) = pipeline_in(
            &items,
            &order,
            1,
            1,
            &Cancel::new(),
            |index, item| {
                admitted.lock().unwrap().push(index);
                Ok::<_, ()>(item * 10)
            },
            |_, _, value| Ok::<_, ()>(value + 1),
        );
        assert_eq!(
            *admitted.lock().unwrap(),
            order,
            "admitted in the order given"
        );
        let firsts: Vec<u32> = firsts
            .into_iter()
            .map(|o| match o {
                Outcome::Done(Ok(v)) => v,
                _ => panic!("every item ran"),
            })
            .collect();
        assert_eq!(
            firsts,
            vec![0, 10, 20, 30, 40, 50],
            "results in input order"
        );
        let seconds: Vec<u32> = seconds
            .into_iter()
            .map(|o| match o {
                Outcome::Done(Ok(v)) => v,
                _ => panic!("every item ran"),
            })
            .collect();
        assert_eq!(seconds, vec![1, 11, 21, 31, 41, 51]);
    }

    #[test]
    fn results_come_back_in_input_order() {
        // Reverse-sleep, so completion order is the opposite of input order.
        let items: Vec<u64> = (0..8).collect();
        let outcomes = run(&items, 4, &Cancel::new(), |_, item| {
            std::thread::sleep(Duration::from_millis((8 - item) * 5));
            item * 10
        });

        let values: Vec<u64> = outcomes.into_iter().filter_map(Outcome::done).collect();
        assert_eq!(values, vec![0, 10, 20, 30, 40, 50, 60, 70]);
    }

    /// Bounded means bounded: the count in flight never exceeds `jobs`, no
    /// matter how many items there are. This is the D-044 defect, asserted.
    #[test]
    fn never_more_than_jobs_are_in_flight() {
        static IN_FLIGHT: AtomicU32 = AtomicU32::new(0);
        static PEAK: AtomicU32 = AtomicU32::new(0);
        IN_FLIGHT.store(0, Ordering::SeqCst);
        PEAK.store(0, Ordering::SeqCst);

        let items: Vec<u32> = (0..40).collect();
        let _ = run(&items, 3, &Cancel::new(), |_, _| {
            let now = IN_FLIGHT.fetch_add(1, Ordering::SeqCst) + 1;
            PEAK.fetch_max(now, Ordering::SeqCst);
            std::thread::sleep(Duration::from_millis(2));
            IN_FLIGHT.fetch_sub(1, Ordering::SeqCst);
        });

        assert!(PEAK.load(Ordering::SeqCst) <= 3, "the pool is not bounded");
    }

    /// D-045: cancellation stops admission. Items that never started come back
    /// as `NotAdmitted` rather than as a silent gap or a fabricated result.
    #[test]
    fn cancellation_stops_admitting_work() {
        let cancel = Cancel::new();
        let items: Vec<u32> = (0..200).collect();

        let outcomes = run(&items, 2, &cancel, |index, item| {
            if index == 1 {
                cancel.request();
            }
            std::thread::sleep(Duration::from_millis(1));
            *item
        });

        let skipped = outcomes.iter().filter(|o| o.was_skipped()).count();
        assert!(skipped > 0, "cancellation admitted every item anyway");
        assert!(
            outcomes.len() == items.len(),
            "a cancelled run still accounts for every item"
        );
    }

    #[test]
    fn an_empty_batch_starts_no_workers() {
        let items: Vec<u32> = Vec::new();
        let outcomes = run(&items, 4, &Cancel::new(), |_, _| unreachable!());
        assert!(outcomes.is_empty());
    }

    /// Nonsense job counts are corrected rather than trusted: zero would mean
    /// a render that never starts, and forty workers for three scenes is
    /// thirty-seven threads that exist to do nothing.
    #[test]
    fn the_worker_count_is_clamped_to_something_sensible() {
        let items: Vec<u32> = (0..3).collect();
        for jobs in [0, 1, 40] {
            let outcomes = run(&items, jobs, &Cancel::new(), |_, item| *item);
            let values: Vec<u32> = outcomes.into_iter().filter_map(Outcome::done).collect();
            assert_eq!(values, vec![0, 1, 2], "jobs = {jobs}");
        }
    }

    #[test]
    fn the_default_is_at_least_one_and_never_runaway() {
        let jobs = default_jobs();
        assert!((1..=MAX_AUTO_JOBS).contains(&jobs), "{jobs}");
    }

    /// D-234. The processor keeps D-076's four; a card lifts the cap to eight,
    /// and the rule is still one worker per two cores below that.
    #[test]
    fn a_graphics_card_lifts_the_cap_and_the_processor_keeps_four() {
        assert_eq!(default_jobs_within(16, MAX_AUTO_JOBS), 4);
        assert_eq!(default_jobs_within(16, MAX_AUTO_JOBS_GRAPHICS), 8);
        assert_eq!(default_jobs_within(64, MAX_AUTO_JOBS_GRAPHICS), 8);
        assert_eq!(default_jobs_within(8, MAX_AUTO_JOBS_GRAPHICS), 4);
        assert_eq!(default_jobs_within(1, MAX_AUTO_JOBS_GRAPHICS), 1);
        assert_eq!(default_jobs_for(false), default_jobs());
        assert!(default_jobs_for(true) >= default_jobs_for(false));
    }

    /// The property `pipeline` exists for (D-146): stage two starts on an item
    /// while stage one is still working on others. Asserted as an *ordering of
    /// events*, not as a wall-clock number, because a shared runner is slow for
    /// reasons that are not defects.
    #[test]
    fn the_second_stage_starts_before_the_first_stage_finishes() {
        static SECOND_STARTED: AtomicU32 = AtomicU32::new(0);
        static FIRST_FINISHED: AtomicU32 = AtomicU32::new(0);
        SECOND_STARTED.store(0, Ordering::SeqCst);
        FIRST_FINISHED.store(0, Ordering::SeqCst);
        // Set when a second-stage item runs while first-stage items remain.
        static OVERLAPPED: AtomicBool = AtomicBool::new(false);
        OVERLAPPED.store(false, Ordering::SeqCst);

        let items: Vec<u32> = (0..8).collect();
        let (firsts, seconds) = pipeline(
            &items,
            2,
            2,
            &Cancel::new(),
            |_, item: &u32| -> Result<u32, ()> {
                std::thread::sleep(Duration::from_millis(10));
                FIRST_FINISHED.fetch_add(1, Ordering::SeqCst);
                Ok(*item)
            },
            |_, _item: &u32, value: &u32| -> Result<u32, ()> {
                SECOND_STARTED.fetch_add(1, Ordering::SeqCst);
                if FIRST_FINISHED.load(Ordering::SeqCst) < 8 {
                    OVERLAPPED.store(true, Ordering::SeqCst);
                }
                std::thread::sleep(Duration::from_millis(10));
                Ok(value * 10)
            },
        );

        assert!(
            OVERLAPPED.load(Ordering::SeqCst),
            "every second-stage item waited for the whole first stage — this is \
             the two-barrier shape pipelining replaces"
        );
        let a: Vec<u32> = firsts
            .into_iter()
            .filter_map(Outcome::done)
            .map(Result::unwrap)
            .collect();
        let b: Vec<u32> = seconds
            .into_iter()
            .filter_map(Outcome::done)
            .map(Result::unwrap)
            .collect();
        assert_eq!(
            a,
            (0..8).collect::<Vec<u32>>(),
            "first stage, in input order"
        );
        assert_eq!(
            b,
            (0..8).map(|i| i * 10).collect::<Vec<u32>>(),
            "second stage, in input order"
        );
    }

    /// Order is the whole reason segments concatenate into a film rather than
    /// a shuffle, so it is asserted against completion order that is the
    /// reverse of input order in **both** stages.
    #[test]
    fn both_stages_come_back_in_input_order() {
        let items: Vec<u64> = (0..10).collect();
        let (firsts, seconds) = pipeline(
            &items,
            4,
            4,
            &Cancel::new(),
            |_, item: &u64| -> Result<u64, ()> {
                std::thread::sleep(Duration::from_millis((10 - item) * 3));
                Ok(*item)
            },
            |_, _, value: &u64| -> Result<u64, ()> {
                std::thread::sleep(Duration::from_millis(*value * 3));
                Ok(value + 100)
            },
        );

        let a: Vec<u64> = firsts
            .into_iter()
            .filter_map(Outcome::done)
            .map(Result::unwrap)
            .collect();
        let b: Vec<u64> = seconds
            .into_iter()
            .filter_map(Outcome::done)
            .map(Result::unwrap)
            .collect();
        assert_eq!(a, (0..10).collect::<Vec<u64>>());
        assert_eq!(b, (0..10).map(|i| i + 100).collect::<Vec<u64>>());
    }

    /// Two pools, two bounds. The whole point of separate numbers is that the
    /// network-bound stage can be wider than the memory-bound one (D-044).
    #[test]
    fn each_stage_is_bounded_by_its_own_job_count() {
        static FIRST_NOW: AtomicU32 = AtomicU32::new(0);
        static FIRST_PEAK: AtomicU32 = AtomicU32::new(0);
        static SECOND_NOW: AtomicU32 = AtomicU32::new(0);
        static SECOND_PEAK: AtomicU32 = AtomicU32::new(0);
        for counter in [&FIRST_NOW, &FIRST_PEAK, &SECOND_NOW, &SECOND_PEAK] {
            counter.store(0, Ordering::SeqCst);
        }

        let items: Vec<u32> = (0..40).collect();
        let _ = pipeline(
            &items,
            5,
            2,
            &Cancel::new(),
            |_, _: &u32| -> Result<u32, ()> {
                let now = FIRST_NOW.fetch_add(1, Ordering::SeqCst) + 1;
                FIRST_PEAK.fetch_max(now, Ordering::SeqCst);
                std::thread::sleep(Duration::from_millis(2));
                FIRST_NOW.fetch_sub(1, Ordering::SeqCst);
                Ok(0)
            },
            |_, _, _: &u32| -> Result<u32, ()> {
                let now = SECOND_NOW.fetch_add(1, Ordering::SeqCst) + 1;
                SECOND_PEAK.fetch_max(now, Ordering::SeqCst);
                std::thread::sleep(Duration::from_millis(2));
                SECOND_NOW.fetch_sub(1, Ordering::SeqCst);
                Ok(0)
            },
        );

        assert!(
            FIRST_PEAK.load(Ordering::SeqCst) <= 5,
            "first stage unbounded"
        );
        assert!(
            SECOND_PEAK.load(Ordering::SeqCst) <= 2,
            "second stage unbounded"
        );
    }

    /// An item whose first stage failed never reaches the second, and its
    /// failure is where the caller looks for it.
    #[test]
    fn a_failed_first_stage_never_reaches_the_second() {
        let items: Vec<u32> = (0..6).collect();
        let (firsts, seconds) = pipeline(
            &items,
            1,
            1,
            &Cancel::new(),
            |index, item: &u32| -> Result<u32, String> {
                if index == 3 {
                    return Err("no narration".to_owned());
                }
                Ok(*item)
            },
            |index, _, value: &u32| -> Result<u32, String> {
                assert_ne!(index, 3, "the failed item was handed to stage two");
                Ok(*value)
            },
        );

        assert!(matches!(&firsts[3], Outcome::Done(Err(e)) if e == "no narration"));
        assert!(
            seconds[3].was_skipped(),
            "a scene with no narration has no segment"
        );
    }

    /// One failed narration must not cost a full render before the run is
    /// allowed to fail. Serial on both stages so the failure at index 0 is
    /// known before anything else could start.
    ///
    /// **Stage one is counted, and that is the point** (D-174). This test used
    /// to assert only `SECOND_RAN < 50`, which passed against the code that
    /// had no barrier at all: the producer ran all fifty, handed off
    /// forty-nine, and the consumers skipped every one of them because
    /// `first_failed` was already set — so stage two ran zero times either way
    /// and the assertion could not tell the two programs apart. D-116's trap,
    /// in a test written to catch exactly this. Stage one is where the money
    /// is (D-014): it is the one that calls the provider.
    #[test]
    fn a_first_stage_failure_stops_admitting_more_of_either_stage() {
        static FIRST_RAN: AtomicU32 = AtomicU32::new(0);
        static SECOND_RAN: AtomicU32 = AtomicU32::new(0);
        FIRST_RAN.store(0, Ordering::SeqCst);
        SECOND_RAN.store(0, Ordering::SeqCst);

        let items: Vec<u32> = (0..50).collect();
        let (firsts, _seconds) = pipeline(
            &items,
            1,
            1,
            &Cancel::new(),
            |index, item: &u32| -> Result<u32, String> {
                FIRST_RAN.fetch_add(1, Ordering::SeqCst);
                if index == 0 {
                    return Err("the voice service is gone".to_owned());
                }
                Ok(*item)
            },
            |_, _, value: &u32| -> Result<u32, String> {
                SECOND_RAN.fetch_add(1, Ordering::SeqCst);
                Ok(*value)
            },
        );

        assert!(matches!(&firsts[0], Outcome::Done(Err(_))));
        assert_eq!(
            FIRST_RAN.load(Ordering::SeqCst),
            1,
            "forty-nine more narrations were bought for a film nobody gets"
        );
        assert_eq!(
            SECOND_RAN.load(Ordering::SeqCst),
            0,
            "and nothing was encoded from them"
        );
    }

    /// The other half of the barrier, with several producers: **work already
    /// in flight is allowed to finish** (D-174).
    ///
    /// Four producers are held inside their first item together, so the failure
    /// at index 0 is decided with three others genuinely running. Those three
    /// must come back `Done(Ok(_))` — a barrier that discarded them would lose
    /// narration this run has already paid the provider for.
    ///
    /// **It deliberately asserts nothing about how many further items start**,
    /// and the first version of this test did. That bound is not something the
    /// design guarantees: `first_failed` is stored *after* index 0's closure
    /// returns, so a producer descheduled at that moment lets the other three
    /// churn through as many items as the scheduler allows. Under `cargo test
    /// --workspace` — where this runs beside two hundred others — it started
    /// **16 of 50** and failed. The "stops admitting" half is exact in
    /// `a_first_stage_failure_stops_admitting_more_of_either_stage`, which is
    /// serial and where the answer is 1; asserting it again here, loosely,
    /// bought nothing and cost a flake.
    #[test]
    fn work_already_in_flight_finishes_when_an_earlier_item_fails() {
        const PRODUCERS: usize = 4;
        let gate = std::sync::Barrier::new(PRODUCERS);

        let items: Vec<u32> = (0..50).collect();
        let (firsts, _) = pipeline(
            &items,
            PRODUCERS,
            2,
            &Cancel::new(),
            |index, item: &u32| -> Result<u32, String> {
                // Every producer is inside its first item together, so the
                // failure below is decided with three others in flight.
                if index < PRODUCERS {
                    gate.wait();
                }
                if index == 0 {
                    return Err("the voice service is gone".to_owned());
                }
                Ok(*item)
            },
            |_, _, value: &u32| -> Result<u32, String> { Ok(*value) },
        );

        assert!(matches!(&firsts[0], Outcome::Done(Err(_))));
        for (index, outcome) in firsts.iter().enumerate().take(PRODUCERS).skip(1) {
            assert!(
                matches!(outcome, Outcome::Done(Ok(_))),
                "item {index} was in flight when the failure landed and must \
                 have finished, not been abandoned"
            );
        }
    }

    /// The failure D-231 is about: a voice service that answered one line with
    /// silence. It must not stop the film — every other item is admitted and
    /// finishes both stages — and the line is asked for again only after all
    /// of them, and speaks.
    #[test]
    fn a_failure_worth_trying_later_does_not_stop_the_others() {
        let items: Vec<u32> = (0..20).collect();
        let tries = Mutex::new(Vec::new());
        let later = |e: &String| e.starts_with("silence");
        let (firsts, seconds) = pipeline_requeuing(
            &items,
            &(0..20).collect::<Vec<_>>(),
            1,
            &Elastic::fixed(1),
            &Cancel::new(),
            &Requeue {
                later: &later,
                rounds: 2,
                streak: 8,
                pause: Duration::ZERO,
                requeued: &|_, _| {},
            },
            |index, item: &u32| -> Result<u32, String> {
                let mut tries = tries.lock().unwrap();
                tries.push(index);
                if index == 3 && tries.iter().filter(|&&i| i == 3).count() == 1 {
                    return Err("silence for this line".to_owned());
                }
                Ok(*item)
            },
            |_, _, value: &u32| -> Result<u32, String> { Ok(value * 10) },
        );

        for (index, outcome) in firsts.iter().enumerate() {
            assert!(
                matches!(outcome, Outcome::Done(Ok(v)) if *v == items[index]),
                "item {index} was not spoken: {outcome:?}"
            );
        }
        for (index, outcome) in seconds.iter().enumerate() {
            assert!(
                matches!(outcome, Outcome::Done(Ok(v)) if *v == items[index] * 10),
                "item {index} has no segment: {outcome:?}"
            );
        }
        let tries = tries.into_inner().unwrap();
        assert_eq!(tries.len(), 21, "one more request, for the one line");
        assert_eq!(
            tries.last(),
            Some(&3),
            "asked again only after every other line: {tries:?}"
        );
    }

    /// A line that never speaks is tried its rounds and then reported as the
    /// failure it was — not as "not started", not as a success — while every
    /// other item still finishes.
    #[test]
    fn an_item_that_keeps_failing_is_its_failure_after_its_rounds() {
        static TRIES: AtomicU32 = AtomicU32::new(0);
        static SENT_BACK: AtomicU32 = AtomicU32::new(0);
        TRIES.store(0, Ordering::SeqCst);
        SENT_BACK.store(0, Ordering::SeqCst);
        let items: Vec<u32> = (0..10).collect();
        let later = |_: &String| true;
        let (firsts, seconds) = pipeline_requeuing(
            &items,
            &(0..10).collect::<Vec<_>>(),
            2,
            &Elastic::fixed(2),
            &Cancel::new(),
            &Requeue {
                later: &later,
                rounds: 2,
                streak: 8,
                pause: Duration::ZERO,
                requeued: &|index, _| {
                    assert_eq!(index, 6);
                    SENT_BACK.fetch_add(1, Ordering::SeqCst);
                },
            },
            |index, item: &u32| -> Result<u32, String> {
                if index == 6 {
                    TRIES.fetch_add(1, Ordering::SeqCst);
                    return Err("silence again".to_owned());
                }
                Ok(*item)
            },
            |_, _, value: &u32| -> Result<u32, String> { Ok(*value) },
        );

        assert_eq!(
            TRIES.load(Ordering::SeqCst),
            3,
            "the first try and two rounds"
        );
        // Said as sent back after the first two failures, and not the third:
        // nothing asks for it again after that one.
        assert_eq!(
            SENT_BACK.load(Ordering::SeqCst),
            2,
            "told only when really sent back"
        );
        assert!(matches!(&firsts[6], Outcome::Done(Err(e)) if e == "silence again"));
        assert!(seconds[6].was_skipped(), "no narration, no segment");
        let finished = seconds
            .iter()
            .enumerate()
            .filter(|(i, o)| *i != 6 && matches!(o, Outcome::Done(Ok(_))))
            .count();
        assert_eq!(finished, 9, "every other scene was rendered");
    }

    /// The breaker. A service that has gone away fails every line, and a run
    /// that let each one fail on its own would take as long to fail as to
    /// render. `streak` failures in a row with no success between them end
    /// admission, as any lasting failure does.
    #[test]
    fn a_streak_of_such_failures_stops_admission() {
        static TRIES: AtomicU32 = AtomicU32::new(0);
        TRIES.store(0, Ordering::SeqCst);
        let items: Vec<u32> = (0..50).collect();
        let later = |_: &String| true;
        let (firsts, _) = pipeline_requeuing(
            &items,
            &(0..50).collect::<Vec<_>>(),
            1,
            &Elastic::fixed(1),
            &Cancel::new(),
            &Requeue {
                later: &later,
                rounds: 2,
                streak: 4,
                pause: Duration::ZERO,
                requeued: &|_, _| {},
            },
            |_, _: &u32| -> Result<u32, String> {
                TRIES.fetch_add(1, Ordering::SeqCst);
                Err("could not be reached".to_owned())
            },
            |_, _, value: &u32| -> Result<u32, String> { Ok(*value) },
        );

        assert_eq!(TRIES.load(Ordering::SeqCst), 4, "stopped at the streak");
        let failed = firsts
            .iter()
            .filter(|o| matches!(o, Outcome::Done(Err(_))))
            .count();
        assert_eq!(failed, 4, "each line that was asked is its failure");
        assert!(
            firsts[4..]
                .iter()
                .all(|o| matches!(o, Outcome::NotAdmitted(NotStarted::EarlierFailure))),
            "the rest were never asked"
        );
    }

    /// A success resets the streak: a service that faltered on every other
    /// line is answering, and the run is not stopped for it.
    #[test]
    fn a_success_between_failures_resets_the_streak() {
        let items: Vec<u32> = (0..12).collect();
        let tries = Mutex::new(std::collections::HashMap::<usize, u32>::new());
        let later = |_: &String| true;
        let (firsts, _) = pipeline_requeuing(
            &items,
            &(0..12).collect::<Vec<_>>(),
            1,
            &Elastic::fixed(1),
            &Cancel::new(),
            &Requeue {
                later: &later,
                rounds: 1,
                streak: 2,
                pause: Duration::ZERO,
                requeued: &|_, _| {},
            },
            |index, item: &u32| -> Result<u32, String> {
                let mut tries = tries.lock().unwrap();
                let n = tries.entry(index).or_default();
                *n += 1;
                // Every odd line fails its first time and speaks its second.
                if index % 2 == 1 && *n == 1 {
                    return Err("silence".to_owned());
                }
                Ok(*item)
            },
            |_, _, value: &u32| -> Result<u32, String> { Ok(*value) },
        );
        assert!(
            firsts.iter().all(|o| matches!(o, Outcome::Done(Ok(_)))),
            "every line spoke in the end: {firsts:?}"
        );
    }

    /// A lasting failure is untouched by any of this: the first one ends
    /// admission, exactly as before D-231.
    #[test]
    fn a_lasting_failure_still_stops_admission_at_once() {
        static TRIES: AtomicU32 = AtomicU32::new(0);
        TRIES.store(0, Ordering::SeqCst);
        let items: Vec<u32> = (0..30).collect();
        let later = |e: &String| e.starts_with("silence");
        let (firsts, _) = pipeline_requeuing(
            &items,
            &(0..30).collect::<Vec<_>>(),
            1,
            &Elastic::fixed(1),
            &Cancel::new(),
            &Requeue {
                later: &later,
                rounds: 2,
                streak: 8,
                pause: Duration::ZERO,
                requeued: &|_, _| {},
            },
            |_, _: &u32| -> Result<u32, String> {
                TRIES.fetch_add(1, Ordering::SeqCst);
                Err("the voice is not one of this provider's".to_owned())
            },
            |_, _, value: &u32| -> Result<u32, String> { Ok(*value) },
        );
        assert_eq!(TRIES.load(Ordering::SeqCst), 1);
        assert!(matches!(&firsts[0], Outcome::Done(Err(_))));
        assert!(firsts[1..].iter().all(Outcome::was_skipped));
    }

    /// The pause before a line is asked again is the operator's to cut short:
    /// Stop during it ends the run at once, and the line is not reported as a
    /// failure-turned-success or lost — the caller sees a cancelled run.
    #[test]
    fn stop_interrupts_the_pause_before_a_retry() {
        let cancel = Cancel::new();
        let items: Vec<u32> = (0..3).collect();
        let later = |_: &String| true;
        let started = std::time::Instant::now();
        let (firsts, _) = std::thread::scope(|scope| {
            scope.spawn(|| {
                std::thread::sleep(Duration::from_millis(300));
                cancel.request();
            });
            pipeline_requeuing(
                &items,
                &[0, 1, 2],
                1,
                &Elastic::fixed(1),
                &cancel,
                &Requeue {
                    later: &later,
                    rounds: 2,
                    streak: 8,
                    pause: Duration::from_secs(60),
                    requeued: &|_, _| {},
                },
                |index, item: &u32| -> Result<u32, String> {
                    if index == 0 {
                        return Err("silence".to_owned());
                    }
                    Ok(*item)
                },
                |_, _, value: &u32| -> Result<u32, String> { Ok(*value) },
            )
        });
        assert!(
            started.elapsed() < Duration::from_secs(10),
            "Stop waited out the pause: {:?}",
            started.elapsed()
        );
        assert!(
            matches!(&firsts[0], Outcome::Done(Err(_))),
            "{:?}",
            firsts[0]
        );
    }

    /// D-045 in both stages, and — the reason this test exists at all — no
    /// deadlock: a consumer waiting on the queue has to be woken by the last
    /// producer leaving, whether it left because it ran out of work or because
    /// the run was cancelled.
    #[test]
    fn cancellation_stops_both_stages_without_hanging() {
        let cancel = Cancel::new();
        let items: Vec<u32> = (0..200).collect();

        let (firsts, seconds) = pipeline(
            &items,
            2,
            2,
            &cancel,
            |index, item: &u32| -> Result<u32, ()> {
                if index == 1 {
                    cancel.request();
                }
                std::thread::sleep(Duration::from_millis(1));
                Ok(*item)
            },
            |_, _, value: &u32| -> Result<u32, ()> { Ok(*value) },
        );

        assert_eq!(firsts.len(), items.len(), "every item is accounted for");
        assert_eq!(seconds.len(), items.len());
        assert!(
            firsts.iter().any(Outcome::was_skipped),
            "nothing was skipped"
        );
    }

    #[test]
    fn an_empty_pipeline_starts_no_workers() {
        let items: Vec<u32> = Vec::new();
        let (a, b) = pipeline(
            &items,
            4,
            4,
            &Cancel::new(),
            |_, _: &u32| -> Result<u32, ()> { unreachable!() },
            |_, _, _: &u32| -> Result<u32, ()> { unreachable!() },
        );
        assert!(a.is_empty() && b.is_empty());
    }

    /// Nonsense counts on either side are corrected, and more consumers than
    /// there is work must still terminate rather than wait forever.
    #[test]
    fn pipeline_job_counts_are_clamped_and_always_terminate() {
        let items: Vec<u32> = (0..3).collect();
        for (f, g) in [(0, 0), (1, 40), (40, 1), (40, 40)] {
            let (a, b) = pipeline(
                &items,
                f,
                g,
                &Cancel::new(),
                |_, item: &u32| -> Result<u32, ()> { Ok(*item) },
                |_, _, value: &u32| -> Result<u32, ()> { Ok(value * 2) },
            );
            let a: Vec<u32> = a
                .into_iter()
                .filter_map(Outcome::done)
                .map(Result::unwrap)
                .collect();
            let b: Vec<u32> = b
                .into_iter()
                .filter_map(Outcome::done)
                .map(Result::unwrap)
                .collect();
            assert_eq!(a, vec![0, 1, 2], "first stage, jobs = {f}/{g}");
            assert_eq!(b, vec![0, 2, 4], "second stage, jobs = {f}/{g}");
        }
    }

    /// A film of `n` items that arrive at once, drawn by `jobs`: the most
    /// that ran together, what every item came back as, and the counts the
    /// pool said it moved to.
    fn drawn(n: usize, jobs: &Elastic<'_>, each: Duration) -> (usize, usize) {
        let items: Vec<usize> = (0..n).collect();
        let order = items.clone();
        let (now, peak) = (AtomicUsize::new(0), AtomicUsize::new(0));
        let (_, seconds) = pipeline_requeuing(
            &items,
            &order,
            4,
            jobs,
            &Cancel::new(),
            &Requeue::never(),
            |_, item| Ok::<usize, ()>(*item),
            |index, item, first| {
                assert_eq!((index, *item), (*item, *first));
                let running = now.fetch_add(1, Ordering::SeqCst) + 1;
                peak.fetch_max(running, Ordering::SeqCst);
                std::thread::sleep(each);
                now.fetch_sub(1, Ordering::SeqCst);
                Ok::<usize, ()>(*item)
            },
        );
        let done = seconds
            .iter()
            .enumerate()
            .filter(|(i, o)| matches!(o, Outcome::Done(Ok(v)) if v == i))
            .count();
        (peak.load(Ordering::SeqCst), done)
    }

    /// D-243. A render that began with room for one takes more once there is
    /// room, never passes the most it may have, and loses nothing.
    #[test]
    fn workers_join_when_there_is_room_and_never_pass_the_most() {
        let said = Mutex::new(Vec::new());
        let jobs = Elastic {
            start: 1,
            most: 3,
            every: Duration::ZERO,
            room: &|_| Room::More,
            changed: &|n| said.lock().unwrap().push(n),
            first_done: &|| {},
        };
        let (peak, done) = drawn(40, &jobs, Duration::from_millis(20));
        assert_eq!(done, 40);
        assert_eq!(peak, 3, "the workers that fitted did not all run");
        assert_eq!(*said.lock().unwrap(), vec![2, 3]);
    }

    /// D-243. When memory runs short workers stop one at a time, the last
    /// one never does, and every item is still drawn.
    #[test]
    fn workers_leave_when_there_is_no_room_and_the_last_one_stays() {
        let asked = AtomicUsize::new(0);
        let said = Mutex::new(Vec::new());
        let jobs = Elastic {
            start: 2,
            most: 4,
            every: Duration::ZERO,
            room: &|_| {
                // Room for two more, and then for none of them.
                if asked.fetch_add(1, Ordering::SeqCst) < 2 {
                    Room::More
                } else {
                    Room::Fewer
                }
            },
            changed: &|n| said.lock().unwrap().push(n),
            first_done: &|| {},
        };
        let (_, done) = drawn(60, &jobs, Duration::from_millis(10));
        assert_eq!(done, 60, "an item was lost when a worker left");
        let said = said.into_inner().unwrap();
        assert_eq!(said.last(), Some(&1), "{said:?}");
        assert!(
            said.iter().all(|n| (1..=4).contains(n)),
            "a count nothing allows: {said:?}"
        );
    }

    /// D-243. A number the operator gave is a number: nothing asks for room.
    #[test]
    fn a_fixed_count_never_changes() {
        let jobs = Elastic {
            room: &|_| panic!("a fixed count asked for room"),
            ..Elastic::fixed(2)
        };
        let (peak, done) = drawn(20, &jobs, Duration::from_millis(5));
        assert_eq!((peak, done), (2, 20));
    }

    /// D-243. What stage one held is let go of while stage two still has the
    /// film to draw, and once.
    #[test]
    fn stage_one_is_let_go_of_before_stage_two_is_finished() {
        let calls = AtomicUsize::new(0);
        let drawn_by_then = AtomicUsize::new(usize::MAX);
        let drawn = AtomicUsize::new(0);
        let items: Vec<usize> = (0..12).collect();
        let jobs = Elastic {
            first_done: &|| {
                calls.fetch_add(1, Ordering::SeqCst);
                drawn_by_then.store(drawn.load(Ordering::SeqCst), Ordering::SeqCst);
            },
            ..Elastic::fixed(1)
        };
        let _ = pipeline_requeuing(
            &items,
            &items,
            3,
            &jobs,
            &Cancel::new(),
            &Requeue::never(),
            |_, item| Ok::<usize, ()>(*item),
            |_, _, _| {
                std::thread::sleep(Duration::from_millis(20));
                drawn.fetch_add(1, Ordering::SeqCst);
                Ok::<(), ()>(())
            },
        );
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert!(drawn_by_then.load(Ordering::SeqCst) < 12);
    }

    /// Whether `work` panicked, asked with a deadline: a run that never ends
    /// has to fail its test, not hold it.
    fn panics_in_time(work: impl FnOnce() + Send + 'static) -> bool {
        let (done, told) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let work = std::panic::AssertUnwindSafe(work);
            let _ = done.send(std::panic::catch_unwind(work).is_err());
        });
        told.recv_timeout(Duration::from_secs(20))
            .expect("the run never ended")
    }

    /// D-253. A panic in either stage comes out of the pool, soon, with nothing
    /// new begun. One in stage one used to leave every stage-two worker waiting
    /// for an item that could not come, and the render with them for good.
    #[test]
    fn a_panic_ends_the_run_and_does_not_hang_it() {
        for in_stage_one in [true, false] {
            let begun = std::sync::Arc::new(AtomicU32::new(0));
            let count = std::sync::Arc::clone(&begun);
            assert!(panics_in_time(move || {
                let items: Vec<u32> = (0..200).collect();
                // Room for more is never found, so of six workers one runs: if
                // it is the one that panics, nobody is left to empty the queue.
                let crew = Elastic {
                    most: 6,
                    ..Elastic::fixed(1)
                };
                let order: Vec<usize> = (0..items.len()).collect();
                let _ = pipeline_requeuing(
                    &items,
                    &order,
                    2,
                    &crew,
                    &Cancel::new(),
                    &Requeue::never(),
                    |index, item| {
                        count.fetch_add(1, Ordering::SeqCst);
                        assert!(!(in_stage_one && index == 3), "a bug in stage one");
                        std::thread::sleep(Duration::from_millis(2));
                        Ok::<_, ()>(*item)
                    },
                    |index, _, value| {
                        assert!(in_stage_one || index != 3, "a bug in stage two");
                        Ok::<_, ()>(*value)
                    },
                );
            }));
            let begun = begun.load(Ordering::SeqCst);
            assert!(begun < 200, "every item was begun after the panic");
        }
    }
}
