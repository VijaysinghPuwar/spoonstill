//! Which words of a narration somebody in the story is saying (D-259).
//!
//! A recap is told by one voice, and half of what it says is other people
//! talking. A film that shows what they say in one colour and the telling in
//! another can be followed by eye, and what tells them apart is already in the
//! script: the quotation marks.
//!
//! Marks alone are not enough. A name for something is quoted and nobody says
//! it — *the so-called "champion"* — and so is a thought. And a long speech is
//! often cut over several scenes, with the mark that opens it in one and the
//! mark that closes it in another ([`goes_on`]).

use std::ops::Range;

use crate::phrase::Script;

/// How many scenes either way a speech is looked for. The longest found in the
/// author's scripts is cut over four.
pub const SCENES_OF_ONE_SPEECH: usize = 8;

/// How many words from a quotation the word that says what it is may be:
/// *"…," the old man said*.
const NEARBY: usize = 4;

/// What a quotation mark does where it stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mark {
    Opens,
    Closes,
    /// A straight mark with a letter on both sides, where two sentences were
    /// typed without a space: whichever is due.
    Either,
}

/// What somebody quoted, as bytes of the text, without the marks.
struct Quoted {
    words: Range<usize>,
    /// Whether it began before the text did, or ends after it.
    runs_on: bool,
}

/// Every quotation mark in a text, and what each does.
fn marks(text: &str) -> Vec<(usize, char, Mark)> {
    text.char_indices()
        .filter_map(|(at, c)| {
            let before = text[..at].chars().next_back();
            let after = text[at + c.len_utf8()..].chars().next();
            let mark = match c {
                '“' | '„' | '«' | '「' | '『' => Mark::Opens,
                '”' | '»' | '」' | '』' => Mark::Closes,
                '"' => {
                    let begins = before
                        .is_none_or(|c| c.is_whitespace() || matches!(c, '(' | '[' | '—' | '–'));
                    let ends = after.is_none_or(|c| !(c.is_alphanumeric() || c == '\''));
                    match (begins, ends) {
                        (true, _) => Mark::Opens,
                        (false, true) => Mark::Closes,
                        (false, false) => Mark::Either,
                    }
                }
                _ => return None,
            };
            Some((at, c, mark))
        })
        .collect()
}

/// The quotations in a text. `inside` is whether it begins in the middle of one.
fn quotations(text: &str, inside: bool) -> Vec<Quoted> {
    let mut found = Vec::new();
    let mut open = inside.then_some((0, true));
    let mut first = true;
    for (at, c, mark) in marks(text) {
        let closes = match mark {
            Mark::Opens => false,
            Mark::Closes => true,
            Mark::Either => open.is_some(),
        };
        if closes {
            match open.take() {
                Some((from, runs_on)) => found.push(Quoted {
                    words: from..at,
                    runs_on,
                }),
                // Closed and never opened: the text begins inside it. But
                // *6'2"* is a height, and closes nothing.
                None if first && !text[..at].ends_with(|c: char| c.is_ascii_digit()) => {
                    found.push(Quoted {
                        words: 0..at,
                        runs_on: true,
                    });
                }
                None => continue,
            }
        } else if open.is_none() {
            open = Some((at + c.len_utf8(), false));
        }
        first = false;
    }
    if let Some((from, _)) = open {
        found.push(Quoted {
            words: from..text.len(),
            runs_on: true,
        });
    }
    found
}

/// Which words of a line are said aloud by somebody in it, a word at a time.
/// `inside` is whether the line begins in the middle of what somebody is saying
/// ([`goes_on`]).
///
/// The rest is told: the narration, and what is only thought.
#[must_use]
pub fn said_aloud(script: &Script, inside: bool) -> Vec<bool> {
    let text = script.text();
    let quoted = quotations(text, inside);
    let mut aloud = vec![false; script.len()];
    let mut told_from = 0;
    for (index, own) in quoted.iter().enumerate() {
        let told_to = (quoted.get(index + 1)).map_or(text.len(), |next| next.words.start);
        let before = &text[told_from..own.words.start];
        let after = &text[own.words.end..told_to];
        if is_speech(&text[own.words.clone()], own.runs_on, before, after) {
            for (at, said) in aloud.iter_mut().enumerate() {
                let end = script.ends(at);
                let middle = end - script.word(at).len().div_ceil(2);
                *said |= own.words.contains(&middle);
            }
        }
        told_from = own.words.end;
    }
    aloud
}

/// Whether what is quoted is said, given what is told on either side of it.
fn is_speech(quoted: &str, runs_on: bool, before: &str, after: &str) -> bool {
    let marks = ['"', '“', '”', '„', '«', '»', '「', '」', '『', '』'];
    let quoted = quoted.trim();
    let before = before.trim_matches(|c: char| c.is_whitespace() || marks.contains(&c));
    let after = after.trim_matches(|c: char| c.is_whitespace() || marks.contains(&c));
    if quoted.is_empty() {
        return false;
    }
    let (leads, follows) = (last_words(before), first_words(after));
    // *He thought, "Not again."* and *"Not again," he thought.*
    let thinks = |words: &[String]| words.iter().any(|word| THINKS.contains(&&**word));
    let says = |words: &[String]| words.iter().any(|word| SAYS.contains(&&**word));
    let leads_in = before.ends_with([',', ':']);
    if !says(&follows) && (thinks(&follows) || (leads_in && !says(&leads) && thinks(&leads))) {
        return false;
    }
    if runs_on || quoted.ends_with(['.', ',', '!', '?', '…', '—', '–', '-', '।', ';']) {
        return true;
    }
    // No mark in it: a name for something, unless it stands where speech does.
    let begins = before.is_empty() || before.ends_with(['.', '!', '?', '…', '।', '—']);
    let ends = after.is_empty() || after.starts_with([',', '.', '!', '?', '—', '।']);
    leads_in || (begins && (ends || says(&follows)))
}

/// The words of the sentence that goes on after a quotation.
fn first_words(after: &str) -> Vec<String> {
    let end = after.find(['.', '!', '?', '।', ':']).unwrap_or(after.len());
    plain(after[..end].split_whitespace().take(NEARBY))
}

/// The words that lead into one.
fn last_words(before: &str) -> Vec<String> {
    let own = before.trim_end_matches([',', ':']);
    let from = own.rfind(['.', '!', '?', '।']).map_or(0, |at| {
        at + own[at..].chars().next().map_or(1, char::len_utf8)
    });
    plain(own[from..].split_whitespace().rev().take(NEARBY))
}

/// Words as they are compared: small letters, no marks.
fn plain<'a>(words: impl Iterator<Item = &'a str>) -> Vec<String> {
    words
        .map(|word| {
            word.trim_matches(|c: char| c.is_ascii_punctuation() || matches!(c, '—' | '–' | '’'))
                .to_lowercase()
        })
        .collect()
}

/// Whether a scene begins in the middle of what somebody is saying: the
/// quotation the scenes before it left open is closed in it, or in one after.
///
/// `before` are the scenes before it, the nearest first; `from_here` is the
/// scene and those after. A mark that is never closed is a slip of the hand, or
/// a script that opens every paragraph of a speech and closes the last, and
/// neither is a reason to have the rest of a film said aloud.
#[must_use]
pub fn goes_on<'a>(
    before: impl Iterator<Item = &'a str>,
    from_here: impl Iterator<Item = &'a str>,
) -> bool {
    let left_open = before
        .take(SCENES_OF_ONE_SPEECH)
        .find_map(|text| {
            let found = marks(text);
            let mut open = false;
            for (_, _, mark) in &found {
                open = match mark {
                    Mark::Opens => true,
                    Mark::Closes => false,
                    Mark::Either => !open,
                };
            }
            (!found.is_empty()).then_some(open)
        })
        .unwrap_or(false);
    left_open
        && from_here
            .take(SCENES_OF_ONE_SPEECH)
            .find_map(|text| marks(text).first().map(|(_, _, mark)| *mark != Mark::Opens))
            .unwrap_or(false)
}

const SAYS: &[&str] = &[
    "said",
    "says",
    "say",
    "asked",
    "asks",
    "replied",
    "replies",
    "answered",
    "answers",
    "told",
    "tells",
    "shouted",
    "shouts",
    "yelled",
    "yells",
    "screamed",
    "screams",
    "cried",
    "cries",
    "roared",
    "roars",
    "whispered",
    "whispers",
    "muttered",
    "mutters",
    "murmured",
    "murmurs",
    "snapped",
    "snaps",
    "added",
    "adds",
    "ordered",
    "orders",
    "announced",
    "announces",
    "warned",
    "warns",
    "begged",
    "begs",
    "growled",
    "growls",
    "कहा",
    "कहता",
    "कहती",
    "कहते",
    "बोला",
    "बोली",
    "बोले",
    "पूछा",
    "चिल्लाया",
    "चिल्लाई",
];

const THINKS: &[&str] = &[
    "thought",
    "thinks",
    "think",
    "wondered",
    "wonders",
    "wonder",
    "mused",
    "muses",
    "सोचा",
    "सोचता",
    "सोचती",
    "सोचते",
    "सोचने",
    "सोच",
];

#[cfg(test)]
mod tests {
    use super::*;

    /// The words of a line that are said, and the rest as dots.
    fn said(text: &str) -> String {
        heard(text, false)
    }

    fn heard(text: &str, inside: bool) -> String {
        let script = Script::within(text, inside);
        let words: Vec<&str> = (said_aloud(&script, inside).iter().enumerate())
            .map(|(at, aloud)| if *aloud { script.word(at) } else { "." })
            .collect();
        words.join(" ")
    }

    #[test]
    fn what_is_quoted_is_said() {
        assert_eq!(
            said(r#"The guard laughed. "Turn back, boy," he said. "The pass is shut.""#),
            r#". . . "Turn back, boy," . . "The pass is shut.""#
        );
        assert_eq!(
            said("She frowned. “Who sent you?” Nobody answered."),
            ". . “Who sent you?” . ."
        );
        assert_eq!(said(r#""Run!""#), r#""Run!""#);
        assert_eq!(said("Nobody in it speaks."), ". . . .");
        assert_eq!(
            said(r#"The captain said, "Hold the line""#),
            r#". . . "Hold the line""#
        );
        assert_eq!(said(r#""Fine", he said."#), r#""Fine", . ."#);
        assert_eq!(
            said(r#"उसने कहा, "दरवाज़ा बंद करो।" सब चुप थे।"#),
            r#". . "दरवाज़ा बंद करो।" . . ."#
        );
    }

    /// Marks with no space on either side, as a pasted script has them.
    #[test]
    fn a_quotation_run_into_the_words_beside_it_is_found() {
        assert_eq!(
            said(r#"He stopped."Who goes there?"The trees were silent."#),
            r#". . "Who goes there?" . . . ."#
        );
        assert_eq!(said(r#"He said—"Come in!""#), r#". . "Come in!""#);
    }

    #[test]
    fn a_name_for_something_is_not_said() {
        for line in [
            r#"They called the old mill "the Lantern" after that."#,
            r#""Lantern" was what they called it."#,
            r#"The so-called "champion" fell over."#,
            r#"He was 6'2" and still growing."#,
        ] {
            assert!(!said(line).contains(char::is_alphabetic), "{line}");
        }
    }

    #[test]
    fn a_thought_is_told() {
        for line in [
            r#""Not again," he thought."#,
            r#"She thought, "Not again.""#,
            r#""Not again," he thought. "Not today.""#,
            r#"उसने सोचा, "फिर से नहीं।""#,
        ] {
            let said = said(line);
            assert!(
                !said.contains("again") && !said.contains("फिर"),
                "{line}: {said}"
            );
        }
        // Somebody may say something and then think.
        assert_eq!(
            said(r#""Not again," he said, and thought of home."#),
            r#""Not again," . . . . . ."#
        );
    }

    /// One speech over several scenes: opened in the first, closed in the last,
    /// and no mark at all in the one between.
    #[test]
    fn a_speech_goes_on_from_one_scene_to_the_next() {
        let film = [
            r#"The keeper pointed. "The bridge is out."#,
            "The ferry stopped running last spring.",
            r#"You walk, or you wait." He went inside."#,
            "Nobody followed.",
        ];
        let inside: Vec<bool> = (0..film.len())
            .map(|at| goes_on(film[..at].iter().rev().copied(), film[at..].iter().copied()))
            .collect();
        assert_eq!(inside, [false, true, true, false]);
        assert_eq!(heard(film[0], false), r#". . . "The bridge is out."#);
        assert_eq!(heard(film[1], true), film[1]);
        assert_eq!(heard(film[2], true), r#"You walk, or you wait." . . ."#);
    }

    /// A mark nobody closed has the scene it is in said, and no other.
    #[test]
    fn a_mark_never_closed_does_not_run_through_the_film() {
        let film = [
            r#"He sang, "Over the hill."#,
            "It rained.",
            r#""Stop!" she cried."#,
        ];
        assert!(!goes_on(
            film[..1].iter().copied(),
            film[1..].iter().copied()
        ));
        assert!(!goes_on(
            film[..1].iter().copied(),
            film[1..2].iter().copied()
        ));
    }

    /// The words of a line begun inside a quotation are parted where its marks
    /// say, not where a line of its own would have them.
    #[test]
    fn a_closing_mark_stays_with_what_it_closes() {
        assert_eq!(
            heard(r#"You will never aim it."Before he could move,"#, true),
            r#"You will never aim it." . . . ."#
        );
    }

    #[test]
    fn any_marks_at_all_are_read() {
        for text in [
            "\"",
            "\"\"",
            "”“",
            "\"a",
            "a\"",
            "\"\"\"a b\"\"",
            "é\"é\"é",
            "—\"—\"—",
        ] {
            for inside in [false, true] {
                let script = Script::within(text, inside);
                assert_eq!(said_aloud(&script, inside).len(), script.len(), "{text}");
            }
        }
    }
}
