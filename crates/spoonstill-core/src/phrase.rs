//! Where a line of narration can be parted, and how well (D-248).
//!
//! A caption is read a piece at a time, so each piece has to be something a
//! reader can take in at once: *"three times a day"*, not *"three times a"*
//! and then *"day"*. The cutters used to know this as a list of words a piece
//! must not *end* on. That catches *"the"* and *"of"*, and says nothing about
//! a number and what it counts, a first name and a surname, *"months"* and
//! *"later"*, or *"has"* and *"been waiting"* — and it can only say no. Asked
//! where else to break, it had no opinion, so the break went wherever the
//! width ran out.
//!
//! This gives every place a line can be broken a **cost**, from nothing at a
//! full stop to several times an ordinary break between an article and its
//! noun, and leaves the choosing to whoever has the width and the clock. One
//! scale serves the cue a line is cut into, the words a cue shows at once and
//! the two lines it is drawn on, so the three never disagree about what a
//! phrase is.
//!
//! **Lists of words, not a grammar.** The lists are the closed classes —
//! articles, prepositions, auxiliaries, pronouns, the irregular verbs — which
//! are short and do not grow, and a few endings (*-ly*, *-ous*, *-ed*) that
//! nearly always mean one thing. A word on none of them is taken for a noun or
//! an adjective, and what follows an article is held together up to the verb.
//! Hindi has its own words ([`crate::hindi`]); any other language is parted at
//! its punctuation and otherwise evenly.
//!
//! **Measured** against a parser that knows none of these lists (spaCy's, on
//! narration none of them were written from): see D-248.

use std::ops::Range;

use crate::captions::closes_a_sentence;
use crate::chapter::{ends_clause, parts_after};
use crate::hindi;

/// A line of script and the places it can be broken: at every space, and after
/// a dash that holds two words together.
///
/// *"She stopped—and then the lamp went out."* is written with no space at the
/// one place a reader would pause. Cut at spaces alone, *"stopped—and"* is one
/// word, and it takes the *"and"* back to the line before.
#[derive(Debug, Clone, PartialEq)]
pub struct Script {
    /// The text, every run of whitespace a single space, and one between two
    /// sentences typed without any.
    text: String,
    /// Where each word is in it.
    words: Vec<Range<usize>>,
    /// Which of the text's whitespace-separated words each is part of.
    tokens: Vec<usize>,
    /// What it costs to part the line after each word ([`cost`]).
    costs: Vec<f64>,
}

impl Script {
    /// Read a line. Whitespace of any kind is a space and none at the ends: a
    /// script is a text file somebody typed, and where its lines happen to
    /// wrap is not where a caption should.
    #[must_use]
    pub fn new(text: &str) -> Script {
        Script::within(text, false)
    }

    /// Read a line that may begin inside a quotation somebody opened before it,
    /// where the first straight mark closes one.
    #[must_use]
    pub fn within(text: &str, quotation: bool) -> Script {
        let mut script = Script {
            text: String::with_capacity(text.len()),
            words: Vec::new(),
            tokens: Vec::new(),
            costs: Vec::new(),
        };
        // Whether a straight quotation mark is open: the next one closes it.
        let mut quoting = quotation;
        for (index, token) in text.split_whitespace().enumerate() {
            for (at, part) in parts(token, &mut quoting).into_iter().enumerate() {
                if (at == 0 && index > 0) || part.lacks_a_space {
                    script.text.push(' ');
                }
                let from = script.text.len();
                script.text.push_str(part.text);
                script.words.push(from..script.text.len());
                script.tokens.push(index);
            }
        }
        let words = script.words();
        let costs = (0..words.len()).map(|at| cost(&words, at)).collect();
        script.costs = costs;
        script
    }

    /// How many words there are.
    #[must_use]
    pub fn len(&self) -> usize {
        self.words.len()
    }

    /// Whether there is nothing to say.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.words.is_empty()
    }

    /// The whole line.
    #[must_use]
    pub fn text(&self) -> &str {
        &self.text
    }

    /// One word, its marks and all.
    #[must_use]
    pub fn word(&self, at: usize) -> &str {
        &self.text[self.words[at].clone()]
    }

    /// Where a word ends in the line, in bytes.
    pub(crate) fn ends(&self, at: usize) -> usize {
        self.words[at].end
    }

    /// Every word, in order.
    #[must_use]
    pub fn words(&self) -> Vec<&str> {
        (0..self.len()).map(|at| self.word(at)).collect()
    }

    /// The words of a range, and what is between them.
    #[must_use]
    pub fn said(&self, range: Range<usize>) -> &str {
        if range.is_empty() {
            return "";
        }
        &self.text[self.words[range.start].start..self.words[range.end - 1].end]
    }

    /// Whether a word follows the one before it with no space between them.
    #[must_use]
    pub fn is_joined(&self, at: usize) -> bool {
        at > 0 && self.words[at].start == self.words[at - 1].end
    }

    /// Which of the text's whitespace-separated words this is part of.
    #[must_use]
    pub fn token(&self, at: usize) -> usize {
        self.tokens[at]
    }

    /// How many whitespace-separated words the text has.
    #[must_use]
    pub fn tokens(&self) -> usize {
        self.tokens.last().map_or(0, |last| last + 1)
    }

    /// What it costs to part the line after each word ([`cost`]). The last is
    /// free: the line ends there.
    #[must_use]
    pub fn costs(&self) -> &[f64] {
        &self.costs
    }

    /// Cut the line into cues: the cheapest way to say all of it in pieces
    /// that fit `room`.
    ///
    /// Every cue costs [`CUE`], so there are as few as read well. On top of
    /// that a cut costs what it parts ([`cost`]) — less where the voice stopped
    /// — and a cue pays for being hard to read: for ending one sentence and
    /// beginning another, for being a stub, for being up too short a time.
    ///
    /// The choice is made over the whole line at once rather than a cue at a
    /// time. Filling each cue to the brim is what leaves the last with the one
    /// word there was no room for.
    #[must_use]
    pub fn cut(&self, room: &Room<'_>, said: &Said<'_>) -> Vec<Range<usize>> {
        let count = self.len();
        let runs = Runs::new(self);
        let mut best = vec![f64::INFINITY; count + 1];
        let mut from = vec![0usize; count + 1];
        best[0] = 0.0;
        for end in 1..=count {
            // A pause one word after a mark is the mark's, heard a word late:
            // *"it was over, he | said"*.
            let late = end > 1 && self.costs[end - 2] <= MARK;
            let pause = said.pauses.get(end - 1).copied().filter(|_| !late);
            let parted = if end == count {
                0.0
            } else {
                eased(self.costs[end - 1], pause)
            };
            for start in (0..end).rev() {
                if (room.voices).is_some_and(|voices| voices[start] != voices[end - 1]) {
                    break;
                }
                let (length, up) = (
                    runs.length(start..end),
                    said.gone[end - 1] - said.begins[start],
                );
                let total = best[start] + parted + self.cue(start..end, length, up, room, &runs);
                if total < best[end] {
                    best[end] = total;
                    from[end] = start;
                }
                // Any longer is only worse — unless it is not yet up for the
                // time it must be, or what comes before it could not be.
                let over = end - start > room.words.saturating_add(1)
                    || length > room.chars.saturating_add(room.over);
                if over && (!room.strict || (up >= room.least && best[start] < NEVER)) {
                    break;
                }
            }
        }
        let mut cues = Vec::new();
        let mut end = count;
        while end > 0 {
            cues.push(from[end]..end);
            end = from[end];
        }
        cues.reverse();
        cues
    }

    /// What a cue of these words costs, whatever is either side of it.
    #[allow(clippy::cast_precision_loss)]
    fn cue(
        &self,
        words: Range<usize>,
        length: usize,
        up: f64,
        room: &Room<'_>,
        runs: &Runs,
    ) -> f64 {
        let (start, end) = (words.start, words.end);
        let closes = |at: usize| at == 0 || at == self.len() || self.costs[at - 1] == STOP;
        let whole = closes(start) && closes(end);
        let filled = length as f64 / room.chars as f64;
        let mut cost = CUE;

        // Longer than the look shows. A word more, or a few letters, is worth
        // it to end where the sentence does or to keep a phrase whole; past
        // that it is only for a line said too fast to be cut any smaller, and
        // then the longer cues are alike.
        let more = (end - start).saturating_sub(room.words);
        let over = length.saturating_sub(room.chars);
        if end - start > 1 && (more > 0 || over > 0) {
            let at_a_mark = closes(end) || self.costs[end - 1] <= MARK;
            cost += if more <= 1 && over <= room.over {
                if at_a_mark { LITTLE_OVER } else { ONE_MORE }
            } else {
                TOO_LONG * filled.max((end - start) as f64 / room.words as f64).powi(2)
            };
        }
        if let Some((lines, widths)) = room.lines
            && end - start > 1
        {
            let across = widths.of(words.clone()) / lines as f64;
            cost += self
                .set(words, lines, widths)
                .map_or(TOO_LONG * across.max(1.0).powi(2), |set| set.cost);
        }

        // Two sentences share a cue only whole, and the short one leads.
        let (stops, place) = runs.stops(start..end);
        if stops > 0.0 {
            cost += if whole {
                stops * TWO_SENTENCES + TRAILING * place / length.max(1) as f64
            } else {
                stops * TWO_HALVES
            };
        }
        cost += runs.marks(start..end)
            * if room.voices.is_some() {
                ACROSS_A_CLAUSE
            } else {
                (ACROSS_A_MARK / room.chars as f64).min(CUE / 2.0)
            };

        // The pieces of one sentence are best alike, and none a stub.
        if !whole {
            cost += UNEVEN * (1.0 - filled).max(0.0).powi(2);
            let stub = if closes(end) { ORPHAN } else { STUB };
            let stub = stub.min(room.chars / 2).max(1) as f64;
            cost += CUE * (1.0 - length as f64 / stub).max(0.0);
        }

        // On screen too short a time to be read.
        if up < room.least {
            let short = (room.least - up) / room.least;
            cost += if room.strict {
                NEVER * (1.0 + short)
            } else {
                TOO_SHORT * short.powi(2)
            };
        }
        cost
    }

    /// The best way to put some of the words on as few lines as hold them, no
    /// more than `most`: nothing when they do not fit.
    #[must_use]
    pub fn set(&self, words: Range<usize>, most: usize, widths: &Widths) -> Option<Set> {
        (1..=most).find_map(|lines| self.onto(words.clone(), lines, widths))
    }

    /// The best way to put some of the words on exactly `lines` lines: parted
    /// where the phrase parts, and near enough the same length ([`Set::cost`]).
    #[must_use]
    pub fn onto(&self, words: Range<usize>, lines: usize, widths: &Widths) -> Option<Set> {
        let count = words.len();
        if lines == 0 || count < lines {
            return None;
        }
        let even = widths.even(words.clone(), lines);
        // `best[end]`: the cheapest way to have put the first `end` words on
        // the lines so far; `from[line][end]`, where the last of them began.
        let mut best = vec![f64::INFINITY; count + 1];
        best[0] = 0.0;
        let mut from = Vec::with_capacity(lines);
        for line in 1..=lines {
            let mut next = vec![f64::INFINITY; count + 1];
            let mut began = vec![0usize; count + 1];
            // Leaving at least a word for every line still to come.
            for end in line..=count + line - lines {
                // The last word on this line that ends a sentence, with the next
                // begun after it.
                let mut turns = None;
                for start in (line - 1..end).rev() {
                    let first = words.start + start;
                    if start + 1 < end && self.costs[first] == STOP {
                        turns = turns.or(Some(first));
                    }
                    let wide = widths.of(words.start + start..words.start + end);
                    if wide > 1.0 {
                        break;
                    }
                    let on = words.start + start..words.start + end;
                    let total = best[start] + self.line(on, end == count, turns, even, widths);
                    if total < next[end] {
                        next[end] = total;
                        began[end] = start;
                    }
                }
            }
            best = next;
            from.push(began);
        }
        if !best[count].is_finite() {
            return None;
        }
        let mut breaks = Vec::with_capacity(lines - 1);
        let mut end = count;
        for began in from[1..].iter().rev() {
            end = began[end];
            breaks.push(end);
        }
        breaks.reverse();
        Some(Set {
            breaks,
            cost: best[count],
        })
    }

    /// What one line of a cue costs. `turns` is the last word on it that ends a
    /// sentence, with the next begun after it: *"…never came. The boat / had
    /// gone"* reads worse the more of the line was the sentence before.
    fn line(
        &self,
        words: Range<usize>,
        last: bool,
        turns: Option<usize>,
        even: f64,
        widths: &Widths,
    ) -> f64 {
        let wide = widths.of(words.clone());
        let uneven = UNEVEN_LINES * (wide - even).powi(2);
        if last {
            return uneven;
        }
        let turned = turns.map_or(0.0, |at| widths.of(words.start..at + 1) / wide);
        LINE * (self.costs[words.end - 1] + TWO_HALVES * turned) + uneven
    }

    /// What it costs to read some of the words on lines beginning at `breaks`,
    /// counted from the first of them: what [`Script::onto`] makes least.
    #[must_use]
    pub fn reads(&self, words: Range<usize>, breaks: &[usize], widths: &Widths) -> f64 {
        let even = widths.even(words.clone(), breaks.len() + 1);
        let mut cost = 0.0;
        let mut start = words.start;
        for end in breaks.iter().map(|at| words.start + at).chain([words.end]) {
            let turns = (start..end - 1).rev().find(|&at| self.costs[at] == STOP);
            cost += self.line(start..end, end == words.end, turns, even, widths);
            start = end;
        }
        cost
    }
}

/// What one cue may hold, and how long it has to be up.
#[derive(Debug, Clone, Copy)]
pub struct Room<'a> {
    /// Most words.
    pub words: usize,
    /// Most characters, spaces included.
    pub chars: usize,
    /// How many characters more a cue may run to rather than part a phrase.
    pub over: usize,
    /// Most lines and how wide the words are, for a look whose type stays one
    /// size: its cues are only as long as the frame has room for.
    pub lines: Option<(usize, &'a Widths)>,
    /// The least time a cue should be up, in seconds.
    pub least: f64,
    /// Whether that is a rule, kept even if the cue has to run long, rather
    /// than a wish.
    pub strict: bool,
    /// Whose each word is, for a look that shows it: no cue has two in it, and
    /// few run on through a comma.
    pub voices: Option<&'a [bool]>,
}

/// When the words are said, in seconds: an entry a word.
#[derive(Debug, Clone, Copy)]
pub struct Said<'a> {
    /// When a cue beginning on the word would appear.
    pub begins: &'a [f64],
    /// When a cue ending on it would go.
    pub gone: &'a [f64],
    /// How long the voice stops after it. Empty where nobody listened.
    pub pauses: &'a [f64],
}

/// Some words on their lines.
#[derive(Debug, Clone, PartialEq)]
pub struct Set {
    /// The words that begin a line after the first, counted from the first
    /// word of all.
    pub breaks: Vec<usize>,
    /// How badly it reads: nothing for one line, more for a line that ends
    /// inside a phrase or is much longer than another.
    pub cost: f64,
}

/// How wide a line's words come out on the frame, where the widest a line may
/// be is 1.
#[derive(Debug, Clone, PartialEq)]
pub struct Widths {
    /// Each word's left and right edge, were they all on one endless line.
    edges: Vec<(f64, f64)>,
    space: f64,
}

impl Widths {
    /// Measure every word of `script` as it will be drawn, and a space.
    #[must_use]
    pub fn new(script: &Script, space: f64, wide: impl Fn(&str) -> f64) -> Widths {
        let mut pen = 0.0;
        let edges = (0..script.len())
            .map(|at| {
                if at > 0 && !script.is_joined(at) {
                    pen += space;
                }
                let left = pen;
                pen += wide(script.word(at));
                (left, pen)
            })
            .collect();
        Widths { edges, space }
    }

    /// How wide some of the words are on one line.
    fn of(&self, words: Range<usize>) -> f64 {
        self.edges[words.end - 1].1 - self.edges[words.start].0
    }

    /// How wide each of `lines` lines is when they are all alike.
    #[allow(clippy::cast_precision_loss)]
    fn even(&self, words: Range<usize>, lines: usize) -> f64 {
        let lines = lines as f64;
        (self.of(words) - self.space * (lines - 1.0)) / lines
    }
}

/// Running totals over a script, so that a cue of any length is priced at once:
/// an hour of narration in one row is cut in the time its length deserves.
struct Runs {
    /// The characters before each word, and through it.
    chars: Vec<(usize, usize)>,
    /// How many sentences end before each word, and the characters through
    /// each of those ends, added up.
    stops: Vec<(f64, f64)>,
    /// How many clauses do.
    marks: Vec<f64>,
}

impl Runs {
    #[allow(clippy::cast_precision_loss)]
    fn new(script: &Script) -> Runs {
        let mut runs = Runs {
            chars: Vec::with_capacity(script.len()),
            stops: vec![(0.0, 0.0)],
            marks: vec![0.0],
        };
        let mut through = 0usize;
        for at in 0..script.len() {
            let before = through + usize::from(at > 0 && !script.is_joined(at));
            through = before + script.word(at).chars().count();
            runs.chars.push((before, through));
            let (stops, places) = runs.stops[at];
            let marks = runs.marks[at];
            let (stop, mark) = (script.costs[at] == STOP, script.costs[at] == MARK);
            runs.stops.push(if stop {
                (stops + 1.0, places + through as f64)
            } else {
                (stops, places)
            });
            runs.marks.push(marks + f64::from(u8::from(mark)));
        }
        runs
    }

    /// How many characters some of the words are, spaces included.
    fn length(&self, words: Range<usize>) -> usize {
        self.chars[words.end - 1].1 - self.chars[words.start].0
    }

    /// How many sentences end inside some of the words, and how far in, added
    /// up.
    #[allow(clippy::cast_precision_loss)]
    fn stops(&self, words: Range<usize>) -> (f64, f64) {
        let (before, through) = (self.stops[words.start], self.stops[words.end - 1]);
        let stops = through.0 - before.0;
        let from = self.chars[words.start].0 as f64;
        (stops, through.1 - before.1 - stops * from)
    }

    /// How many clauses end inside some of the words.
    fn marks(&self, words: Range<usize>) -> f64 {
        self.marks[words.end - 1] - self.marks[words.start]
    }
}

/// What parting costs where the voice stopped for `pause` seconds: a narrator
/// who breathes in the middle of a phrase has parted it already.
fn eased(cost: f64, pause: Option<f64>) -> f64 {
    let pause = pause.unwrap_or(0.0);
    if pause < BREATH_SECONDS {
        return cost;
    }
    (cost - PHRASE * (pause / LONG_BREATH_SECONDS).min(1.0)).max(cost.min(MARK))
}

/// What one more cue costs: a little more than an ordinary break, so a sentence
/// that fits a cue is left whole and one that does not is parted where it reads
/// best rather than in the fewest pieces.
const CUE: f64 = 1.2;
/// A cue holding two whole sentences. More than a cue costs, so each has its
/// own unless one would be gone before it was read.
const TWO_SENTENCES: f64 = 1.3;
/// What is added the later in the cue the first of them ends: *"Moms, man. He
/// smiles…"* leads somewhere, and *"…in the chest. Moms, man."* trails off.
const TRAILING: f64 = 0.2;
/// The end of one sentence and the beginning of another.
const TWO_HALVES: f64 = 3.0;
/// Reading on through a comma, in a cue of so many characters: nothing much in
/// a whole phrase, and half the point of a cue of three words.
const ACROSS_A_MARK: f64 = 8.0;
/// And in the look that shows whose the words are, where a cue is a clause: the
/// film it is made after has none that runs on through a comma (D-259).
const ACROSS_A_CLAUSE: f64 = 0.9;
/// The most a piece of a sentence pays for being shorter than it might be.
const UNEVEN: f64 = 0.5;
/// A piece of a sentence shorter than this many characters is a stub.
const STUB: usize = 14;
/// And one that ends the sentence, than this: a phrase set up by the cue before
/// it and gone before it is read.
const ORPHAN: usize = 20;
/// Running past what the look shows to end where the sentence does, as far as
/// [`Room::over`] allows.
const LITTLE_OVER: f64 = 0.4;
/// One word more than the look shows, inside its length: *"three times a day"*.
const ONE_MORE: f64 = 0.6;
/// Past what the look shows, for a cue it holds once over, and by the square
/// of how many times: only when there is no time to cut it smaller.
const TOO_LONG: f64 = 50.0;
/// The most a cue pays for being up too short a time, where that is a wish…
const TOO_SHORT: f64 = 4.0;
/// …and where it is a rule: more than any line of narration costs otherwise.
const NEVER: f64 = 1e12;
/// A stop in the voice shorter than this is only the space between two words.
const BREATH_SECONDS: f64 = 0.12;
/// And one this long is as good as a comma.
const LONG_BREATH_SECONDS: f64 = 0.35;
/// What a line inside a cue pays for where it is parted, against what a cue
/// does: the rest of the phrase is right below.
const LINE: f64 = 0.7;
/// And for being longer or shorter than the others.
const UNEVEN_LINES: f64 = 4.0;

/// A word as the pieces a dash, a trailing-off or a missing space holds
/// together. `quoting` is whether a straight quotation mark is open where the
/// word begins, and is left as it is where the word ends.
///
/// Not at a stutter — *"W—what"* is one word said badly — nor at the dash of
/// *"10–15"*, and never at a hyphen. A missing space is one after a full stop:
/// *"it was over.Nobody spoke"* is two sentences, whoever pasted them.
fn parts<'a>(token: &'a str, quoting: &mut bool) -> Vec<Part<'a>> {
    let mut found = Vec::new();
    let mut quoted = false;
    for piece in dashes(token) {
        let said = sentences(piece, *quoting).into_iter().enumerate();
        found.extend(said.map(|(at, text)| Part {
            text,
            lacks_a_space: at > 0 || quoted,
        }));
        quoted = piece.ends_with(['”', '"']);
        *quoting ^= piece.matches('"').count() % 2 == 1;
    }
    found
}

/// The sentences of a word that has the end of one and the beginning of the next
/// in it, *"over.Nobody"*, or the word. `quoting` is whether a quotation is open,
/// and is kept for the word after.
pub(crate) fn run_together<'a>(token: &'a str, quoting: &mut bool) -> Vec<&'a str> {
    let found = sentences(token, *quoting);
    *quoting ^= token.matches('"').count() % 2 == 1;
    found
}

/// One of the pieces of a word that [`parts`] finds.
struct Part<'a> {
    text: &'a str,
    /// Whether a sentence begins here, against the end of the one before.
    lacks_a_space: bool,
}

/// The pieces of a word that are the end of one sentence and the beginning of
/// the next, run together: a full stop between a small letter and a capital.
/// *"Mt.Orrin"* and *"e.g."* are neither.
fn sentences(token: &str, quoting: bool) -> Vec<&str> {
    let mut found = Vec::new();
    let mut from = 0;
    for (at, mark) in token.match_indices(['.', '!', '?', '।']) {
        let last = token[from..at].trim_start_matches(|c: char| !c.is_alphanumeric());
        let ends = last.ends_with(|c: char| c.is_alphabetic() && !c.is_uppercase())
            && (last.chars().count() > 2 || !last.starts_with(char::is_uppercase));
        // The quotation mark in between ends what was being said, or begins
        // what is said next.
        let mut end = at + mark.len();
        let closing = quoting ^ (token[..at].matches('"').count() % 2 == 1);
        if token[end..].starts_with('”') || (closing && token[end..].starts_with('"')) {
            end += token[end..].chars().next().map_or(0, char::len_utf8);
        }
        let next = token[end..].trim_start_matches(['"', '“']);
        let begins = next.starts_with(char::is_uppercase)
            || (mark == "।" && next.starts_with(char::is_alphabetic));
        if ends && begins {
            found.push(&token[from..end]);
            from = end;
        }
    }
    found.push(&token[from..]);
    found
}

/// Whether a mark between these two holds one number together, as in
/// *1990–1995*, *2–3* and *10,000*. It parts nothing.
pub(crate) fn inside_a_number(before: &str, after: &str) -> bool {
    before.ends_with(char::is_numeric) && after.starts_with(char::is_numeric)
}

/// The pieces of a word either side of its dashes and trailings-off.
fn dashes(token: &str) -> Vec<&str> {
    let is_link = |c: char| matches!(c, '—' | '–' | '-' | '.' | '…');
    let mut found = Vec::new();
    let mut from = 0;
    let mut chars = token.char_indices().peekable();
    while let Some((at, c)) = chars.next() {
        if !is_link(c) {
            continue;
        }
        let mut end = at + c.len_utf8();
        while let Some(&(next, other)) = chars.peek() {
            if !is_link(other) {
                break;
            }
            end = next + other.len_utf8();
            chars.next();
        }
        let (before, link, after) = (&token[from..at], &token[at..end], &token[end..]);
        let holds_words = link.contains(['—', '–', '…']) || link.len() > 1;
        if holds_words && !inside_a_number(before, after) && !is_a_stutter(before, after) {
            // The mark that ends a quotation stays with what was quoted, where
            // the next begins without its space: *"this violates—""The proof"*.
            if after.starts_with('”') || after.starts_with("\"\"") {
                end += after.chars().next().map_or(0, char::len_utf8);
            }
            found.push(&token[from..end]);
            from = end;
        }
    }
    found.push(&token[from..]);
    found
}

/// Whether a dash holds one word together rather than two: *"W—what"*, *"I—I"*,
/// or a mark with nothing said on one side of it.
fn is_a_stutter(before: &str, after: &str) -> bool {
    let bare = |piece: &str| -> String {
        let letters = piece.trim_matches(|c: char| !c.is_alphanumeric());
        letters.to_lowercase()
    };
    let (said, meant) = (bare(before), bare(after));
    said.is_empty() || meant.is_empty() || (said.chars().count() < 3 && meant.starts_with(&said))
}

/// Where a sentence ends.
const STOP: f64 = 0.0;
/// Where a clause ends at its own mark.
const MARK: f64 = 0.1;
/// Before *"and"*, *"because"*, *"who"*: a new clause, or the rest of a list.
const CLAUSE: f64 = 0.3;
/// Before *"he was"*, or between a subject and its verb.
const SUBJECT: f64 = 0.5;
/// Before *"in the hall"*.
const PHRASE: f64 = 0.6;
/// Between two words nothing is known about.
const ORDINARY: f64 = 1.0;
/// After a word that usually leans on the next: *"slowly"*, *"wooden"*.
const LEANING: f64 = 2.6;
/// After a word that nearly always does: *"was"*, *"he"*, *"very"*.
const TIED: f64 = 2.8;
/// After a preposition or a conjunction, between a number and what it counts,
/// inside a name.
const BOUND: f64 = 3.2;
/// After an article, or a title.
const FUSED: f64 = 4.0;

/// What it costs to part a line after `words[at]`: nothing at a full stop, one
/// between two ordinary words, up to four after *"the"*.
#[must_use]
pub fn cost(words: &[&str], at: usize) -> f64 {
    let Some(&next) = words.get(at + 1) else {
        return STOP;
    };
    let word = words[at];
    if closes_a_sentence(word, next) {
        return STOP;
    }
    let waiting = match at.checked_sub(1) {
        Some(before) if hindi::stresses(word) => words[before],
        _ => word,
    };
    // *"मकान | की"* is one word to a Hindi reader.
    if hindi::never_begins(next) || hindi::is_but(words, at + 1) == Some(false) {
        return FUSED;
    }
    let hangs = hindi::leads(waiting) || hindi::is_but(words, at) == Some(true);
    let leans = hindi::leans(next);
    if hangs || leans || hindi::measures(word, next) {
        return BOUND;
    }
    let trails_off = word.ends_with("..") || word.ends_with('…');
    if parts_after(word) || ends_clause(word) || trails_off {
        return if is_between_adjectives(words, at) {
            LEANING
        } else {
            MARK
        };
    }
    let waits = hindi::waits(waiting);
    let opens = hindi::opens_clause(next)
        || hindi::is_but(words, at + 1) == Some(true)
        || hindi::answers(words, at + 1);
    if opens && !(waits.is_some() && hindi::may_only_stress(next)) {
        return CLAUSE;
    }
    if let Some(waits) = waits {
        return match waits {
            hindi::Waits::AName => FUSED,
            hindi::Waits::ItsNoun => BOUND,
            hindi::Waits::TheRest => TIED,
            hindi::Waits::WhatItDescribes => LEANING,
        };
    }
    // A quotation or an aside ends here.
    if word.ends_with(['"', '”', '»', ')', ']']) {
        return CLAUSE;
    }

    let (this, that) = (Word::new(word), Word::new(next));
    let then = words.get(at + 2).map(|word| Word::new(word));
    let opens = at == 0 || closes_a_sentence(words[at - 1], word);
    let earlier = (!opens).then(|| Word::new(words[at - 1]));

    // A mark on its own, as somebody typed *"Orrin !"* or *"the lamp — it"*,
    // ends what is before it.
    if that.text.is_empty() {
        return FUSED;
    }

    // Or begins: *"she said | “stay”"*, but not *"the | “keeper”"*.
    if next.starts_with(['"', '“', '‘', '«', '(', '[']) && !this.is_small() {
        return CLAUSE;
    }

    // --- what holds the two together ----------------------------------------
    if this.is(&TITLES) && that.capital {
        return FUSED;
    }
    if this.is(&ARTICLES) {
        return FUSED;
    }
    // *"two weeks | later"*, *"the night | before"*; but *"three times a day |
    // before the war"* and *"all day | before the feast"* are whole already.
    let measures = (this.is(&UNITS) || this.is_number())
        && !is_a_rate(words, at)
        && !(that.is(&["before"])
            && earlier
                .as_ref()
                .is_some_and(|word| word.is(&["all", "every", "each", "this", "that"])));
    if that.is(&AFTER_A_MEASURE) && measures {
        return BOUND;
    }
    // *"plenty | of flour"*, *"the last | of the flour"*, *"tired | of
    // waiting"*, *"out | of the rain"*. *"The second half | of the supper"* is
    // which one, not how much.
    let which = this.is(&["half", "part"]) && earlier.as_ref().is_some_and(|word| word.is(&WHICH));
    let before_of = !which
        && (this.is(&COUNTS)
            || this.describes()
            || this.is(&["out", "instead", "ahead", "because"]));
    if that.is(&["of"]) && before_of {
        return LEANING;
    }
    // *"a penny | per loaf"*
    if that.is(&["per"]) && !this.is_small() {
        return BOUND;
    }
    // *"slept up | to sixty hours"*, and not *"held the lamp up | to sixty
    // faces"*.
    if this.is(&["up"]) && that.is(&["to"]) && then.as_ref().is_some_and(Word::is_number) {
        let holds_something = earlier
            .as_ref()
            .is_some_and(|word| word.is(&OBJECTS) || word.is(&["it"]))
            || (at > 1 && Word::new(words[at - 2]).opens_a_name());
        if !holds_something {
            return BOUND;
        }
    }
    // *"three times | a day"*, *"two silver coins | a week"*
    if that.is(&["a", "an", "each", "every"])
        && then.as_ref().is_some_and(|then| then.is(&UNITS))
        && has_a_rate(words, at)
    {
        return BOUND;
    }
    // *"a ship called | Marigold"*
    if this.is(&["named", "called", "nicknamed"]) && that.capital {
        return BOUND;
    }
    if this.is(&NUMBERED) && that.is_number() {
        return BOUND;
    }
    // *"six point | four"*: a number read out.
    if this.is(&["point"]) && that.is_number() && earlier.as_ref().is_some_and(Word::is_number) {
        return BOUND;
    }
    if this.is_number() {
        // *"one hundred | and six"* is one number, and *"three | and left"*
        // is not; *"half | the street"* is all of a piece.
        let goes_on = that.is(&["and"]) && then.as_ref().is_some_and(|then| then.is_number());
        let share = this.is(&["half"]) && that.is(&ARTICLES);
        return if that.is_small() && !goes_on && !share {
            ORDINARY
        } else {
            BOUND
        };
    }
    // A name: capitals where the grammar did not ask for one.
    if this.capital && that.capital && !this.is_small() && !that.is_small() {
        return if opens { TIED } else { BOUND };
    }
    if this.capital
        && !opens
        && !this.is_small()
        && that.is(&["of"])
        && then
            .as_ref()
            .is_some_and(|then| then.capital || then.is(&ARTICLES))
    {
        return TIED;
    }
    if this.is(&DETERMINERS) {
        return after_a_determiner(&this, &that, then.as_ref(), earlier.as_ref());
    }
    if this.owns() {
        return BOUND;
    }
    if this.is(&PARTICLES) {
        // *"walked down | the road"* and *"sat down | and waited"*.
        return if that.is(&ARTICLES) || that.is(&DETERMINERS) {
            TIED
        } else {
            before(&that, then.as_ref()).min(ORDINARY)
        };
    }
    if this.is(&PREPOSITIONS) || this.is(&CONJUNCTIONS) {
        // *"the one he came in | and left by"*: with nothing after it, it
        // belongs to the verb before.
        // So does the first of two: *"turned around | to the door"*.
        // And *"they stayed in | instead of rowing home"*.
        return if finishes(&this, &that)
            || begins_a_phrase(&that, then.as_ref())
            || that.is(&["and", "or", "but"])
        {
            PHRASE
        } else {
            BOUND
        };
    }
    // *"what nobody saw was | that it moved"*, *"that was | when he ran"*.
    if !opens && this.is(&["is", "was"]) && that.is(&CONJUNCTIONS) {
        return PHRASE;
    }
    if this.is(&SUBJECTS) || this.is(&DEGREES) || this.is_auxiliary() {
        return TIED;
    }
    if (this.is(&["double", "twice"]) && that.is(&ARTICLES))
        || (this.is(&["that"]) && that.is(&CONJUNCTIONS))
        || (this.is(&["thanks", "due", "according"]) && that.is(&["to"]))
        || (this.is(&["everyone", "nobody", "anyone", "someone", "nothing"]) && that.is(&["else"]))
        || (this.is(&["there"]) && that.is_auxiliary())
        || (this.is(&["get", "gets", "got", "getting"]) && that.is_an_ed())
    {
        return TIED;
    }
    // *"nobody | dared move"*: as short as *"he"*, and as much a stump.
    if this.is(&ANYBODY) && (that.is_auxiliary() || acts(words, at + 1)) {
        return LEANING;
    }
    // *"right | behind him"*, *"deep | into the woods"*.
    if this.is(&[
        "right", "straight", "deep", "far", "close", "high", "halfway", "clean",
    ]) && (that.is(&PREPOSITIONS) || that.is(&PARTICLES) || that.is(&["there", "here", "now"]))
    {
        return LEANING;
    }
    // *"let me | try"*.
    if (this.is(&OBJECTS) || this.is(&["you", "it"]))
        && !that.is_small()
        && earlier.as_ref().is_some_and(|word| {
            word.is(&["let", "lets", "make", "makes", "made", "help", "helped"])
        })
    {
        return LEANING;
    }
    if this.is(&["you", "it"]) && (that.is_auxiliary() || !that.is_small()) {
        // *"when it | moved"*, against *"he told you | everything"*.
        return if earlier.is_none_or(|word| word.stops || word.is(&CONJUNCTIONS)) {
            TIED
        } else {
            LEANING
        };
    }
    // *"a cold, driving | rain"*
    if at > 0 && !that.is_small() && is_between_adjectives(words, at - 1) {
        return LEANING;
    }
    // *"the last | lamp"*, and not *"he was the last | to leave"*.
    if this.is(&ADVERBS) || (this.describes() && !that.is_small()) {
        return LEANING.max(before(&that, then.as_ref()));
    }
    if that.is(&["and", "or"])
        && let Some(then) = &then
    {
        // *"the second | and third floors"*.
        let after_an_article = earlier.as_ref().is_some_and(|word| word.is(&ARTICLES));
        if this.describes() && !then.is_small() && after_an_article {
            return LEANING;
        }
        // *"Orrin | and Mave"*, *"laughing | and shouting"*.
        if this.is_like(then) {
            return ORDINARY;
        }
    }
    if is_inside_a_name_for_something(words, at) {
        return LEANING;
    }
    // *"harbour | bells rang"*: two words and what they did. The second is what
    // it was, and the first says which.
    let does = |index: usize| {
        acts(words, index)
            || words
                .get(index)
                .is_some_and(|word| Word::new(word).is_auxiliary())
    };
    let thing = |index: usize| {
        let word = Word::new(words[index]);
        let when = word.is(&TIMES_OF_DAY) || word.is(&AFTERTHOUGHTS);
        !(word.stops || word.is_small() || word.is_an_adverb() || when || acts(words, index))
    };
    if at + 2 < words.len()
        && does(at + 2)
        && thing(at)
        && thing(at + 1)
        && (this.capital || !that.capital)
    {
        return LEANING;
    }
    if acts(words, at + 1) && !acts(words, at) {
        // Whoever it is, and what they did.
        return PHRASE;
    }

    before(&that, then.as_ref())
}

/// What it costs to part a line after *"that"*, *"all"* or *"her"*, which are
/// each two or three things: *"that | door"*, *"the door that | never shut"*,
/// *"after that | he left"*.
fn after_a_determiner(
    this: &Word,
    that: &Word,
    then: Option<&Word>,
    earlier: Option<&Word>,
) -> f64 {
    let wider =
        this.is(&["all", "both", "such", "what"]) && (that.is(&ARTICLES) || that.is(&DETERMINERS));
    if !that.is_small() || wider {
        return BOUND;
    }
    // *"with that | he turned"*: it is the whole of what was meant.
    if earlier.is_some_and(|word| word.is(&PREPOSITIONS)) && !that.is(&["of"]) {
        return before(that, then).max(PHRASE);
    }
    if that.is_auxiliary() || that.is(&SUBJECTS) || that.is(&ADVERBS) || that.is(&["it", "you"]) {
        return TIED;
    }
    if this.is(&["that", "which", "what"]) || that.is(&["who", "of"]) {
        return LEANING;
    }
    // *"he told her | that it was over"*: nothing for it to hold.
    before(that, then).max(PHRASE)
}

/// Whether a comma after `words[at]` is only between two things said of one:
/// *"a cold, | wet morning"*.
fn is_between_adjectives(words: &[&str], at: usize) -> bool {
    let describes = |word: &Word| word.describes() || word.text.ends_with("ed") || word.is_an_ing();
    let next = Word::new(words[at + 1]);
    let begun_by_an_article = || {
        (0..at)
            .rev()
            .map(|index| Word::new(words[index]))
            .find(|word| !describes(word))
            .is_some_and(|word| word.is(&ARTICLES) && !word.stops)
    };
    // *"cold, | clear water"*
    let before_what_they_describe = || {
        next.describes()
            && !next.stops
            && words
                .get(at + 2)
                .is_some_and(|word| !Word::new(word).is_small())
    };
    words[at].ends_with(',')
        && describes(&Word::new(words[at]))
        && !next.text.is_empty()
        && !next.is_small()
        && (begun_by_an_article() || before_what_they_describe())
}

/// Whether `words[at]` and the next are both part of what an article, a
/// possessive, a number or a preposition began: *"a tired old harbour |
/// master"*, *"with heavy iron | gates"*.
///
/// Everything from there to the first word that is a verb, a small word or has
/// a mark after it is one thing's name. A word straight after the article is
/// never the verb, whatever it looks like: *"a broken | lamp"*.
fn is_inside_a_name_for_something(words: &[&str], at: usize) -> bool {
    /// Further back than this it is another phrase, and the lists missed
    /// where it began.
    const LONGEST: usize = 4;
    // *"to"* is as often before a verb.
    let opens = |word: &Word| {
        word.opens_a_name()
            || (!word.stops
                && ((word.is(&PREPOSITIONS) && !word.is(&["to"]))
                    || word.is(&VERBS)
                    || word.is_an_ed()
                    || word.is_an_ing()))
    };
    let names = |index: usize| -> bool {
        let word = Word::new(words[index]);
        let first = index > 0 && opens(&Word::new(words[index - 1]));
        !word.text.is_empty() && !word.is_small() && (first || !acts(words, index))
    };
    // *"a narrow boat | ten miles out"*: a number begins another. So does a
    // capital, *"the next morning | Orrin left"*, unless what is before it only
    // says what it is like.
    let (this, that) = (Word::new(words[at]), Word::new(words[at + 1]));
    let first = at > 0 && opens(&Word::new(words[at - 1]));
    let another =
        (that.is_number() && !that.is_a_measured_adjective() && !(first && this.describes()))
            || (that.capital && !this.capital && !this.describes() && !first)
            || begins_a_phrase(
                &that,
                words.get(at + 2).map(|word| Word::new(word)).as_ref(),
            )
            || that.is_an_adverb();
    if !names(at) || !names(at + 1) || another {
        return false;
    }
    (at.saturating_sub(LONGEST)..at)
        .rev()
        .take_while(|&index| !Word::new(words[index]).stops)
        .find_map(|index| {
            if opens(&Word::new(words[index])) {
                Some(true)
            } else if names(index) {
                None
            } else {
                Some(false)
            }
        })
        .unwrap_or(false)
}

/// Whether `words[at]` is a verb, as far as its ending, the list of the
/// irregular ones or what comes after it can tell: *"fills | his"* and *"hands
/// | me"* do something to somebody, and a noun does not — but for *"coins | a
/// week"*.
fn acts(words: &[&str], at: usize) -> bool {
    let word = Word::new(words[at]);
    if word.is(&VERBS) || word.is_an_ed() || word.is_an_ing() {
        return true;
    }
    if word.capital || word.stops || word.is_small() {
        return false;
    }
    let counted = word.text.ends_with('s') && is_counted(words, at);
    let names_something = word.text.chars().count() > 6
        && [
            "tion", "sion", "ment", "ness", "ity", "ance", "ence", "ship", "hood",
        ]
        .iter()
        .any(|end| word.text.ends_with(end));
    if counted || names_something {
        return false;
    }
    let after = |by: usize| words.get(at + by).map(|word| Word::new(word));
    // *"a week"*, *"a whole year"*
    let when = (2..=3).any(|by| after(by).is_some_and(|unit| unit.is(&UNITS)));
    after(1).is_some_and(|then| {
        let whom = ["his", "her", "this", "these", "those", "me", "him", "them"];
        then.is(&whom) || (then.is(&ARTICLES) && !when)
    })
}

/// Whether `words[at]` can be so many a day: *"three times"*, *"two silver
/// coins"*.
fn has_a_rate(words: &[&str], at: usize) -> bool {
    Word::new(words[at]).is(&["times", "once", "twice"]) || is_counted(words, at)
}

/// Whether `words[at]` ends how often: *"three times a day"*.
fn is_a_rate(words: &[&str], at: usize) -> bool {
    at > 1
        && Word::new(words[at]).is(&UNITS)
        && Word::new(words[at - 1]).is(&["a", "an", "each", "every"])
        && has_a_rate(words, at - 2)
}

/// Whether `words[at]` is what a number a word or two before it counts: *"four
/// silver coins"*.
fn is_counted(words: &[&str], at: usize) -> bool {
    (at.saturating_sub(3)..at)
        .rev()
        .map(|index| Word::new(words[index]))
        .take_while(|word| !word.stops && !word.is_small())
        .any(|word| word.is_number())
}

/// A preposition in two words: *"thanks to"*, *"instead of"*.
fn begins_a_phrase(word: &Word, then: Option<&Word>) -> bool {
    then.is_some_and(|then| {
        (word.is(&["thanks", "due", "according"]) && then.is(&["to"]))
            || (word.is(&["instead", "ahead", "out"]) && then.is(&["of"]))
    })
}

/// Whether `word` finishes the verb before it, and `then` begins what comes
/// next: *"called her over | for supper"*, *"ran outside | under the stars"*.
fn finishes(word: &Word, then: &Word) -> bool {
    let turns = [
        "over", "around", "past", "inside", "outside", "in", "on", "through", "by", "under",
        "behind",
    ];
    let onward = [
        "to", "from", "into", "toward", "towards", "with", "for", "at", "on", "through",
    ];
    (word.is(&turns) && then.is(&onward))
        || (word.is(&["inside", "outside", "over", "around"])
            && then.is(&["under", "behind", "across", "along"]))
}

/// What it costs to begin a piece on `word`, when the one before it does not
/// care.
fn before(word: &Word, then: Option<&Word>) -> f64 {
    if word.is(&["than", "as"]) {
        return PHRASE;
    }
    if word.is(&CONJUNCTIONS) {
        return CLAUSE;
    }
    if word.is(&SUBJECTS) || word.is_auxiliary() {
        return SUBJECT;
    }
    if word.is(&["it", "you", "there"]) {
        // *"she knew | it was late"*, and not *"she had seen | it before"*.
        let goes_on = |then: &Word| {
            then.is_auxiliary() || !(then.is_small() || then.is_number() || then.is(&AFTERTHOUGHTS))
        };
        let does_something = !word.stops && then.is_some_and(goes_on);
        return if does_something { SUBJECT } else { LEANING };
    }
    if word.is(&["of"]) {
        return ORDINARY;
    }
    // *"won it | again"*: it finishes what was said.
    if word.is(&AFTERTHOUGHTS) {
        return LEANING;
    }
    if begins_a_phrase(word, then) {
        return PHRASE;
    }
    if word.is(&PARTICLES) {
        // *"ran | down the road"*, but not *"broke | down"* or *"held | up a
        // lamp"*.
        let leads = word.is(&["down", "along", "off"])
            && then.is_some_and(|then| then.is(&ARTICLES) || then.is(&["his", "her"]));
        return if leads { PHRASE } else { LEANING };
    }
    // *"called her | over for supper"*: a preposition with nothing of its own
    // after it finishes the verb.
    if word.is(&[
        "in", "on", "over", "around", "through", "by", "past", "under", "behind", "inside",
        "outside",
    ]) && (word.stops
        || then.is_some_and(|then| finishes(word, then) || then.is(&["and", "or", "but", "as"])))
    {
        return LEANING;
    }
    if word.is(&["to"]) {
        return ORDINARY - 0.1;
    }
    if word.is(&PREPOSITIONS) {
        return PHRASE;
    }
    if word.is(&ARTICLES) || word.is(&DETERMINERS) || word.is_number() || word.is_an_ing() {
        return ORDINARY - 0.2;
    }
    if word.is(&OBJECTS)
        || word.is(&[
            "myself",
            "himself",
            "herself",
            "itself",
            "ourselves",
            "themselves",
        ])
    {
        return LEANING;
    }
    ORDINARY
}

/// A word with its marks off, in lower case, whether it had a capital, and
/// whether a mark came after it.
struct Word {
    text: String,
    capital: bool,
    stops: bool,
}

impl Word {
    fn new(word: &str) -> Word {
        let bare = word.trim_matches(|c: char| !c.is_alphanumeric());
        let mut letters = bare.chars();
        // A shout is not a name.
        let capital = letters.next().is_some_and(char::is_uppercase)
            && (bare.chars().count() == 1 || letters.any(char::is_lowercase));
        Word {
            text: bare.replace('’', "'").to_lowercase(),
            capital,
            stops: word.ends_with(|c: char| !c.is_alphanumeric()),
        }
    }

    fn is(&self, list: &[&str]) -> bool {
        list.contains(&self.text.as_str())
    }

    /// A word that begins the name for something: *"the"*, *"her"*, *"six"*,
    /// *"the baker's"*.
    fn opens_a_name(&self) -> bool {
        !self.stops
            && (self.is(&ARTICLES) || self.is(&DETERMINERS) || self.owns() || self.is_number())
    }

    /// A word that says what something is like, as far as its ending or the list
    /// of the commonest can tell: *"old"*, *"dangerous"*, *"copper-roofed"*.
    fn describes(&self) -> bool {
        self.is(&ADJECTIVES) || self.leans() || (self.text.contains('-') && !self.is_number())
    }

    /// Whether *"and"* between this and `other` joins only the two of them.
    fn is_like(&self, other: &Word) -> bool {
        (self.capital && other.capital && !self.is_small())
            || (self.is_an_ing() && other.is_an_ing())
            || (self.is_an_ed() && other.is_an_ed())
            || (self.is_an_adverb() && other.is_an_adverb())
            || (self.describes() && other.describes())
    }

    /// A word that joins others rather than naming anything.
    fn is_small(&self) -> bool {
        [
            &ARTICLES[..],
            &DETERMINERS,
            &PREPOSITIONS,
            &CONJUNCTIONS,
            &SUBJECTS,
            &PARTICLES,
            &ADVERBS,
            &["you", "it"],
        ]
        .iter()
        .any(|list| self.is(list))
            || self.is_auxiliary()
    }

    /// A numeral, or a number in words.
    fn is_number(&self) -> bool {
        self.text.starts_with(|c: char| c.is_ascii_digit())
            || self
                .text
                .split('-')
                .next()
                .is_some_and(|first| NUMBERS.contains(&first))
    }

    /// *"three-day"*, *"40-foot"*: a number and what it counts, said of
    /// something else.
    fn is_a_measured_adjective(&self) -> bool {
        self.is_number()
            && self
                .text
                .rsplit_once('-')
                .is_some_and(|(_, last)| !NUMBERS.contains(&last) && !last.is_empty())
    }

    /// *"practically"*, and not *"family"* or *"friendly"*.
    fn is_an_adverb(&self) -> bool {
        self.text.chars().count() > 5
            && self.text.ends_with("ly")
            && !self.is(&[
                "family",
                "assembly",
                "supply",
                "butterfly",
                "friendly",
                "lonely",
                "elderly",
                "deadly",
                "lovely",
                "lively",
                "ghostly",
                "costly",
                "likely",
                "unlikely",
            ])
    }

    /// *"was"*, *"couldn't"*, *"I've"*.
    fn is_auxiliary(&self) -> bool {
        self.is(&AUXILIARIES)
            || self.text.ends_with("n't")
            || ["'m", "'re", "'ve", "'ll", "'d"]
                .iter()
                .any(|end| self.text.ends_with(end))
            || self.is(&IS_SHORT)
    }

    /// *"the captain's"*, *"the twins'"*, and not *"it's"*.
    fn owns(&self) -> bool {
        self.text.ends_with("'s") && !self.is(&IS_SHORT)
    }

    /// *"walked"*, and not *"speed"* or *"bed"*.
    fn is_an_ed(&self) -> bool {
        self.text.chars().count() > 4
            && self.text.ends_with("ed")
            && (!self.text.ends_with("eed") || self.is(&["agreed", "freed", "disagreed"]))
            && !self.is(&NEVER_A_VERB)
    }

    /// *"walking"*, and not *"morning"* or *"king"*.
    fn is_an_ing(&self) -> bool {
        self.text.chars().count() > 4
            && self.text.ends_with("ing")
            && !self.is(&NEVER_A_VERB)
            && !self.is(&ANYBODY)
    }

    /// An ending that nearly always means an adverb or an adjective, on a word
    /// long enough for it to be an ending.
    fn leans(&self) -> bool {
        self.text.chars().count() > 5
            && ["ly", "ous", "ful", "ive", "less", "able", "ible", "ish"]
                .iter()
                .any(|end| self.text.ends_with(end))
    }
}

const ARTICLES: [&str; 11] = [
    "a", "an", "the", "my", "your", "our", "their", "its", "every", "another", "whose",
];

const DETERMINERS: [&str; 20] = [
    "his", "her", "this", "that", "these", "those", "some", "any", "no", "each", "all", "both",
    "many", "few", "several", "such", "what", "which", "either", "neither",
];

const PREPOSITIONS: [&str; 47] = [
    "of",
    "to",
    "in",
    "at",
    "on",
    "for",
    "with",
    "from",
    "by",
    "as",
    "than",
    "like",
    "into",
    "onto",
    "upon",
    "over",
    "under",
    "between",
    "among",
    "against",
    "toward",
    "towards",
    "through",
    "throughout",
    "during",
    "within",
    "without",
    "across",
    "behind",
    "beyond",
    "beneath",
    "beside",
    "alongside",
    "near",
    "inside",
    "outside",
    "about",
    "around",
    "above",
    "below",
    "past",
    "per",
    "despite",
    "except",
    "via",
    "versus",
    "worth",
];

const CONJUNCTIONS: [&str; 27] = [
    "and", "or", "but", "nor", "so", "yet", "if", "when", "whenever", "while", "because", "though",
    "although", "that", "which", "who", "whom", "where", "whether", "unless", "until", "till",
    "since", "before", "after", "once", "plus",
];

/// Words that finish a verb — *"woke up"* — and are prepositions the rest of
/// the time.
const PARTICLES: [&str; 11] = [
    "up", "down", "out", "off", "away", "back", "forward", "together", "apart", "along", "aside",
];

/// Pronouns that are only ever a subject, so their verb is next.
const SUBJECTS: [&str; 5] = ["i", "he", "she", "we", "they"];

/// And the ones that are never one.
const OBJECTS: [&str; 5] = ["me", "him", "her", "us", "them"];

const AUXILIARIES: [&str; 25] = [
    "am", "is", "are", "was", "were", "be", "been", "being", "have", "has", "had", "having", "do",
    "does", "did", "will", "would", "can", "could", "shall", "should", "may", "might", "must",
    "not",
];

/// Whoever it was, in a word that stands for no one in particular.
const ANYBODY: [&str; 12] = [
    "nobody",
    "somebody",
    "anybody",
    "everybody",
    "someone",
    "anyone",
    "everyone",
    "nothing",
    "something",
    "anything",
    "everything",
    "none",
];

/// Words that come after what they are about.
const AFTERTHOUGHTS: [&str; 8] = [
    "again", "too", "anyway", "either", "alone", "instead", "anymore", "enough",
];

/// Words that say how much of what comes after *"of"*.
const COUNTS: [&str; 28] = [
    "one",
    "all",
    "some",
    "any",
    "none",
    "most",
    "many",
    "few",
    "each",
    "both",
    "half",
    "part",
    "lot",
    "lots",
    "couple",
    "pair",
    "kind",
    "sort",
    "piece",
    "bit",
    "rest",
    "full",
    "hundreds",
    "thousands",
    "dozens",
    "handful",
    "plenty",
    "number",
];

/// Nouns and adjectives with a verb's ending.
const NEVER_A_VERB: [&str; 24] = [
    "hundred",
    "sacred",
    "naked",
    "wicked",
    "crooked",
    "ragged",
    "rugged",
    "jagged",
    "wretched",
    "morning",
    "evening",
    "building",
    "ceiling",
    "wedding",
    "meeting",
    "lightning",
    "clothing",
    "spring",
    "string",
    "during",
    "thing",
    "training",
    "painting",
    "railing",
];

/// The irregular verbs, in the past a story is told in, and the commonest of all
/// in the present a recap is.
const VERBS: [&str; 139] = [
    "went",
    "came",
    "said",
    "took",
    "ran",
    "stood",
    "sat",
    "fell",
    "felt",
    "knew",
    "saw",
    "heard",
    "made",
    "gave",
    "got",
    "let",
    "left",
    "lost",
    "kept",
    "held",
    "told",
    "found",
    "thought",
    "brought",
    "broke",
    "spoke",
    "woke",
    "rose",
    "shook",
    "struck",
    "threw",
    "drew",
    "grew",
    "flew",
    "blew",
    "hung",
    "spun",
    "swung",
    "lay",
    "led",
    "met",
    "paid",
    "put",
    "sent",
    "shot",
    "shut",
    "slept",
    "slid",
    "split",
    "spread",
    "stuck",
    "swept",
    "taught",
    "tore",
    "wore",
    "won",
    "wrote",
    "hit",
    "burst",
    "began",
    "became",
    "bought",
    "built",
    "burnt",
    "caught",
    "chose",
    "crept",
    "dealt",
    "drank",
    "drove",
    "ate",
    "fled",
    "fought",
    "forgot",
    "froze",
    "hid",
    "knelt",
    "leapt",
    "lit",
    "meant",
    "rang",
    "rode",
    "sang",
    "sank",
    "sold",
    "sought",
    "shone",
    "shrank",
    "snuck",
    "sprang",
    "stole",
    "swore",
    "swam",
    "understood",
    "bent",
    "bit",
    "bled",
    "dug",
    "fed",
    "flung",
    "ground",
    "laid",
    "sped",
    "spent",
    "goes",
    "comes",
    "says",
    "takes",
    "makes",
    "gives",
    "gets",
    "knows",
    "sees",
    "tells",
    "finds",
    "keeps",
    "holds",
    "leaves",
    "puts",
    "stands",
    "sits",
    "feels",
    "wants",
    "needs",
    "means",
    "seems",
    "becomes",
    "begins",
    "thinks",
    "brings",
    "hears",
    "asks",
    "lets",
    "loses",
    "pulls",
    "throws",
    "grabs",
    "realizes",
    "tries",
];

/// *"'s"* that is short for *"is"* or *"has"*, and so not somebody's.
const IS_SHORT: [&str; 12] = [
    "it's",
    "that's",
    "he's",
    "she's",
    "there's",
    "here's",
    "what's",
    "who's",
    "where's",
    "how's",
    "let's",
    "everyone's",
];

/// How much of the next word.
const DEGREES: [&str; 17] = [
    "very", "too", "more", "most", "less", "least", "quite", "rather", "really", "almost",
    "nearly", "barely", "hardly", "much", "far", "how", "even",
];

const ADVERBS: [&str; 14] = [
    "just", "only", "never", "always", "still", "already", "ever", "also", "often", "soon", "then",
    "now", "not", "perhaps",
];

/// The adjectives a story uses most that no ending gives away.
const ADJECTIVES: [&str; 187] = [
    "old",
    "young",
    "new",
    "big",
    "small",
    "little",
    "great",
    "good",
    "bad",
    "better",
    "best",
    "worse",
    "worst",
    "long",
    "short",
    "tall",
    "high",
    "low",
    "deep",
    "dark",
    "light",
    "pale",
    "black",
    "white",
    "red",
    "blue",
    "green",
    "gray",
    "grey",
    "brown",
    "purple",
    "yellow",
    "crimson",
    "golden",
    "silver",
    "cold",
    "hot",
    "warm",
    "cool",
    "wet",
    "dry",
    "strong",
    "weak",
    "huge",
    "tiny",
    "giant",
    "massive",
    "vast",
    "entire",
    "whole",
    "single",
    "double",
    "same",
    "other",
    "own",
    "next",
    "last",
    "first",
    "second",
    "third",
    "final",
    "top",
    "main",
    "real",
    "true",
    "false",
    "mere",
    "full",
    "empty",
    "open",
    "strange",
    "odd",
    "simple",
    "plain",
    "narrow",
    "wide",
    "thick",
    "thin",
    "heavy",
    "sharp",
    "soft",
    "hard",
    "loud",
    "quiet",
    "silent",
    "violent",
    "quick",
    "fast",
    "slow",
    "rich",
    "poor",
    "clean",
    "clear",
    "bright",
    "faint",
    "fresh",
    "fierce",
    "fiery",
    "angry",
    "calm",
    "busy",
    "tired",
    "sad",
    "happy",
    "proud",
    "brave",
    "wild",
    "rare",
    "common",
    "normal",
    "usual",
    "ordinary",
    "special",
    "royal",
    "ancient",
    "modern",
    "distant",
    "certain",
    "various",
    "different",
    "important",
    "permanent",
    "sudden",
    "broken",
    "hidden",
    "frozen",
    "wooden",
    "stone",
    "iron",
    "extra",
    "spare",
    "several",
    "gentle",
    "rough",
    "smooth",
    "slim",
    "lean",
    "stern",
    "grim",
    "bitter",
    "sweet",
    "shiny",
    "dusty",
    "rusty",
    "bloody",
    "dirty",
    "muddy",
    "chubby",
    "skinny",
    "hollow",
    "solid",
    "shallow",
    "steep",
    "crisp",
    "stiff",
    "loose",
    "tight",
    "slight",
    "steady",
    "eerie",
    "pretty",
    "ugly",
    "polite",
    "proper",
    "local",
    "foreign",
    "noble",
    "humble",
    "lazy",
    "sleepy",
    "hungry",
    "clever",
    "stupid",
    "smart",
    "wise",
    "evil",
    "holy",
    "ragged",
    "jagged",
    "crooked",
    "sturdy",
    "curious",
    "careful",
    "total",
    "brutal",
    "lethal",
    "fatal",
];

const NUMBERS: [&str; 34] = [
    "zero",
    "one",
    "two",
    "three",
    "four",
    "five",
    "six",
    "seven",
    "eight",
    "nine",
    "ten",
    "eleven",
    "twelve",
    "thirteen",
    "fourteen",
    "fifteen",
    "sixteen",
    "seventeen",
    "eighteen",
    "nineteen",
    "twenty",
    "thirty",
    "forty",
    "fifty",
    "sixty",
    "seventy",
    "eighty",
    "ninety",
    "hundred",
    "thousand",
    "million",
    "billion",
    "dozen",
    "half",
];

/// Which of the parts of something: *"the second half"*, *"the last part"*.
const WHICH: [&str; 12] = [
    "first", "second", "third", "fourth", "last", "next", "other", "latter", "top", "bottom",
    "front", "back",
];

/// When, said without a preposition: *"that evening | people came out"*.
const TIMES_OF_DAY: [&str; 10] = [
    "today",
    "tonight",
    "yesterday",
    "tomorrow",
    "morning",
    "noon",
    "afternoon",
    "evening",
    "night",
    "day",
];

/// What a number after it numbers: *"Chapter 12"*.
const NUMBERED: [&str; 14] = [
    "level", "rank", "chapter", "grade", "stage", "tier", "floor", "number", "no", "page", "part",
    "phase", "room", "age",
];

const UNITS: [&str; 33] = [
    "second",
    "seconds",
    "minute",
    "minutes",
    "hour",
    "hours",
    "day",
    "days",
    "night",
    "nights",
    "week",
    "weeks",
    "month",
    "months",
    "year",
    "years",
    "decade",
    "decades",
    "century",
    "centuries",
    "moment",
    "moments",
    "times",
    "meter",
    "meters",
    "metres",
    "feet",
    "foot",
    "inch",
    "inches",
    "miles",
    "kilometers",
    "steps",
];

/// Words that finish a measurement: *"two weeks later"*.
const AFTER_A_MEASURE: [&str; 14] = [
    "later", "ago", "early", "earlier", "old", "away", "long", "tall", "high", "wide", "deep",
    "straight", "before", "left",
];

const TITLES: [&str; 26] = [
    "mr",
    "mrs",
    "ms",
    "dr",
    "sir",
    "lord",
    "lady",
    "king",
    "queen",
    "prince",
    "princess",
    "master",
    "mistress",
    "professor",
    "captain",
    "commander",
    "general",
    "elder",
    "uncle",
    "aunt",
    "brother",
    "sister",
    "saint",
    "duke",
    "count",
    "baron",
];

#[cfg(test)]
mod tests {
    use super::*;

    /// The places a line can be parted, cheapest first.
    fn best(line: &str) -> String {
        let script = Script::new(line);
        let costs = script.costs();
        let at = (0..script.len() - 1)
            .min_by(|a, b| costs[*a].total_cmp(&costs[*b]))
            .expect("more than one word");
        format!(
            "{} | {}",
            script.said(0..at + 1),
            script.said(at + 1..script.len())
        )
    }

    /// What it costs to part a line at the bar.
    fn at_the_bar(line: &str) -> f64 {
        let (before, after) = line.split_once(" | ").expect("a bar");
        let script = Script::new(&format!("{before} {after}"));
        script.costs()[Script::new(before).len() - 1]
    }

    /// The point of the module: these are held together, and each was a place
    /// the lists of words before it let a caption end.
    #[test]
    fn what_belongs_together_costs_more_than_an_ordinary_break() {
        for line in [
            // Quantities and what they count.
            "she fed the goats three times | a day",
            "they waited twenty | minutes for the ferry",
            "he came back two weeks | later",
            "the night | before the harbour feast",
            "they had eaten three days | before",
            "a wall forty feet | high",
            "the lift stopped at floor | 9 again",
            // Names and titles.
            "the letter was for Captain | Orrin",
            "nobody had seen Mara | Venn since spring",
            "the keeper of the House | of Glass",
            // An article, a determiner or a possessive and its noun.
            "she opened the | door",
            "he took every | coin",
            "it was the baker's | boat",
            "she closed her | eyes",
            // A verb and the small words that finish it.
            "the lamp had | gone out",
            "she couldn't | hear them",
            "the old bridge broke | down",
            // A word and the one it leans on.
            "it was very | late",
            "the last enormous | table",
            "they | knew",
            "he waited with | the others",
            "nobody had seen | it since",
            "nobody had seen | it.",
            "when it | moved she ran",
            // What an article began, up to its verb.
            "a tired harbour | master came in",
            "she kept her winter | coat",
            "a broken harbour | lamp",
            "the baker's youngest | son",
            // *"That"* and what it is about to say.
            "a door that | never shut",
            "she swore that | without a boat they were lost",
            "all | the others",
            // A number to its end, and a verb to its last word.
            "one hundred | and six",
            "they called her | over for supper",
            "nobody could find | out what it was",
            "he held | up a lamp",
            "five silver | coins a week",
            "they called him the | \"keeper\"",
            // A mark that was typed on its own.
            "she called for Orrin | !",
            // A noun that ends like a verb.
            "a grey winter | morning on the quay",
            "they cut the boat's river | speed by half",
            "they lit the wedding | lanterns early",
            // Two words that are one: of place, of cause, of measure.
            "she sat with her brother alongside | the stove",
            "the roof held thanks | to the new beams",
            "it was two point | five miles to the ferry",
            "a loaf cost one copper coin | per person",
            "they had an hour | left before the tide",
            "he owed her six silver coins | a month",
            "the queue was up | to ninety people",
            "there were hundreds | of gulls",
            "he carried the last | of the flour",
            // Two things said of one, a comma between them.
            "she wore a plain, | heavy coat",
            "the road was a long, winding | track",
            "rough, | cold stones underfoot",
            // What a preposition or a verb began.
            "with wet winter | grass on the step",
            "he sold extra | blankets at the door",
            "then temple | bells rang",
            // A word that says how near, how far or how straight.
            "the cart rolled right | into the pond",
            "they were halfway | across the river",
            // The end of a verb, with a preposition after it.
            "the cat slipped | inside through the coal hatch",
            "she turned | around to the window",
            "he tried it | again",
            "she let him | sleep",
            "nobody | answered him",
            "there | was a lamp in the hall",
            "the crate got | smashed on the quay",
            // Names, joined and given.
            "a boat called | Marigold",
            "the second | and third houses",
            "she ate half | the loaf",
            "she sold half | of the loaves",
            "part | of the wall was down",
        ] {
            assert!(at_the_bar(line) > ORDINARY, "{line}: {}", at_the_bar(line));
        }
    }

    /// And these are where a reader breathes, so they cost less.
    #[test]
    fn where_a_phrase_begins_is_cheaper_than_an_ordinary_break() {
        for line in [
            "the rain stopped | and the birds came back",
            "she knew the man | who had written it",
            "they rowed all night | because the wind had died",
            "the gate opened | when he spoke",
            "a single candle burned | in the window",
            "the whole village | was asleep",
            "by the time | she turned round",
            "he sat down | and waited",
            "she ran | down the stairs",
            "the note said | \"come alone\"",
            "she knew | it was late",
            "she knew | it moved",
            "the tired harbour master | came in",
            "a big round face | fills his window",
            "with that | he turned and left",
            "what nobody saw was | that it had moved",
            "they stayed in | instead of rowing home",
            "she turned around | to the window",
            "the cat slipped inside | through the coal hatch",
            "she paid a farmer | six coins",
            "he was the last | to leave",
            // How often is not how long before.
            "she fed the goats three times a day | before the frost came",
            "she sold two loaves a week | before the bridge was mended",
            "he slept all day | before the harbour feast",
        ] {
            assert!(at_the_bar(line) < ORDINARY, "{line}: {}", at_the_bar(line));
        }
    }

    #[test]
    fn a_line_is_parted_where_it_would_be_said() {
        assert_eq!(
            best("the ferry crossed the lake while the town slept"),
            "the ferry crossed the lake | while the town slept"
        );
        assert_eq!(
            best("She counted to ten, then opened the door"),
            "She counted to ten, | then opened the door"
        );
        assert_eq!(
            best("Nobody spoke. The clock went on."),
            "Nobody spoke. | The clock went on."
        );
    }

    /// *"no one"* does not count anybody, and *"her"* with nothing after it
    /// owns nothing.
    #[test]
    fn a_small_word_with_nothing_to_hold_holds_nothing() {
        assert!(at_the_bar("he told her | that it was over") <= ORDINARY);
        assert!(at_the_bar("no one | in the room laughed") <= ORDINARY);
        assert!(at_the_bar("the room he came in | and left by") < ORDINARY);
        // Which half, and not how much.
        assert!(at_the_bar("the second half | of the harvest supper") <= ORDINARY);
        assert!(at_the_bar("the last part | of the bridge") <= ORDINARY);
    }

    /// *"And"* begins a clause, or it joins two of a kind; the second holds the
    /// two of them closer.
    #[test]
    fn two_of_a_kind_are_closer_than_two_clauses() {
        for line in [
            "the ferry left with Orrin | and Mave",
            "the children came in laughing | and shouting",
            "she had washed | and folded everything",
            "he worked slowly | and carefully",
        ] {
            assert_eq!(at_the_bar(line), ORDINARY, "{line}");
        }
        assert_eq!(at_the_bar("the rain stopped | and nobody noticed"), CLAUSE);
    }

    /// The word before *"to"* may hold a number up to it, or a lamp.
    #[test]
    fn up_belongs_to_the_verb_when_the_verb_holds_something() {
        assert_eq!(at_the_bar("it ran up | to sixty hours"), BOUND);
        for line in [
            "he brought the count up | to sixty",
            "she held it up | to ten of them",
        ] {
            assert!(at_the_bar(line) <= ORDINARY, "{line}");
        }
    }

    #[test]
    fn a_shout_is_not_a_name() {
        assert_eq!(at_the_bar("THE DOOR SLAMMED | SHUT BEHIND THEM"), ORDINARY);
    }

    #[test]
    fn hindi_is_parted_by_its_own_words() {
        for (line, cost) in [
            ("बारिश रुक गई। | सब चुप थे", STOP),
            ("दरवाज़ा खुला | और बारिश अंदर आ गई", CLAUSE),
            ("वह पुराने मकान | की खिड़की पर था", FUSED),
            // A title and its name, written out or shortened.
            ("घाट पर श्रीमती | वर्मा खड़ी थीं", FUSED),
            ("कल डॉ. | वर्मा नहीं आए", FUSED),
            // A number, a share, an owner; and a word that only stresses one.
            ("घर में सिर्फ़ तीन | दिन का आटा था", BOUND),
            ("शोर सुनकर सारे | पहरेदार दौड़े", BOUND),
            ("उस शाम उसकी | बहन लौट आई", BOUND),
            ("पानी में कुछ ही | पलों में बर्फ़ जम गई", BOUND),
            ("सड़क पर एक भी | आदमी नहीं था", BOUND),
            ("मंदिर तीन सौ साल | पुराना था", BOUND),
            ("यह बात दस साल | पहले की है", BOUND),
            // What a verb is still to come for.
            ("दरवाज़ा खुला देखकर वह | लौट गया", TIED),
            ("किसान कल नहीं | आया", TIED),
            ("हवा इतनी | तेज़ थी", TIED),
            ("लड़का सड़क पर वह | फिर कभी नहीं दिखा", TIED),
            // And what a noun is.
            ("नाव पुराने | पुल के नीचे थी", LEANING),
            // A word that ends the line or carries a mark waits for nothing.
            ("यह चिट्ठी उसकी, | मेरी नहीं", MARK),
            // *On* leans on the word before it, and *but* opens a clause.
            ("बिल्ली छत | पर बैठी थी", FUSED),
            ("बिल्ली छत पर | बैठी थी", ORDINARY),
            ("घंटी बजी थी | पर कोई नहीं आया", CLAUSE),
            ("घंटी बजी थी पर | कोई नहीं आया", BOUND),
            ("घंटी बजी, | पर कोई नहीं आया", MARK),
            ("घंटी बजी, पर | कोई नहीं आया", BOUND),
            // *If* and its answer.
            ("अगर घंटी न बजती | तो सब सोते रहते", CLAUSE),
            ("अगर तुम | तो जानते हो", TIED),
        ] {
            assert!(
                (at_the_bar(line) - cost).abs() < 1e-9,
                "{line}: {}",
                at_the_bar(line)
            );
        }
    }

    #[test]
    fn a_dash_between_two_words_is_a_place_to_break() {
        let script = Script::new("She  stopped—and\nthen the lamp went out.");
        assert_eq!(script.text(), "She stopped—and then the lamp went out.");
        assert_eq!(script.words()[..3], ["She", "stopped—", "and"]);
        assert_eq!(script.said(0..2), "She stopped—");
        assert_eq!(script.said(1..4), "stopped—and then");
        assert!(script.is_joined(2) && !script.is_joined(1) && !script.is_joined(3));
        assert_eq!(
            (script.token(1), script.token(2), script.token(3)),
            (1, 1, 2)
        );
        assert_eq!(script.tokens(), 7);
        assert_eq!(script.costs()[1], MARK);
        assert_eq!(
            Script::new("Wait...what was that?").words()[..2],
            ["Wait...", "what"]
        );
        assert_eq!(
            Script::new("He ran--she did not").words()[..3],
            ["He", "ran--", "she"]
        );
        // And one that was typed without its space.
        for (text, words) in [
            ("It was over.Nobody spoke.", "It was over. Nobody spoke."),
            ("He froze.\"Who is it?\"", "He froze. \"Who is it?\""),
            ("\"Run!\"She did.", "\"Run!\" She did."),
            ("\"Stay here.\"He left.", "\"Stay here.\" He left."),
            ("“Run!”She did.", "“Run!” She did."),
            ("He froze.“Who is it?”", "He froze. “Who is it?”"),
            ("\"No—\"\"Yes,\" she said.", "\"No—\" \"Yes,\" she said."),
            (
                "“Not that—”“Yes,” she said.",
                "“Not that—” “Yes,” she said.",
            ),
            ("बारिश रुक गई।सब चुप थे", "बारिश रुक गई। सब चुप थे"),
        ] {
            let script = Script::new(text);
            assert_eq!(script.words().join(" "), words);
            assert_eq!(script.text(), words, "read with the space it needs");
            assert_eq!(script.tokens(), text.split_whitespace().count());
        }
    }

    /// And these are one word each.
    #[test]
    fn a_hyphen_a_stutter_and_a_range_are_not_broken() {
        for word in [
            "well-known",
            "W—what",
            "10–15",
            "ten-year-old",
            "J.K.",
            "U.S.",
            "3.5km",
            "e.g.",
            "Mt.Orrin",
            "—and",
            "stopped—",
            "3.14",
            "\"No—\"",
        ] {
            assert_eq!(Script::new(word).words(), [word]);
        }
        assert!(Script::new(" \n\t ").is_empty());
        assert_eq!(Script::new("").tokens(), 0);
    }

    /// A word nothing is known about is an ordinary break, whatever it is
    /// written in, and nothing here panics on it.
    #[test]
    fn any_text_at_all_has_a_cost() {
        for line in [
            "",
            "—",
            "... ...",
            "' '",
            "s' 's",
            "日本 語",
            "🙂 🙂 🙂",
            "A a A",
            "१२ १३",
        ] {
            let script = Script::new(line);
            let costs = script.costs();
            assert_eq!(costs.len(), script.len());
            assert!(
                costs.iter().all(|cost| (STOP..=FUSED).contains(cost)),
                "{line}: {costs:?}"
            );
        }
    }

    /// Every letter one wide and a space one, on a line `chars` long.
    fn typewriter(script: &Script, chars: usize) -> Widths {
        let one = 1.0 / f64::from(u32::try_from(chars).expect("a line"));
        Widths::new(script, one, |word| {
            one * f64::from(u32::try_from(word.chars().count()).expect("a word"))
        })
    }

    /// Room for so many characters on one line, with no clock.
    fn room(chars: usize) -> Room<'static> {
        Room {
            words: usize::MAX,
            chars,
            over: 0,
            lines: None,
            least: 0.0,
            strict: false,
            voices: None,
        }
    }

    /// Cut a line as if a second went by with every word.
    fn cut(script: &Script, room: &Room<'_>, pauses: &[f64]) -> Vec<String> {
        let at = |more: usize| -> Vec<f64> {
            (0..script.len())
                .map(|word| f64::from(u32::try_from(word + more).expect("a word")))
                .collect()
        };
        script
            .cut(
                room,
                &Said {
                    begins: &at(0),
                    gone: &at(1),
                    pauses,
                },
            )
            .into_iter()
            .map(|cue| script.said(cue).to_owned())
            .collect()
    }

    /// One line when the words fit on one, two when they need two, and an
    /// answer that says so when they do not fit at all.
    #[test]
    fn a_phrase_is_set_on_as_few_lines_as_hold_it() {
        let script = Script::new("The old bridge fell while the whole town slept");
        let all = 0..script.len();
        let one = script.set(all.clone(), 2, &typewriter(&script, 50));
        assert_eq!(one.expect("it fits").breaks, [0usize; 0]);
        let two = script.set(all.clone(), 2, &typewriter(&script, 30));
        assert_eq!(two.expect("it fits on two").breaks, [4]);
        assert_eq!(script.set(all.clone(), 1, &typewriter(&script, 30)), None);
        assert_eq!(script.set(all, 2, &typewriter(&script, 10)), None);
    }

    /// Two lines part where the phrase does, not where the width runs out —
    /// and with nothing to choose between two places, in the middle.
    #[test]
    fn two_lines_part_where_the_phrase_does() {
        for (line, chars, breaks) in [
            // By width alone, *"…in the old | harbour…"*, one word on.
            (
                "She left the letter in the old harbour tavern by the door",
                46,
                4,
            ),
            (
                "They had been waiting twenty minutes for the last ferry home",
                44,
                6,
            ),
            ("copper copper copper copper copper copper", 30, 3),
            // Not *"Soon,"* by itself on a line.
            ("Soon, the second half of the harvest supper began.", 46, 4),
            // A sentence that ends on the first line, and the price of it.
            (
                "Nobody said a word. Then the lamp by the door went out",
                38,
                4,
            ),
        ] {
            let script = Script::new(line);
            let widths = typewriter(&script, chars);
            let set = script.onto(0..script.len(), 2, &widths).expect("it fits");
            assert_eq!(set.breaks, [breaks], "{line}");
            // The price it was given is the price it is read at, and no other
            // way of putting it on two lines is cheaper.
            let read = |at: usize| script.reads(0..script.len(), &[at], &widths);
            assert!((read(breaks) - set.cost).abs() < 1e-9);
            for at in 1..script.len() {
                assert!(read(at) >= set.cost - 1e-9, "{line} at {at}");
            }
        }
    }

    /// The reader that times the words puts a comma's pause one word late as
    /// often as not. It is the comma's all the same.
    #[test]
    fn a_pause_heard_a_word_after_a_comma_is_the_commas() {
        let script = Script::new("When the ferry stopped, Orrin walked down the ramp alone.");
        let mut pauses = vec![0.0; script.len()];
        pauses[4] = 0.4;
        let room = Room {
            over: 4,
            ..room(30)
        };
        assert_eq!(
            cut(&script, &room, &pauses),
            [
                "When the ferry stopped,",
                "Orrin walked down the ramp alone."
            ]
        );
    }

    /// A few words left over at the end of a sentence are gone before they are
    /// read.
    #[test]
    fn a_sentence_does_not_end_on_a_scrap() {
        let script =
            Script::new("She waited by the gate in the grey winter rain until it was done.");
        let widths = typewriter(&script, 30);
        let room = Room {
            lines: Some((2, &widths)),
            ..room(60)
        };
        assert_eq!(
            cut(&script, &room, &[]),
            [
                "She waited by the gate",
                "in the grey winter rain until it was done."
            ]
        );
    }

    /// *"Nobody spoke a word. A cold wind / came in…"*: a line that begins a
    /// sentence and leaves it for the next is worse than one cue more.
    #[test]
    fn a_sentence_does_not_begin_at_the_end_of_a_line() {
        let script =
            Script::new("Nobody spoke a word. A cold wind came in through the broken window.");
        let widths = typewriter(&script, 34);
        let room = Room {
            lines: Some((2, &widths)),
            ..room(68)
        };
        assert_eq!(
            cut(&script, &room, &[]),
            [
                "Nobody spoke a word.",
                "A cold wind came in through the broken window."
            ]
        );
    }

    /// A stop in the voice is a place to part, wherever the words are — and
    /// the space between two words is not a stop.
    #[test]
    fn a_line_is_parted_where_the_voice_stops() {
        let script = Script::new("copper timber copper timber copper timber copper");
        let breath_after = |word: usize, seconds: f64| {
            let mut pauses = vec![0.0; script.len()];
            pauses[word] = seconds;
            cut(&script, &room(36), &pauses)
        };
        assert_eq!(breath_after(1, 0.4)[0], "copper timber");
        assert_eq!(
            breath_after(4, 0.4)[0],
            "copper timber copper timber copper"
        );
        assert_eq!(breath_after(1, 0.05), breath_after(4, 0.05));
    }

    /// Whatever the words, the look and the clock, every word is in one cue
    /// and in its place, and a cue read by itself is the words it was cut
    /// from: the renderer has only the cue.
    #[test]
    fn every_word_is_in_one_cue_and_in_its_place() {
        let words = [
            "the",
            "Orrin",
            "stopped—and",
            "it.",
            "three",
            "times",
            "a",
            "day,",
            "\"Run!\"",
            "over.Nobody",
            "wait...what",
            "और",
            "घर",
            "of",
            "twenty-one",
            "she",
            "—",
            "said",
            "\"No,",
            "lantern\"",
            "10–15",
            "W—what",
        ];
        let mut state = 0x9e37_79b9_7f4a_7c15_u64;
        let mut draw = |below: usize| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            usize::try_from(state % u64::try_from(below).expect("small")).expect("small")
        };
        for _ in 0..2000 {
            let line: Vec<&str> = (0..1 + draw(30))
                .map(|_| words[draw(words.len())])
                .collect();
            let script = Script::new(&line.join(" "));
            let widths = typewriter(&script, 12 + draw(40));
            let voices: Vec<bool> = (0..script.len()).map(|_| draw(4) == 0).collect();
            let room = Room {
                words: 2 + draw(18),
                chars: 10 + draw(70),
                over: draw(5),
                lines: [None, Some((1 + draw(2), &widths))][draw(2)],
                least: [0.0, 1.0, 3.0][draw(3)],
                strict: draw(2) == 0,
                voices: [None, Some(&voices[..])][draw(2)],
            };
            let at: Vec<f64> = (0..=script.len())
                .map(|word| 0.4 * f64::from(u32::try_from(word).expect("a word")))
                .collect();
            let cues = script.cut(
                &room,
                &Said {
                    begins: &at[..script.len()],
                    gone: &at[1..],
                    pauses: &[],
                },
            );
            assert_eq!(cues.first().map(|cue| cue.start), Some(0));
            assert_eq!(cues.last().map(|cue| cue.end), Some(script.len()));
            assert!(cues.windows(2).all(|pair| pair[0].end == pair[1].start));
            for cue in cues {
                assert!(!cue.is_empty());
                let alone = Script::new(script.said(cue.clone()));
                assert_eq!(alone.words(), script.words()[cue.clone()], "{line:?}");
                if let Some(voices) = room.voices {
                    assert!(
                        voices[cue.clone()]
                            .iter()
                            .all(|own| *own == voices[cue.start])
                    );
                }
            }
        }
    }
}
