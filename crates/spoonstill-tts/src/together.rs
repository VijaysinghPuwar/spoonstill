//! Several lines in one request, cut apart afterwards (D-241).
//!
//! What stops Microsoft's voice service answering a machine is how many
//! requests it has had, not how fast they came (D-199): a film is cut off
//! after 335 to 400 lines at any pace. One request holds a page of text, and a
//! narration line is a sentence or two, so neighbours can share one.
//!
//! The service says where each sentence starts, and leaves a breath before it.
//! A take is cut there, on whole MP3 frames, with nothing encoded again.
//! Measured on twelve of the author's lines: the four also spoken alone had the
//! same length and loudness to two figures, and every piece decoded to the
//! samples of the whole.
//!
//! Nothing here is trusted that can be checked. If the sentences are not the
//! lines, or the sound does not stop where a line starts, there is no cut, and
//! the lines are asked for one at a time as they always were.

use std::ops::Range;

/// One frame of what the service sends: MPEG-2 Layer III, 48 kbit/s, 24 kHz.
const FRAME_BYTES: usize = 144;
/// How long one is.
const FRAME_SECONDS: f64 = 0.024;
/// And in samples.
const FRAME_SAMPLES: usize = 576;
/// The loudest sample of a frame nobody hears: -55 dB. Between lines, five
/// voices in three languages sent either nothing at all or room noise that
/// never passed -76; the quiet of speech itself starts well above this.
const QUIET: u16 = 58;
/// How far before a sentence's stated start its silence is looked for. The
/// breath before one measured 0.30 to 0.45 s.
const LOOK_BACK: usize = 12;
/// Quiet frames a piece begins with. An MP3 frame may keep up to 255 bytes of
/// itself in the frames before it, so the first two of a piece may not decode.
const LEAD: usize = 2;
/// The least sound a line can be: under this the cut is wrong, not the line.
const LEAST_SOUND: usize = 4;

/// Which frames of a take are silence, from the take decoded to 16-bit mono at
/// its own 24 kHz.
pub fn quiet(samples: &[u8]) -> Vec<bool> {
    samples
        .chunks_exact(FRAME_SAMPLES * 2)
        .map(|frame| {
            frame
                .chunks_exact(2)
                .all(|s| i16::from_le_bytes([s[0], s[1]]).unsigned_abs() <= QUIET)
        })
        .collect()
}

/// The bytes of `take` that are each of `lines`, or why it cannot be cut.
pub fn cut(
    take: &[u8],
    quiet: &[bool],
    lines: &[&str],
    account: &str,
) -> Result<Vec<Range<usize>>, &'static str> {
    let ours = |frame: &[u8]| matches!(frame, [0xFF, 0xF3, third, ..] if third & 0xFE == 0x64);
    if take.is_empty()
        || !take.len().is_multiple_of(FRAME_BYTES)
        || !take.chunks_exact(FRAME_BYTES).all(ours)
    {
        return Err("it is not in the format the service sends");
    }
    let frames = take.len() / FRAME_BYTES;

    let mut cuts = vec![0];
    for start in starts(lines, account)?.into_iter().skip(1) {
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let said = (start.max(0.0) / FRAME_SECONDS) as usize;
        let cut = (said.saturating_sub(LOOK_BACK)..=said)
            .rev()
            .find(|&at| {
                quiet
                    .get(at..at + LEAD)
                    .is_some_and(|lead| lead.iter().all(|quiet| *quiet))
            })
            .ok_or("there is no silence between two lines")?;
        cuts.push(cut);
    }
    cuts.push(frames);
    cuts.windows(2)
        .map(|edge| {
            let sound = quiet
                .get(edge[0]..edge[1].min(quiet.len()))
                .map_or(0, |piece| piece.iter().filter(|quiet| !**quiet).count());
            (sound >= LEAST_SOUND)
                .then(|| edge[0] * FRAME_BYTES..edge[1] * FRAME_BYTES)
                .ok_or("one of the lines is not in it")
        })
        .collect()
}

/// When each line starts, in seconds, from the sentences the service timed.
///
/// Sentences are matched to lines by their letters and digits alone. A line
/// has to end where a sentence does, and every sentence has to be used.
fn starts(lines: &[&str], account: &str) -> Result<Vec<f64>, &'static str> {
    const APART: &str = "the service's sentences are not the lines";
    let mut sentences = sentences(account).into_iter().peekable();
    let mut starts = Vec::with_capacity(lines.len());
    for line in lines {
        let wanted = letters(line);
        let mut said = String::new();
        while said.len() < wanted.len() {
            let (start, words) = sentences.next().ok_or(APART)?;
            if said.is_empty() {
                starts.push(start);
            }
            said.push_str(&letters(&words));
        }
        if said != wanted || said.is_empty() {
            return Err(APART);
        }
        // Marks with nothing to say belong to the line before them.
        while sentences
            .peek()
            .is_some_and(|(_, words)| letters(words).is_empty())
        {
            sentences.next();
        }
    }
    if sentences.next().is_some() || starts.len() != lines.len() {
        return Err(APART);
    }
    Ok(starts)
}

fn letters(text: &str) -> String {
    text.chars().filter(|c| c.is_alphanumeric()).collect()
}

/// Every sentence in an account: when it starts, and its words.
fn sentences(account: &str) -> Vec<(f64, String)> {
    let mut found: Vec<(f64, String)> = Vec::new();
    let mut inside = false;
    for line in account.lines() {
        if let Some(start) = line
            .split_once(" --> ")
            .and_then(|(start, _)| crate::edge::clock_seconds(start.trim()))
        {
            found.push((start, String::new()));
            inside = true;
        } else if line.trim().is_empty() {
            inside = false;
        } else if inside && let Some((_, words)) = found.last_mut() {
            words.push_str(line);
            words.push(' ');
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A take of `(sound, silence)` frames, each sound led by `LEAD_IN` quiet
    /// frames after its stated start, as the service does: the bytes, which
    /// frames are quiet, and the starts.
    fn take(parts: &[(usize, usize)]) -> (Vec<u8>, Vec<bool>, Vec<f64>) {
        const LEAD_IN: usize = 4;
        let (mut quiet, mut starts) = (Vec::new(), Vec::new());
        for &(sound, silence) in parts {
            #[allow(clippy::cast_precision_loss)]
            starts.push(quiet.len() as f64 * FRAME_SECONDS + 0.001);
            quiet.extend(std::iter::repeat_n(true, LEAD_IN));
            quiet.extend(std::iter::repeat_n(false, sound));
            quiet.extend(std::iter::repeat_n(true, silence));
        }
        let mut frame = [0u8; FRAME_BYTES];
        frame[..4].copy_from_slice(&[0xFF, 0xF3, 0x64, 0xC4]);
        (frame.repeat(quiet.len()), quiet, starts)
    }

    fn account(starts: &[f64], words: &[&str]) -> String {
        use std::fmt::Write as _;
        let mut text = String::new();
        for (n, (start, words)) in starts.iter().zip(words).enumerate() {
            let _ = write!(
                text,
                "{}\n00:00:{start:06.3} --> 00:00:{:06.3}\n{words}\n\n",
                n + 1,
                start + 1.0
            );
        }
        text.replace('.', ",").replace(",\n", ".\n")
    }

    #[test]
    fn a_take_is_cut_where_each_line_starts() {
        let (bytes, quiet, starts) = take(&[(50, 14), (30, 14), (40, 20)]);
        // The second line is two sentences: the cut is before the first.
        let account = account(&starts, &["Run.", "He \"stops\".", "Then, he waits."]);
        let pieces = cut(
            &bytes,
            &quiet,
            &["Run.", "He “stops”. Then he waits."],
            &account,
        )
        .expect("the silence is there");
        assert_eq!(pieces, [0..68 * FRAME_BYTES, 68 * FRAME_BYTES..bytes.len()]);
        // Nothing lost and nothing twice.
        assert_eq!(
            pieces.iter().map(ExactSizeIterator::len).sum::<usize>(),
            bytes.len()
        );
    }

    #[test]
    fn a_start_told_a_little_late_is_cut_in_the_silence_before_it() {
        let (bytes, quiet, mut starts) = take(&[(50, 14), (30, 14)]);
        // Six frames late is two frames into the words.
        starts[1] += 6.0 * FRAME_SECONDS;
        let account = account(&starts, &["One.", "Two."]);
        let pieces = cut(&bytes, &quiet, &["One.", "Two."], &account).expect("silence is near");
        assert_eq!(pieces[1].start, 70 * FRAME_BYTES);
    }

    #[test]
    fn what_cannot_be_cut_cleanly_is_not_cut() {
        let words = ["One.", "Two."];
        let (bytes, quiet, starts) = take(&[(50, 14), (30, 14)]);
        let told = account(&starts, &words);
        let why =
            |bytes: &[u8], lines: &[&str], told: &str| cut(bytes, &quiet, lines, told).unwrap_err();

        // Words run on where the second line is said to start.
        let mut mid = starts.clone();
        mid[1] = 30.0 * FRAME_SECONDS;
        assert!(why(&bytes, &words, &account(&mid, &words)).contains("silence"));
        // A line the service did not say, said otherwise, or ran into the next.
        assert!(why(&bytes, &["One.", "Two.", "Three."], &told).contains("sentences"));
        assert!(why(&bytes, &["One.", "Too."], &told).contains("sentences"));
        assert!(why(&bytes, &["On", "e. Two."], &told).contains("sentences"));
        assert!(why(&bytes, &["One."], &told).contains("sentences"));
        assert!(why(&bytes, &words, "").contains("sentences"));
        // Cut off after the first line's silence, with the second timed.
        assert!(cut(&bytes[..66 * FRAME_BYTES], &quiet[..66], &words, &told).is_err());
        // Not the service's format, or not all of its last frame.
        assert!(why(&bytes[1..], &words, &told).contains("format"));
        let mut other = bytes.clone();
        other[FRAME_BYTES + 2] = 0x94;
        assert!(why(&other, &words, &told).contains("format"));
        assert!(cut(&[], &[], &words, &told).is_err());
    }

    #[test]
    fn room_noise_is_quiet_and_a_voice_is_not() {
        // -80 dB, as Ava's breaths are, and the start of a word at -40.
        let frame = |peak: i16| [0, peak, -peak].map(i16::to_le_bytes).concat().repeat(192);
        let samples = [frame(0), frame(3), frame(58), frame(59), frame(328)].concat();
        assert_eq!(quiet(&samples), [true, true, true, false, false]);
    }

    #[test]
    fn a_hindi_line_is_matched_by_its_letters() {
        let (bytes, quiet, starts) = take(&[(50, 14), (30, 14)]);
        let lines = ["वह रुक गया।", "फिर उसने देखा।"];
        assert_eq!(
            cut(&bytes, &quiet, &lines, &account(&starts, &lines)).map(|p| p.len()),
            Ok(2)
        );
    }
}
