//! What the story says happens on a cut of a Recap film (D-249, D-254).
//!
//! Nearly always nothing, and two things that matter:
//!
//! - **time has passed, or the story is somewhere else** — the cut is given
//!   time too ([`crate::transition`]);
//! - **a blow lands** — the camera lands with it ([`crate::direct`]).
//!
//! No word says so by itself. Time is a phrase that opens the line (*"three
//! weeks later"*, not *"you have three weeks"* and not *"a ten-year-old"*), or
//! that the line before broke off on. A blow needs two of three witnesses that
//! do not know of each other: a sound (*"Crack!"*), force that does something to
//! a thing (*"split the door in two"*, not *"split into groups"*, not *"would
//! have split"*), and the picture itself. And it is told of as the cut lands.
//!
//! The strongest blows go first and no two are closer than [`APART`]: a fight in
//! which every scene is a blow would have none that is felt.
//!
//! Pure, and decided from the script and the pictures before anything is
//! rendered: the same film has the same accents whatever order it renders in.

use crate::hash::fnv1a_fields;
use crate::hindi;
use crate::look::VisualMood;
use crate::phrase::inside_a_number;

/// The fewest scenes from one blow to the next.
pub const APART: usize = 5;

/// The shortest shots, in estimated seconds, with room for an accent and for
/// looking at the picture after it.
const LEAST_TO_SETTLE: f64 = 2.0;
/// See [`LEAST_TO_SETTLE`].
const LEAST_TO_DISSOLVE: f64 = 2.5;

/// What a passage has to weigh to be shown. *"Meanwhile"* alone does not.
const LEAST_PASSAGE: f64 = 1.2;

/// How long after the cut a blow may be told of, in estimated seconds. The push
/// is on the cut, and must not be over before anything is struck.
const LATEST_BLOW: f64 = 1.2;

/// What happens on the cut into a scene.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Accent {
    /// Time has passed, or the story has gone elsewhere.
    Passage,
    /// A blow lands.
    Blow,
}

impl Accent {
    /// A short stable name, for the log.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Accent::Passage => "passage",
            Accent::Blow => "blow",
        }
    }
}

/// What the chooser knows of a scene before it is rendered.
#[derive(Debug, Clone, Copy)]
pub struct Moment<'a> {
    /// Its narration.
    pub text: &'a str,
    /// How long it will last, estimated from its narration.
    pub seconds: f64,
    /// What the kit saw in the picture, where that says something about this
    /// scene ([`crate::look::telling`]); [`VisualMood::Normal`] without a kit.
    pub mood: VisualMood,
    /// Whether the picture has words to read: lettering, a status window, a
    /// speech bubble. It is kept still.
    pub to_read: bool,
    /// A stable seed for the scene.
    pub seed: u64,
}

/// An accent, and why it was given.
#[derive(Debug, Clone, PartialEq)]
pub struct Chosen {
    /// Which.
    pub accent: Accent,
    /// What was found, for the log.
    pub because: Vec<&'static str>,
    /// How strong the case is, against its neighbours'.
    pub weight: f64,
}

/// The accents of a film, one place for each scene and nearly all empty.
#[must_use]
pub fn plan(film: &[Moment]) -> Vec<Option<Chosen>> {
    // Every passage of time, where nothing stronger is said.
    let mut plan: Vec<Option<Chosen>> = vec![None; film.len()];
    let mut blows: Vec<(usize, Chosen)> = Vec::new();
    for at in 1..film.len() {
        let passage = passage_case(film[at], film[at - 1]);
        let least = passage.as_ref().map_or(0.0, |passage| passage.weight);
        let blow = blow_case(film[at], film[at - 1]).filter(|blow| blow.weight >= least);
        blows.extend(blow.map(|blow| (at, blow)));
        plan[at] = passage;
    }
    // Two blows of one weight are told apart by their scenes' own seeds, not by
    // their places, or a chapter of equal ones would beat every fifth scene.
    let lot = |at: usize| fnv1a_fields(&[b"accent-v1", &film[at].seed.to_le_bytes()]);
    blows.sort_by(|(a, one), (b, other)| {
        (other.weight.total_cmp(&one.weight))
            .then_with(|| lot(*a).cmp(&lot(*b)))
            .then_with(|| a.cmp(b))
    });
    for (at, chosen) in blows {
        let near = at.saturating_sub(APART - 1)..(at + APART).min(film.len());
        let a_blow = |near: &Option<Chosen>| {
            near.as_ref()
                .is_some_and(|other| other.accent == Accent::Blow)
        };
        if !plan[near].iter().any(a_blow) {
            plan[at] = Some(chosen);
        }
    }
    plan
}

/// How strongly a line opens by saying that time has passed or that the story is
/// elsewhere, and which, with the words it says it in; after the line before,
/// which may have broken off on it.
fn passes(text: &str, before: &str) -> Option<((f64, &'static str), Vec<Word>)> {
    // "…and she locked the gate. The next morning," and the next picture is
    // that morning.
    let led_in = left_open(before).map(|open| format!("{open} {text}"));
    let opens = |text: &str| {
        let words = read(text);
        let in_hindi = || Some((hindi::opens_on_time_passed(text)?, LATER));
        Some((passage(&words).or_else(in_hindi)?, words))
    };
    led_in.as_deref().and_then(opens).or_else(|| opens(text))
}

/// Whether a line opens on another time or another place, for the Story camera
/// (D-259).
///
/// It asks for less than the Recap camera does, because it has less to show for
/// it: *"meanwhile"*, *"later,"* and *"after school"* are each a change of
/// picture that goes across.
pub(crate) fn moves_on(text: &str, before: &str) -> Option<Elsewhen> {
    if let Some(((weight, why), _)) = passes(text, before) {
        let first = text.trim_start_matches(|c: char| !c.is_alphanumeric());
        let meanwhile = first
            .get(..9)
            .is_some_and(|word| word.eq_ignore_ascii_case("meanwhile"));
        return Some(match why {
            LATER if weight >= 1.6 => Elsewhen::LongAfter(weight),
            LATER if !meanwhile => Elsewhen::Later,
            _ => Elsewhen::Elsewhere,
        });
    }
    let words = read(text);
    let own = &words[words.iter().take_while(|w| among(LEADS, &w.text)).count()..];
    if own.first().is_none_or(|word| word.quoted) {
        return hindi::opens_elsewhere(text).then_some(Elsewhen::Elsewhere);
    }
    let line = Line(own);
    let ends = |at: usize| own.get(at).is_some_and(|word| word.mark >= Mark::Comma);
    let later =
        (line.is(0, "later") && ends(0)) || (line.is(0, "soon") && line.is(1, "after") && ends(1));
    let after = line.is(0, "after")
        && line.is(
            line.past(1, "the"),
            "school class work dinner lunch breakfast practice meeting",
        );
    let part = line.is(0, "in") && line.is(1, "the") && line.is(2, PARTS_OF_A_DAY) && ends(2);
    let side = line.is(0, "on over")
        && line.is(line.past(1, "the"), "other")
        && line.is(line.past(1, "the") + 1, "side end");
    // *At the same time, across the bay*, and not *at the same time, he sat down*.
    let same_time = line.is(0, "at")
        && line.is(2, "same")
        && line.is(3, "time")
        && ends(3)
        && line.is(4, "in at on across over far back near");
    if side || same_time || hindi::opens_elsewhere(text) {
        return Some(Elsewhen::Elsewhere);
    }
    (later || after || part).then_some(Elsewhen::Later)
}

/// See [`moves_on`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Elsewhen {
    /// A day or more has gone by, and how long on the scale of [`span`].
    LongAfter(f64),
    /// The story is somewhere else.
    Elsewhere,
    /// It is where it was, or near it, a little later.
    Later,
}

fn passage_case(scene: Moment, before: Moment) -> Option<Chosen> {
    if scene.seconds < LEAST_TO_DISSOLVE || before.seconds < LEAST_TO_SETTLE {
        return None;
    }
    let ((mut weight, why), words) = passes(scene.text, before.text)?;
    let mut because = vec![why];
    if why != ELSEWHERE && names_a_place(&words) {
        weight += 0.4;
        because.push("in another place");
    }
    // A picture to read is still changing while the viewer would start to.
    if scene.to_read {
        weight -= 0.5;
    }
    (weight >= LEAST_PASSAGE - 1e-9).then_some(Chosen {
        accent: Accent::Passage,
        because,
        weight,
    })
}

fn blow_case(scene: Moment, before: Moment) -> Option<Chosen> {
    if scene.to_read || scene.seconds < LEAST_TO_SETTLE {
        return None;
    }
    let said = blow(scene.text);
    // "He raised his hand. Crack!" and the next picture is the crack.
    let led_in = ends_on_a_sound(before.text);
    let first = [said.sound, said.force]
        .into_iter()
        .flatten()
        .reduce(f64::min);
    let told = if led_in { 0.0 } else { first? } * scene.seconds;
    if told > LATEST_BLOW {
        return None;
    }
    let mut because = Vec::new();
    if led_in || said.sound.is_some() {
        because.push("a sound");
    }
    if said.force.is_some() {
        because.push("force");
    }
    if scene.mood == VisualMood::Impact {
        because.push("the picture");
    }
    if because.len() < 2 {
        return None;
    }
    #[allow(clippy::cast_precision_loss)]
    let mut weight = because.len() as f64 + 0.4 * (1.0 - told / LATEST_BLOW);
    // The first blow of a fight is the one that is felt.
    if before.mood != VisualMood::Impact {
        weight += 0.3;
    }
    Some(Chosen {
        accent: Accent::Blow,
        because,
        weight,
    })
}

/// What follows a word, from nothing to the end of a shouted sentence.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Mark {
    Nothing,
    Comma,
    Dash,
    Stop,
    Loud,
}

/// A word of narration as this module reads it.
#[derive(Debug)]
pub(crate) struct Word {
    /// The byte of the line it begins at.
    pub(crate) at: usize,
    /// In lower case, with a plain apostrophe.
    pub(crate) text: String,
    /// A name: written with a capital its place in the sentence does not
    /// explain. *Iron Slam* is a spell, and nothing has slammed.
    pub(crate) named: bool,
    /// Somebody is saying it, so it is talk of a thing and not the thing.
    pub(crate) quoted: bool,
    /// It opens its sentence.
    pub(crate) first: bool,
    /// What comes after it.
    pub(crate) mark: Mark,
}

/// The bytes of the word `text` opens with, none if it opens with no word. A
/// hyphen or an apostrophe between letters is part of it.
fn word_length(text: &str) -> usize {
    let mut long = 0;
    let mut chars = text.char_indices().peekable();
    while let Some((at, c)) = chars.next() {
        let joins = matches!(c, '-' | '\'' | '\u{2019}')
            && long > 0
            && chars.peek().is_some_and(|(_, next)| next.is_alphanumeric());
        if !c.is_alphanumeric() && !joins {
            break;
        }
        long = at + c.len_utf8();
    }
    long
}

/// The words of a line, in order.
pub(crate) fn read(text: &str) -> Vec<Word> {
    let mut words: Vec<Word> = Vec::new();
    let (mut first, mut quoted, mut opened) = (true, false, false);
    let mut rest = text;
    while let Some(c) = rest.chars().next() {
        let long = word_length(rest);
        if long > 0 {
            let own = rest[..long].replace('\u{2019}', "'");
            let shouted = own.len() > 1 && !own.chars().any(char::is_lowercase);
            let i = own == "I" || own.starts_with("I'");
            words.push(Word {
                at: text.len() - rest.len(),
                named: c.is_uppercase() && !first && !opened && !shouted && !i,
                text: own.to_lowercase(),
                quoted,
                first,
                mark: Mark::Nothing,
            });
            (first, opened) = (false, false);
            rest = &rest[long..];
            continue;
        }
        let before = &text[..text.len() - rest.len()];
        rest = &rest[c.len_utf8()..];
        if inside_a_number(before, rest) {
            continue;
        }
        match c {
            '"' => {
                quoted = !quoted;
                opened = quoted;
            }
            '\u{201c}' => (quoted, opened) = (true, true),
            '\u{201d}' => quoted = false,
            _ => {}
        }
        let mark = match c {
            ',' | ';' | ':' => Mark::Comma,
            '\u{2014}' | '\u{2013}' | '\u{2026}' | '-' => Mark::Dash,
            '.' | '?' | '\u{0964}' => Mark::Stop,
            '!' => Mark::Loud,
            _ => Mark::Nothing,
        };
        first |= mark >= Mark::Stop;
        if let Some(word) = words.last_mut() {
            word.mark = word.mark.max(mark);
        }
    }
    words
}

/// Whether a word is one of a list, which is written as one string.
pub(crate) fn among(list: &str, word: &str) -> bool {
    list.split_whitespace().any(|own| own == word)
}

/// The first words of a line, asked for by place.
struct Line<'a>(&'a [Word]);

impl Line<'_> {
    fn is(&self, at: usize, list: &str) -> bool {
        self.0.get(at).is_some_and(|word| among(list, &word.text))
    }

    /// One past `at` when the word there is one of these, or `at`.
    fn past(&self, at: usize, list: &str) -> usize {
        at + usize::from(self.is(at, list))
    }

    /// *Two weeks*, *a week and a half*: where the amount of time that starts
    /// at `at` ends, and its longest unit.
    fn amount(&self, mut at: usize) -> (usize, Option<f64>) {
        let mut longest: Option<f64> = None;
        while let Some(word) = self.0.get(at) {
            match span(&word.text) {
                Some(unit) => longest = Some(longest.map_or(unit, |l| l.max(unit))),
                None if is_quantity(&word.text) => {}
                None => break,
            }
            at += 1;
        }
        (at, longest)
    }

    /// *Back in the village*, *back in Lisbon*, *back at camp*. *Back in high
    /// school* and *back in the old days* are when, not where.
    fn goes_back(&self, at: usize) -> bool {
        let a_place = |at: usize| {
            let the = self.is(at, DEFINITE)
                && !self.is(at + 1, "old early good past beginning first last")
                && self.amount(at + 1).1.is_none();
            the || (self.is_a_name(at) && !self.is(at, MONTHS))
        };
        self.is(at, "back")
            && (self.is(at + 1, "at inside aboard home")
                || (self.is(at + 1, "in on") && a_place(at + 2)))
    }

    fn is_a_name(&self, at: usize) -> bool {
        self.0.get(at).is_some_and(|word| word.named)
    }

    /// Whether what happened is told from `at` on: *that night the river
    /// froze*, and not *that night was cold*.
    fn begins_anew(&self, at: usize) -> bool {
        at >= self.0.len() || self.is(at, DEFINITE) || self.is(at, SUBJECTS) || self.is_a_name(at)
    }
}

const MONTHS: &str = "january february march april may june july august september october \
    november december";

/// What stands in front of a thing that is known.
const DEFINITE: &str = "the this that these those my your his her its our their";
/// What a sentence begins with when it is not that.
const SUBJECTS: &str = "i you he she it we they a an one two three all both many some no not \
    even only somebody someone something everybody everyone everything nobody nothing when \
    while as after in at on with";

/// The two reasons given for a passage.
const LATER: &str = "time has passed";
const ELSEWHERE: &str = "the story is elsewhere";

/// Words that may stand in front of a passage of time without being part of it.
const LEADS: &str = "and but so then finally just barely only about nearly almost around \
    roughly exactly even early late";

/// Said of a time still to come, long gone, or that nobody is sure of.
const NOT_GONE_BY: &str = "will would shall ago must should may might tomorrow maybe perhaps";

/// How much time: every word that can stand between it and its unit.
const QUANTITY: &str = "a an one two three four five six seven eight nine ten eleven twelve \
    thirteen fourteen fifteen sixteen seventeen eighteen nineteen twenty thirty forty fifty \
    sixty seventy eighty ninety hundred thousand few several many some couple dozen half \
    another more than of and or full long";

const PARTS_OF_A_DAY: &str = "morning afternoon evening night";
const SEASONS: &str = "winter spring summer autumn fall";

fn is_quantity(word: &str) -> bool {
    word.chars().all(|c| c.is_ascii_digit()) || word.split('-').all(|w| among(QUANTITY, w))
}

/// How long a unit of time is to a story, or `None` for one that passes inside
/// a scene: a moment, a second, ten minutes.
fn span(unit: &str) -> Option<f64> {
    if among("hour hours", unit) {
        Some(1.2)
    } else if among("day night time", unit) {
        Some(1.6)
    } else if among(
        "days nights week weeks fortnight month months season seasons winters summers year \
         years decade decades century centuries generations ages",
        unit,
    ) {
        Some(2.0)
    } else {
        None
    }
}

/// How strongly a line opens by saying that time has passed, or that the story
/// is elsewhere, and which: `None` when it does not.
///
/// Only the opening counts, because the accent is on the cut. A span that is a
/// deadline, an age or a memory does not open a line this way.
fn passage(words: &[Word]) -> Option<(f64, &'static str)> {
    let sentence = first_sentence(words);
    let not_gone_by = |w: &Word| among(NOT_GONE_BY, &w.text) || w.text.ends_with("'ll");
    if sentence.first()?.quoted || sentence.iter().any(not_gone_by) {
        return None;
    }
    let own = &sentence[sentence
        .iter()
        .take_while(|w| among(LEADS, &w.text))
        .count()..];
    let clause = own
        .iter()
        .position(|w| w.mark >= Mark::Comma)
        .map_or(own.len(), |at| at + 1);
    let line = Line(&own[..clause]);

    // *Three days later*; *a year flew by*; *the weeks turned into months*, and
    // not *the day turned into a nightmare*.
    let (end, unit) = line.amount(line.past(0, "the those"));
    if let Some(unit) = unit {
        let verb = line.past(end, "had soon quickly slowly simply");
        let went = line.is(
            verb,
            "flew went slipped rolled crawled dragged blurred turned",
        ) && (line.is(verb + 1, "by past away on")
            || (line.is(verb + 1, "into") && line.amount(verb + 2).1.is_some()));
        if line.is(end, "later") || line.is(verb, "passed") || went {
            return Some((unit, LATER));
        }
    }
    // *After three days of rain*. *After that day*, or after what somebody
    // did, is only what came next, and *after years of practice* is how.
    if line.is(0, "after")
        && line.is(1, QUANTITY)
        && let (_, Some(unit)) = line.amount(1)
        && unit > 1.2
    {
        return Some((unit - 0.2, LATER));
    }
    if line.is(0, "fast-forward") || (line.is(0, "fast") && line.is(1, "forward")) {
        return Some((2.0, LATER));
    }
    // *The next morning*, *by the following week*. *Next week* is a plan.
    let the = line.past(0, "by on before");
    let next = line.past(line.past(the, "the"), "very");
    if line.is(next, "next following") {
        if line.is(next + 1, PARTS_OF_A_DAY) || line.is(next + 1, "day dawn noon") {
            return Some((1.6, LATER));
        }
        if next > the && (line.is(next + 1, "week month year") || line.is(next + 1, SEASONS)) {
            return Some((2.0, LATER));
        }
    }
    // *Over the next few weeks*: a stretch told as one.
    if line.is(0, "over for during through throughout")
        && line.is(1, "the")
        && line.is(2, "next following coming")
        && line.amount(3).1.is_some_and(|unit| unit > 1.2)
    {
        return Some((1.5, LATER));
    }
    // *The night before the wedding*; *winter came early*.
    if line.is(0, "the")
        && (line.is(1, PARTS_OF_A_DAY) || line.is(1, "day"))
        && line.is(2, "before after of")
    {
        return Some((1.6, LATER));
    }
    let turned = line.is(1, "turned") && line.is(2, "to into") && line.is(3, SEASONS);
    let gave_way = line.is(1, "gave") && line.is(2, "way");
    if line.is(0, SEASONS) && (line.is(1, "came arrived returned passed") || turned || gave_way) {
        return Some((2.0, LATER));
    }
    // *That night*, *later that day*, *by dawn*: the same day, more often than
    // not. *That night still haunted him* is a memory, and *at night* is always.
    let that = line.past(0, "later");
    if line.is(that, "that") {
        let part = line.past(that + 1, "same very");
        let part_of_it = line.is(part, PARTS_OF_A_DAY)
            && (that > 0 || own[part].mark >= Mark::Comma || line.begins_anew(part + 1));
        if part_of_it || (that > 0 && line.is(part, "day")) {
            return Some((1.2, LATER));
        }
        if that > 0 && line.is(part, "week month year") {
            return Some((1.7, LATER));
        }
    }
    if (line.is(0, "by at")
        && line.is(
            1,
            "dawn dusk noon midnight nightfall sunset sunrise daybreak",
        ))
        || (line.is(0, "by") && line.is(1, "morning evening"))
    {
        return Some((1.2, LATER));
    }
    if line.is(0, "elsewhere") || (line.is(0, "far miles") && line.is(1, "away")) {
        return Some((1.6, ELSEWHERE));
    }
    if line.goes_back(0) {
        return Some((1.5, ELSEWHERE));
    }
    if line.is(0, "meanwhile") || (line.is(0, "in") && line.is(1, "the") && line.is(2, "meantime"))
    {
        return Some((1.0, LATER));
    }
    None
}

/// The clause a line breaks off on, for the next scene to go on with: *"The next
/// morning,"* of *"She locked the gate. The next morning,"*.
///
/// Only a clause by itself: after *"The next morning we sailed, and"* the story
/// has gone on before the cut. And not a whole line, whose own cut it was.
fn left_open(text: &str) -> Option<&str> {
    let words = read(text);
    let over = words.iter().rposition(|w| w.mark >= Mark::Stop)?;
    let (last, others) = words[over + 1..].split_last()?;
    let by_itself = last.mark > Mark::Nothing && others.iter().all(|w| w.mark == Mark::Nothing);
    (by_itself && !last.quoted).then(|| &text[words[over + 1].at..])
}

fn first_sentence(words: &[Word]) -> &[Word] {
    let end = words.iter().position(|w| w.mark >= Mark::Stop);
    &words[..end.map_or(words.len(), |at| at + 1)]
}

/// Whether the first sentence says where it now is.
fn names_a_place(words: &[Word]) -> bool {
    let line = Line(first_sentence(words));
    (0..line.0.len()).any(|at| {
        line.goes_back(at) || (line.is(at, "deep") && line.is(at + 1, "in inside beneath under"))
    })
}

/// Where in a line a blow is heard and where it is seen to do something, as
/// shares of its words.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Blow {
    sound: Option<f64>,
    force: Option<f64>,
}

/// Whether something is struck or broken in a line, or heard to be.
#[must_use]
pub fn strikes(text: &str) -> bool {
    let said = blow(text);
    said.sound.is_some() || said.force.is_some()
}

fn blow(text: &str) -> Blow {
    let words = read(text);
    #[allow(clippy::cast_precision_loss)]
    let first = |is: fn(&[Word], usize) -> bool| {
        (0..words.len())
            .find(|at| is(&words, *at))
            .map(|at| at as f64 / words.len() as f64)
    };
    Blow {
        sound: first(is_a_sound).or_else(|| hindi::sound_at(text)),
        force: first(is_force).or_else(|| hindi::blow_at(text)),
    }
}

/// The sounds of something hit or broken, not of something clicked. Letters
/// are written once: *Booooom* is *boom* is *bom*.
const SOUNDS: &str = "bom kabom ka-bom bang crack crash slam thud thump wham bam pow kapow \
    whack smack smash thwack crunch snap clang splat";

/// Whether the word at `at` is a sound being made: standing by itself (*"Boom!"*,
/// *"…and crack, the ice gave way"*), or as what something happened *with*.
pub(crate) fn is_a_sound(words: &[Word], at: usize) -> bool {
    let word = &words[at];
    let mut own: Vec<char> = word.text.chars().collect();
    own.dedup();
    if word.quoted || word.named || !among(SOUNDS, &own.into_iter().collect::<String>()) {
        return false;
    }
    if word.first {
        return word.mark >= Mark::Comma;
    }
    let before = &words[at - 1];
    let set_off = before.mark >= Mark::Comma || among("and then", &before.text);
    let with_a = (at.saturating_sub(4)..at.saturating_sub(1))
        .any(|i| words[i].text == "with" && words[i + 1].text == "a");
    (set_off && word.mark >= Mark::Comma) || with_a
}

/// Whether a line's last word is a sound, so that it falls on the next cut.
fn ends_on_a_sound(text: &str) -> bool {
    let words = read(text);
    (words.len() > 1 && is_a_sound(&words, words.len() - 1)) || hindi::ends_on_a_sound(text)
}

/// Verbs of breaking and striking by how they begin, whatever their tense. The
/// thing they are done to is what tells a blow from a figure of speech.
const STRIKES: &str = "shatter smash splinter explod erupt detonat collaps crumbl crash slam \
    shred ruptur toppl blast demolish obliterat pulveri flatten crush pierc slash slic cleav \
    punch kick hurl pummel knock shudder quak buckl stabb ramm";
/// The same, for verbs whose beginning is the beginning of other words.
const STRIKES_WHOLE: &str = "snapped snaps snapping split splits splitting tore torn tearing \
    ripped rips ripping cracked cracks cracking burst bursts struck strikes hit hits shook \
    rocked flung severed";
/// Those of them that say who struck and not what broke.
const STRUCK_BY: &str = "hit struck strikes punch kick knock slash";

/// What a blow is struck with, and how a sentence says it reached somebody.
const WEAPONS: &str = "fist fists punch kick knee elbow boot palm claw claws blade sword spear \
    axe hammer staff arrow bullet fireball lightning tail shoulder";
const LANDS: &str = "met connected landed caught found drove buried planted parked sank";

/// Things a blow can be struck on.
const THINGS: &str = "tree trees trunk log branch wall walls door doors gate gates rock rocks \
    boulder boulders stone ground floor dirt earth ceiling roof tower building house bridge \
    pillar pillars statue window windows glass table desk chair cage chains shield shields \
    armor armour helmet sword blade spear barrier ice bone bones rib ribs jaw skull face chest \
    stomach gut nose teeth throat target dummy doll puppet golem monster beast dragon wolf body \
    bodies enemy enemies soldiers mountain cliff ship carriage";

/// What is left of them.
const REMAINS: &str = "half two pieces splinters shards dust rubble fragments chunks shreds bits \
    powder ruins smithereens ashes";

/// What people say breaks, bursts and strikes when nothing has been touched.
const FIGURES: &str = "silence laughter laughing applause cheers cheering tears crying whispers \
    whisper chatter murmurs shouting smile grin song memory memories thought thoughts mind \
    nerves hope hopes heart hearts dreams confidence pride voice words news record realization \
    rumors running fingers worldview world joke jokes smirk";

/// What hits nobody, though people say it does: *the cold air hit his face*,
/// *her jaw hit the floor*.
const HARMLESS: &str = "air wind breeze smell scent stench smoke light sunlight warmth heat \
    jaw jaws";

/// Said of something that has not happened, or not quite.
pub(crate) const NOT_SO: &str = "would could might may can cannot will shall should must if unless nearly \
    almost never not no without enough about before until wanted tried trying threatened though";

/// In front of a word that ends in *-ed* or *-ing*, these make it a
/// description: *the shattered gate* was shattered some time ago.
const DESCRIBES: &str = "the a an this these those his her its their my our your two three of \
    with some both to";

/// Whether the word at `at` is force doing something to a thing, in a sentence
/// that says it happened.
pub(crate) fn is_force(words: &[Word], at: usize) -> bool {
    let word = &words[at];
    let begins = |list: &str| list.split_whitespace().any(|b| word.text.starts_with(b));
    let strikes = begins(STRIKES) || among(STRIKES_WHOLE, &word.text);
    let lands = among(LANDS, &word.text);
    if word.quoted || word.named || !(strikes || lands) {
        return false;
    }
    // Its sentence, its clause, and the few words after it that say what it
    // was done to.
    let edge = |mark: Mark, end: usize| {
        (at..end)
            .find(|i| words[*i].mark >= mark)
            .map_or(end, |i| i + 1)
    };
    let start = (0..=at).rev().find(|i| words[*i].first).unwrap_or(0);
    let from = (start..at)
        .rev()
        .find(|i| words[*i].mark >= Mark::Comma)
        .map_or(start, |i| i + 1);
    let to = edge(Mark::Stop, words.len()).min(at + 7);
    // A name is not a thing: *"I hit the Red Door every evening"* breaks nothing.
    let has = |range: std::ops::Range<usize>, list: &str| {
        words[range]
            .iter()
            .any(|w| !w.named && among(list, &w.text))
    };
    let is = |i: usize, list: &str| words[..to].get(i).is_some_and(|w| among(list, &w.text));
    if has(from..at, NOT_SO)
        || words[from..at].iter().any(|w| w.text.ends_with("n't"))
        || has(start..from, "if unless")
        || (at > start && is(at - 1, DESCRIBES))
        || has(from..edge(Mark::Comma, to), FIGURES)
        || (begins(STRUCK_BY) && has(from..at, HARMLESS))
        // *Knocked on the door*, *kicked off his boots*, *split up*.
        || is(at + 1, "on at for off up")
    {
        return false;
    }
    let onto = has(at + 1..to, THINGS);
    if lands {
        // *Her elbow met the door*; *drove the spear into the gate*.
        return (has(from..at, WEAPONS) || has(at + 1..to, WEAPONS))
            && (onto || among("connected landed", &word.text));
    }
    let undone = (at + 1..to).any(|i| {
        is(i, "apart flying sprawling")
            || (is(i, "in into to") && is(i + 1, REMAINS))
            || (is(i, "wide") && is(i + 1, "open"))
    });
    // *The bridge collapsed*; but *the dragon struck* — what?
    let broke = !begins(STRUCK_BY) && has(from..at, THINGS);
    onto || undone || broke
}

#[cfg(test)]
mod tests {
    use super::*;

    const PLAIN: &str = "The kettle sang while the snow came down outside.";

    fn moment(text: &str) -> Moment<'_> {
        Moment {
            text,
            seconds: 4.0,
            mood: VisualMood::Normal,
            to_read: false,
            seed: fnv1a_fields(&[text.as_bytes()]),
        }
    }

    /// What the scene after a dozen plain ones is given.
    fn after_a_dozen(scene: Moment, before: &str) -> Option<Chosen> {
        let mut film = vec![moment(PLAIN); 12];
        film[11] = moment(before);
        film.push(scene);
        let mut plan = plan(&film);
        assert!(plan[..12].iter().all(Option::is_none), "{plan:?}");
        plan.remove(12)
    }

    fn given(text: &str) -> Option<Accent> {
        after_a_dozen(moment(text), PLAIN).map(|chosen| chosen.accent)
    }

    fn given_on_action(text: &str) -> Option<Accent> {
        let scene = Moment {
            mood: VisualMood::Impact,
            ..moment(text)
        };
        after_a_dozen(scene, PLAIN).map(|chosen| chosen.accent)
    }

    #[test]
    fn a_line_that_opens_on_time_passed_or_another_place_dissolves() {
        for line in [
            "Three weeks later, the river froze over.",
            "Then, two days later, the letter finally came.",
            "Half a year later nobody remembered the fire.",
            "A year and a half later, the mill was sold.",
            "Ten years later, she came home.",
            "12 days later, the well ran dry.",
            "2\u{2013}3 days later, the paint was dry.",
            "1.5 years later, the bridge was open.",
            "A year flew by. The roof was finished.",
            "Hours passed, and the queue had not moved.",
            "The weeks slipped by without a word from him.",
            "After ten days at sea, they saw land.",
            "The next morning, the bread was gone.",
            "By the following spring, the orchard was in flower.",
            "Over the next few weeks, the fence went up.",
            "The night before the wedding, it rained.",
            "Winter came early that year.",
            "That evening, the lamps were lit one by one.",
            "Later that week, the baker closed his shop.",
            "By dawn, the whole street was under water.",
            "Some time later, a dog barked.",
            "Fast forward three years, and the shop was his.",
            "Days turned into weeks, and no ship came.",
            "Winter turned to spring at last.",
            "That night the river froze over.",
            "That night Rowan slept in the barn.",
            "At dawn, the ferry was gone.",
            "Back in Lisbon, the shop had closed.",
            "Elsewhere in the city, a door opened.",
            "Back in the village, the bells had begun to ring.",
            "Meanwhile, back at the harbour, the last boat left.",
        ] {
            assert_eq!(given(line), Some(Accent::Passage), "{line}");
        }
    }

    /// D-249. A keyword is not a passage of time: an age, a deadline, a memory,
    /// a plan, a habit, a moment, a figure of speech, and time spoken of in the
    /// middle of a line.
    #[test]
    fn a_line_that_only_mentions_time_cuts() {
        for line in [
            "The boy who opened the door was twelve years old.",
            "You have three weeks to learn the whole song.",
            "She said the repairs would take two months.",
            "A second later, the glass was on the floor.",
            "Ten minutes passed before anyone spoke.",
            "Ten years ago, the mill burned to the ground.",
            "Two days later will be too late.",
            "\"Three weeks later,\" he said, \"it was gone.\"",
            "He waited, and three weeks later he was still waiting.",
            "In the next room, somebody coughed.",
            "The next step creaked under her foot.",
            "After that day, nobody used the bridge.",
            "After years of practice, he could do it blind.",
            "The years had been kind to her.",
            "Over the next hill there was a farm.",
            "Meanwhile, the others had started to eat.",
            "Later, he laughed about it.",
            "By the next morning, you must have the money.",
            "Over the next two weeks, you must learn the whole song.",
            "Next week is the harvest fair.",
            "The day after tomorrow is the wedding.",
            "Maybe the next morning it was different.",
            "Back in high school, nobody knew his name.",
            "Back in the old days, the mill had two wheels.",
            "Back in May, the bridge was still open.",
            "That night still haunted her.",
            "That morning was the coldest of the year.",
            "At night, the forest is dangerous.",
            "The day turned into a disaster.",
            "Summer turned to look at him.",
            PLAIN,
        ] {
            assert_eq!(given(line), None, "{line}");
        }
    }

    /// The words that say time has passed are often a scene's last, with the
    /// next picture for what it has passed to. A sixteen-minute film had three
    /// such cuts, and they were plain.
    #[test]
    fn a_line_that_breaks_off_on_time_passed_dissolves_into_the_next() {
        for (before, line, given) in [
            (
                "She locked the gate and went to bed. The next morning,",
                "the goats were gone and the fence lay flat.",
                true,
            ),
            (
                "Nobody believed a word of it.Three weeks later,",
                "the letter came back with a stranger's stamp.",
                true,
            ),
            (
                "\"Go home,\" the ferryman said. Back in the village,",
                "the bells had begun to ring.",
                true,
            ),
            (
                "He left the lamp burning. That night\u{2014}",
                "the river rose to the second step.",
                true,
            ),
            (
                "उसने दरवाज़ा बंद कर दिया। अगली सुबह,",
                "सारी बकरियाँ गायब थीं।",
                true,
            ),
            // A deadline, though it is the next scene that says so.
            (
                "He put the bill on the table. By the next morning,",
                "you must have the money or the boat is mine.",
                false,
            ),
            // The story had gone on before the cut.
            (
                "She locked the gate. The next morning she found it open, and",
                "the goats had gone down to the shore.",
                false,
            ),
            (
                "She locked the gate. The next morning, it was open,",
                "and the goats had gone down to the shore.",
                false,
            ),
            (
                "He knocked twice. Ten minutes later,",
                "the door opened a hand's width.",
                false,
            ),
            (
                "\"We buried him. The next morning,",
                "it snowed,\" the old man said.",
                false,
            ),
            (
                "She locked the gate. When the rain stopped,",
                "the goats came home by themselves.",
                false,
            ),
        ] {
            let accent = after_a_dozen(moment(line), before).map(|chosen| chosen.accent);
            assert_eq!(
                accent,
                given.then_some(Accent::Passage),
                "{before} | {line}"
            );
        }
        // A scene that says nothing else has had a cut of its own.
        assert_eq!(left_open("The next morning,"), None);
    }

    #[test]
    fn a_blow_that_lands_settles() {
        for line in [
            "Crack! The old gate split clean in two.",
            "BOOOOM! The tower collapsed into the square.",
            "With a crash, the window shattered across the floor.",
        ] {
            assert_eq!(given(line), Some(Accent::Blow), "{line}");
        }
        // Force that is only said, and a picture that shows it.
        for line in [
            "The bridge collapsed under the first cart.",
            "Her elbow met the door before he could turn.",
            "The hammer tore the door off its hinges and sent it flying.",
        ] {
            assert_eq!(given_on_action(line), Some(Accent::Blow), "{line}");
            assert_eq!(given(line), None, "one witness is not enough: {line}");
        }
        // The sound falls on the cut when the line before ends on it.
        let led = after_a_dozen(
            moment("The oak door split from top to bottom."),
            "He swung the axe with both hands. Thud!",
        );
        assert_eq!(led.expect("led in").because, ["a sound", "force"]);
    }

    /// D-249. Neither a keyword nor a picture of a fight is a blow: silence and
    /// laughter are not broken things, a name is not something that happens,
    /// and what might have been smashed was not.
    #[test]
    fn a_blow_that_is_only_a_word_cuts() {
        for line in [
            "The whole kitchen exploded into laughter.",
            "The square burst into silence at the gate.",
            "Her heart slammed against her ribs.",
            "The spell was called Thunder Crash, and he had read of it.",
            "\"I will smash that window,\" said the boy.",
            "He would have smashed the window with a stone.",
            "It was hard enough to shatter bone.",
            "If he let go, the lamp hit the floor.",
            "He nearly crushed the glass in his hand.",
            "Somebody knocked on the door.",
            "The children split into three groups.",
            "She struck a bargain with the baker.",
            "They walked past the shattered gate in silence.",
            "The news hit the town on a Sunday.",
            "The cold air hit his face as he opened the gate.",
            "His jaw hit the floor when he saw the bill.",
            "I hit the Red Door every evening for supper.",
            // Half the line has gone by before it lands.
            "He walked slowly along the wall and all at once kicked the door.",
        ] {
            assert_eq!(given_on_action(line), None, "{line}");
        }
        // Early in a long line can still be two seconds after the cut.
        let long = "He had never asked for this. Crack! The old gate split clean in two \
                    behind them, and the goats went out into the snow one after another.";
        let lasting = |seconds| Moment {
            seconds,
            ..moment(long)
        };
        assert_eq!(after_a_dozen(lasting(8.0), PLAIN), None);
        assert!(after_a_dozen(lasting(4.0), PLAIN).is_some());
    }

    /// What only the camera asks: whether anything is struck in a line at all.
    /// What people snap and crack without touching a thing is not.
    #[test]
    fn nothing_is_struck_by_a_figure_of_speech() {
        for line in [
            "She snapped her fingers and the stone lamps came on.",
            "Their whole world was splitting in two.",
            "He cracked a joke about the garden wall.",
        ] {
            assert!(!strikes(line), "{line}");
        }
        for line in [
            "She snapped the stone lamp clean off its post.",
            "The garden wall was splitting in two.",
        ] {
            assert!(strikes(line), "{line}");
        }
    }

    /// No two blows are close, whatever the film, and it is the strongest of its
    /// neighbours that lands. Time passes as often as the story says it does.
    #[test]
    fn blows_are_apart_and_every_passage_is_kept() {
        let lines = [
            "Crack! The old gate split clean in two.",
            "Three weeks later, the river froze over.",
            "That evening, the lamps were lit one by one.",
            PLAIN,
        ];
        let kinds = |plan: &[Option<Chosen>], wanted: Accent| -> Vec<usize> {
            let is = |at: &usize| plan[*at].as_ref().is_some_and(|c| c.accent == wanted);
            (0..plan.len()).filter(is).collect()
        };
        for salt in 0..60_u64 {
            let which = |i: u64| (fnv1a_fields(&[&(salt * 7 + i).to_le_bytes()]) % 4) as usize;
            let film: Vec<Moment> = (0..200_u64)
                .map(|i| Moment {
                    seed: salt * 1009 + i,
                    ..moment(lines[which(i)])
                })
                .collect();
            let plan = plan(&film);
            let blows = kinds(&plan, Accent::Blow);
            assert!(blows.windows(2).all(|w| w[1] - w[0] >= APART), "{blows:?}");
            // And there is no room left for one that was not given.
            assert!(blows.len() >= 15, "{blows:?}");
            let said: Vec<usize> = (1..200)
                .filter(|i| [1, 2].contains(&which(*i as u64)))
                .collect();
            assert_eq!(kinds(&plan, Accent::Passage), said);
        }

        let mut film = vec![moment(PLAIN); 40];
        film[14] = moment(lines[0]);
        film[17] = Moment {
            mood: VisualMood::Impact,
            ..moment(lines[0])
        };
        film[18] = moment(lines[1]);
        film[21] = moment(lines[0]);
        // A blow too close to a stronger one, but time has passed all the same.
        film[19] = moment("Three weeks later, crack! The old gate split clean in two.");
        let plan = plan(&film);
        assert_eq!(kinds(&plan, Accent::Blow), [17]);
        assert_eq!(kinds(&plan, Accent::Passage), [18, 19]);
    }

    /// A chapter of equal blows is not a drum: which of them are kept is each
    /// scene's own lot, so the gaps differ. And it is the same lot every time.
    #[test]
    fn a_loud_chapter_has_no_beat() {
        let film: Vec<Moment> = (0..400)
            .map(|seed| Moment {
                seed,
                ..moment("Crack! The old gate split clean in two.")
            })
            .collect();
        let first = plan(&film);
        assert_eq!(first, plan(&film));
        let at: Vec<usize> = (0..400).filter(|i| first[*i].is_some()).collect();
        let gaps: std::collections::BTreeSet<usize> = at.windows(2).map(|w| w[1] - w[0]).collect();
        assert!(gaps.len() >= 5, "{gaps:?}");
    }

    #[test]
    fn a_quiet_film_has_none() {
        assert!(plan(&vec![moment(PLAIN); 300]).iter().all(Option::is_none));
        assert!(plan(&[]).is_empty());
    }

    /// A picture with words in it is held still, and a flash of a shot has no
    /// room for one.
    #[test]
    fn a_picture_to_read_or_a_short_shot_is_left_alone() {
        let blow = "Crack! The old gate split clean in two.";
        let evening = "That evening, the lamps were lit one by one.";
        let weeks = "Three weeks later, the river froze over.";
        let with = |text, to_read, seconds| {
            let scene = Moment {
                to_read,
                seconds,
                ..moment(text)
            };
            after_a_dozen(scene, PLAIN).is_some()
        };
        assert!(with(blow, false, 4.0) && !with(blow, true, 4.0) && !with(blow, false, 1.9));
        assert!(with(evening, false, 4.0) && !with(evening, true, 4.0));
        // Three weeks is a stronger case, and only time to see it stops it.
        assert!(with(weeks, true, 4.0) && !with(weeks, false, 2.4));
    }

    /// D-236: the same film in Hindi is told the same way.
    #[test]
    fn a_hindi_film_is_accented_as_an_english_one_is() {
        for line in [
            "तीन दिन बाद वह गाँव लौटा।",
            "अगली सुबह रोटी गायब थी।",
            "कई महीने बीत गए।",
            "उस रात बहुत बारिश हुई।",
        ] {
            assert_eq!(given(line), Some(Accent::Passage), "{line}");
        }
        for line in [
            "धड़ाम! उसने एक मुक्के से दरवाज़ा तोड़ दिया।",
            "धड़ाम! दीवार चकनाचूर हो गई।",
        ] {
            assert_eq!(given(line), Some(Accent::Blow), "{line}");
        }
        for line in [
            "वह कमरे में बैठा था।",
            "तीन दिन पहले वह गाँव लौटा था।",
            "तीन दिन बाद शादी होगी।",
            "दस मिनट बाद फ़ोन बजा।",
            "इस बीच, बाकी लोग खाना खाने लगे थे।",
            "\"तीन साल बाद मैं लौटूंगा,\" उसने कहा।",
            "उसने कहा कि वह तीन दिन बाद आएगा और चला गया।",
            "सब ज़ोर से हँस पड़े।",
            "",
        ] {
            assert_eq!(given(line), None, "{line}");
        }
    }

    /// D-259. The Story camera slides across for less than the Recap camera
    /// dissolves for, and tells another place from another time.
    #[test]
    fn a_line_that_opens_elsewhere_or_later_says_which() {
        let quiet = "She closed the shop.";
        let long = |went: Option<Elsewhen>| matches!(went, Some(Elsewhen::LongAfter(_)));
        assert!(long(moves_on(
            "Three weeks later, the ice was gone.",
            quiet
        )));
        assert!(long(moves_on(
            "the ice was gone.",
            "She closed the shop. Three weeks later,"
        )));
        for line in [
            "Meanwhile, the ferry had reached the island.",
            "Meanwhile the ferry had reached the island.",
            "At the same time, across the bay, a lamp was lit.",
            "On the other side of the hill, the dogs woke.",
        ] {
            assert_eq!(moves_on(line, quiet), Some(Elsewhen::Elsewhere), "{line}");
        }
        for line in [
            "Later, she counted the coins.",
            "Soon after, the rain began.",
            "After school, he went to the pier.",
            "In the evening, they lit the stove.",
        ] {
            assert_eq!(moves_on(line, quiet), Some(Elsewhen::Later), "{line}");
        }
        for line in [
            "The ferry had reached the island.",
            "He would do it later.",
            "At the same time, he sat down.",
            "After him came the dogs.",
            "On the other hand, it was cheap.",
            "\"Later,\" she said.",
        ] {
            assert_eq!(moves_on(line, quiet), None, "{line}");
        }
    }
}
