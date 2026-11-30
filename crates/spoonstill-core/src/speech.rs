//! Where a narration is speaking and where it pauses (D-214). Pure. No I/O.
//!
//! A subtitle that changes while a word is still being said reads as a fault,
//! and one that changes in the breath after a sentence reads as nothing at all.
//! [`crate::captions`] used to have no way to tell the two apart: it shared a
//! scene's time out by character count, because *"a supplied recording has no
//! word timing at all"*. It has this instead. A voice pauses at a full stop and
//! at a comma whoever is speaking, and a pause is audible in the samples.
//!
//! # What this module is given, and why not samples
//!
//! One loudness figure per [`WINDOW_SECONDS`] of the narration, in dBFS. The
//! samples themselves live in a file, and a file is `spoonstill-media`'s
//! business (D-010) — it reads the normalized artifact and hands this module a
//! few hundred numbers a scene. Nothing here opens anything.
//!
//! # Why a relative threshold
//!
//! Every narration is levelled to one loudness before it gets here (D-021), so
//! an absolute floor would nearly do. It is still measured against the speech
//! itself — its louder windows, less a margin — because the quiet between two
//! words is a property of *that* voice in *that* room: a phone recording has a
//! noise floor a synthetic voice does not.

/// Length of one analysis window, in seconds.
///
/// Ten milliseconds resolves a pause to well under a frame at 30 fps, and is
/// the window the author's other renderer reads the same kind of narration
/// with.
pub const WINDOW_SECONDS: f64 = 0.010;

/// Shortest quiet stretch that counts as a pause between two spoken parts.
///
/// Long enough to leave out the stop inside a word, short enough to keep the
/// breath at a comma. **Measured on the author's 280 narrations**, 22.8
/// minutes of one synthetic voice: 658 pauses, against 597 marks of
/// punctuation with words after them (289 sentence ends, 308 commas and the
/// like). They fall in two groups — 362 shorter than 0.2 s and 287 of 0.3 s
/// or more — which is a comma and a full stop.
pub const MIN_PAUSE_SECONDS: f64 = 0.080;

/// How far below the speech a window must fall to be quiet, in dB.
const BELOW_SPEECH_DB: f32 = 22.0;

/// The threshold is never placed outside this range, in dBFS.
///
/// The lower bound keeps a very quiet take's room tone from counting as
/// speech; the upper one keeps a loud take's breaths from counting as pauses.
const THRESHOLD_RANGE_DB: (f32, f32) = (-55.0, -30.0);

/// A window quieter than this is digital silence, and says nothing about how
/// loud the speech is.
const SILENCE_DB: f32 = -60.0;

/// One quiet stretch between two spoken parts, in seconds from the start of
/// the narration.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Pause {
    /// When the voice stops.
    pub start: f64,
    /// When it starts again.
    pub end: f64,
}

impl Pause {
    /// How long the voice is quiet.
    #[must_use]
    pub fn seconds(&self) -> f64 {
        (self.end - self.start).max(0.0)
    }

    /// The middle of the quiet.
    #[must_use]
    pub fn middle(&self) -> f64 {
        (self.start + self.end) / 2.0
    }
}

/// One narration, as the stretches it speaks in.
#[derive(Debug, Clone, PartialEq)]
pub struct Speech {
    /// When the first word starts — the end of whatever silence leads in.
    pub onset: f64,
    /// When the last word ends.
    pub offset: f64,
    /// Every pause strictly between the two, in order.
    pub pauses: Vec<Pause>,
}

impl Speech {
    /// Read the speech out of one loudness figure per [`WINDOW_SECONDS`].
    ///
    /// `None` when nothing in it is speech: an empty track, or one that is
    /// silent throughout. That is an answer rather than an error — a silent
    /// scene is legitimate (D-020), and the caller times its caption the way
    /// it always did.
    #[must_use]
    pub fn find(levels: &[f32]) -> Option<Speech> {
        let mut loud: Vec<f32> = levels
            .iter()
            .copied()
            .filter(|level| level.is_finite() && *level > SILENCE_DB)
            .collect();
        if loud.is_empty() {
            return None;
        }
        loud.sort_by(f32::total_cmp);
        // The ninth decile, not the peak: one plosive should not set the level
        // the whole line is judged against.
        let speech = loud[(loud.len() * 9 / 10).min(loud.len() - 1)];
        let threshold =
            (speech - BELOW_SPEECH_DB).clamp(THRESHOLD_RANGE_DB.0, THRESHOLD_RANGE_DB.1);
        // A window that is not a number is not speech either.
        let quiet = |index: usize| levels[index].is_nan() || levels[index] < threshold;

        let first = (0..levels.len()).find(|&index| !quiet(index))?;
        let last = (0..levels.len()).rfind(|&index| !quiet(index))?;

        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let shortest = (MIN_PAUSE_SECONDS / WINDOW_SECONDS).round() as usize;
        let mut pauses = Vec::new();
        let mut index = first;
        while index <= last {
            if quiet(index) {
                let from = index;
                while index <= last && quiet(index) {
                    index += 1;
                }
                // `first` and `last` are both speech, so every run found here
                // has speech on both sides: the silence that leads a recording
                // in, and the one that trails it, are never pauses.
                if index - from >= shortest {
                    pauses.push(Pause {
                        start: at(from),
                        end: at(index),
                    });
                }
            } else {
                index += 1;
            }
        }

        Some(Speech {
            onset: at(first),
            offset: at(last + 1),
            pauses,
        })
    }

    /// Seconds of actual speaking: onset to offset, less every pause.
    #[must_use]
    pub fn voiced(&self) -> f64 {
        let paused: f64 = self.pauses.iter().map(Pause::seconds).sum();
        (self.offset - self.onset - paused).max(0.0)
    }

    /// When this share of the speaking has been done, on the narration's own
    /// clock.
    ///
    /// Speech is taken to run at an even pace **while it is running**, which
    /// is the same assumption proportional timing makes — less the part that
    /// made it wrong. A half-second breath after a sentence is half a second
    /// in which no character is spoken, and sharing it out between the
    /// characters is what put a boundary a third of a second early.
    #[must_use]
    pub fn when_spoken(&self, share: f64) -> f64 {
        let wanted = self.voiced() * share.clamp(0.0, 1.0);
        let mut clock = self.onset;
        let mut spoken = 0.0;
        for pause in &self.pauses {
            let stretch = pause.start - clock;
            // The tolerance is for a share that lands exactly on a pause's
            // first edge: without it, rounding decides which side it falls.
            if spoken + stretch + 1e-9 >= wanted {
                return clock + (wanted - spoken);
            }
            spoken += stretch;
            clock = pause.end;
        }
        (clock + (wanted - spoken)).min(self.offset)
    }
}

/// The time a window starts, in seconds.
fn at(window: usize) -> f64 {
    #[allow(clippy::cast_precision_loss)]
    let window = window as f64;
    window * WINDOW_SECONDS
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Build a level track from `(seconds, dBFS)` stretches.
    fn track(parts: &[(f64, f32)]) -> Vec<f32> {
        let mut levels = Vec::new();
        for (seconds, level) in parts {
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            let windows = (seconds / WINDOW_SECONDS).round() as usize;
            levels.extend(std::iter::repeat_n(*level, windows));
        }
        levels
    }

    const SPEAKING: f32 = -16.0;
    const QUIET: f32 = -70.0;

    fn close(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-9
    }

    #[test]
    fn a_pause_between_two_spoken_parts_is_found_where_it_is() {
        let speech = Speech::find(&track(&[(1.0, SPEAKING), (0.3, QUIET), (0.5, SPEAKING)]))
            .expect("there is speech");
        assert_eq!(speech.pauses.len(), 1, "{speech:?}");
        assert!(close(speech.pauses[0].start, 1.0), "{speech:?}");
        assert!(close(speech.pauses[0].end, 1.3), "{speech:?}");
        assert!(close(speech.onset, 0.0) && close(speech.offset, 1.8));
    }

    /// The stop inside a word is quiet too, and it is not a pause. The test
    /// straddles the boundary on purpose: 70 ms is refused and 80 ms is taken,
    /// so a change to the constant that nobody meant fails here.
    #[test]
    fn a_stop_inside_a_word_is_not_a_pause() {
        let short = Speech::find(&track(&[(0.5, SPEAKING), (0.07, QUIET), (0.5, SPEAKING)]))
            .expect("there is speech");
        assert!(short.pauses.is_empty(), "{short:?}");

        let long = Speech::find(&track(&[(0.5, SPEAKING), (0.08, QUIET), (0.5, SPEAKING)]))
            .expect("there is speech");
        assert_eq!(long.pauses.len(), 1, "{long:?}");
    }

    /// A recording's own lead-in and tail are the operator's (D-021), and
    /// neither is a pause *between* anything.
    #[test]
    fn the_silence_at_either_end_is_not_a_pause() {
        let speech = Speech::find(&track(&[
            (0.24, QUIET),
            (1.0, SPEAKING),
            (0.4, QUIET),
            (1.0, SPEAKING),
            (0.36, QUIET),
        ]))
        .expect("there is speech");
        assert_eq!(speech.pauses.len(), 1, "{speech:?}");
        assert!(close(speech.onset, 0.24), "{speech:?}");
        assert!(close(speech.offset, 2.64), "{speech:?}");
        assert!(close(speech.voiced(), 2.0), "{speech:?}");
    }

    #[test]
    fn a_track_with_no_speech_in_it_has_no_answer() {
        assert_eq!(Speech::find(&[]), None);
        assert_eq!(Speech::find(&track(&[(4.0, QUIET)])), None);
        assert_eq!(Speech::find(&[f32::NAN, f32::NEG_INFINITY]), None);
    }

    /// Quiet is judged against the speech, so the room a phone recorded in
    /// does not hide the pauses and does not invent any.
    #[test]
    fn room_tone_under_a_recording_still_reads_as_a_pause() {
        let speech = Speech::find(&track(&[(1.0, -14.0), (0.3, -42.0), (1.0, -14.0)]))
            .expect("there is speech");
        assert_eq!(speech.pauses.len(), 1, "{speech:?}");

        // A breath only 10 dB under the voice is still the voice.
        let breath = Speech::find(&track(&[(1.0, -14.0), (0.3, -24.0), (1.0, -14.0)]))
            .expect("there is speech");
        assert!(breath.pauses.is_empty(), "{breath:?}");
    }

    /// The whole reason this exists: half the words are said by the time half
    /// the *speaking* is done, not half the clock.
    #[test]
    fn the_share_spoken_skips_the_pauses() {
        let speech = Speech::find(&track(&[
            (0.2, QUIET),
            (1.0, SPEAKING),
            (0.5, QUIET),
            (1.0, SPEAKING),
            (0.3, QUIET),
        ]))
        .expect("there is speech");
        assert!(close(speech.when_spoken(0.0), 0.2));
        assert!(close(speech.when_spoken(0.25), 0.7));
        // Exactly half lands on the pause's first edge, not somewhere in it.
        assert!(close(speech.when_spoken(0.5), 1.2));
        assert!(close(speech.when_spoken(0.75), 2.2));
        assert!(close(speech.when_spoken(1.0), 2.7));
        // Out of range is clamped, never extrapolated past the last word.
        assert!(close(speech.when_spoken(7.0), 2.7));
        assert!(close(speech.when_spoken(-1.0), 0.2));
    }
}
