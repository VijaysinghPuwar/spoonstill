//! Hindi, where a rule needs to know words and not only letters (D-236).
//!
//! The chapter cutter, the captions and the Recap camera each read a line's
//! *words*: where a clause opens, which word must not be left hanging, whether
//! the line says time has passed or somebody ran. Every one of those lists was
//! English, so a Hindi film got none of it — no dip to black on *"अगली
//! सुबह"*, no hard cut on *"अचानक"* — while its pictures were cut by rules
//! that could not see where a Hindi phrase ends.
//!
//! Two things make Hindi different enough to need its own module rather than
//! more entries in the English lists:
//!
//! - **Its small words lean backwards.** English hangs a phrase on the word
//!   before it (*"in | the room"*), so the rule is what a piece must not *end*
//!   on. Hindi's postpositions and verb endings come after (*"कमरे | में"*,
//!   *"जा | रहा था"*), so the rule is also what a piece must not *begin* with.
//! - **One word has several spellings.** The nukta is often left out (ज़ोर,
//!   जोर) and either nasal sign is typed (आँख, आंख), in one chapter and
//!   sometimes in one line. [`fold`] makes them one before anything is
//!   compared, and every list here is written folded.
//!
//! Lists of words, not a grammar, for the reason `captions` gives: anything
//! longer starts making judgements about content. They were checked against a
//! chapter the author has in both languages, 1 021 scenes line for line: what
//! the English line says about time, movement and force, against what these say
//! of its Hindi.

use crate::bubble::SceneEnergy;

/// Whether a character is written in Devanagari, signs included. The danda and
/// the double danda are punctuation, and are not.
const fn is_letter(c: char) -> bool {
    matches!(c, '\u{0900}'..='\u{0963}' | '\u{0966}'..='\u{097F}')
}

/// One spelling for every way a word is typed: no nukta, no joiners, and the
/// anusvara for the chandrabindu.
fn fold(word: &str) -> String {
    word.chars()
        .filter_map(|c| {
            Some(match c {
                '\u{093C}' | '\u{200C}' | '\u{200D}' => return None,
                '\u{0901}' => '\u{0902}',
                // The letters with their nukta built in.
                '\u{0929}' => '\u{0928}',
                '\u{0931}' => '\u{0930}',
                '\u{0934}' => '\u{0933}',
                '\u{0958}' => '\u{0915}',
                '\u{0959}' => '\u{0916}',
                '\u{095A}' => '\u{0917}',
                '\u{095B}' => '\u{091C}',
                '\u{095C}' => '\u{0921}',
                '\u{095D}' => '\u{0922}',
                '\u{095E}' => '\u{092B}',
                '\u{095F}' => '\u{092F}',
                other => other,
            })
        })
        .collect()
}

/// The Hindi words of a line, folded. Everything else — Latin, digits,
/// punctuation — only separates them.
///
/// `char::is_alphanumeric` cannot be used for this: a virama or a nukta is
/// neither, so splitting on it cuts *"चिल्लाया"* into *"चिल"* and *"लाया"*.
fn words(text: &str) -> Vec<String> {
    text.split(|c: char| !(is_letter(c) || matches!(c, '\u{200C}' | '\u{200D}')))
        .map(fold)
        .filter(|w| !w.is_empty())
        .collect()
}

/// A word as the cutters hand it over, with its quotes and marks around it.
fn bare(word: &str) -> String {
    fold(word.trim_matches(|c: char| !is_letter(c)))
}

/// Words a new clause opens with, so a cut *before* them reads naturally.
///
/// `पर` is not here: it is *"but"* and it is also *"on"*, which leans on the
/// word before it.
const OPENERS: [&str; 26] = [
    "और",
    "लेकिन",
    "मगर",
    "किंतु",
    "परंतु",
    "बल्कि",
    "फिर",
    "तब",
    "तभी",
    "जब",
    "जबकि",
    "जहां",
    "जैसे",
    "मानो",
    "कि",
    "क्योंकि",
    "इसलिए",
    "ताकि",
    "जिससे",
    "जिसने",
    "जिसका",
    "जिसकी",
    "जिसके",
    "जिसमें",
    "जो",
    "वरना",
];

/// Whether a clause opens on this word.
pub(crate) fn opens_clause(word: &str) -> bool {
    OPENERS.contains(&bare(word).as_str())
}

/// Words that lean on the one after them: a conjunction, a determiner, a
/// possessive. A piece must not end on one.
const LEADS: [&str; 34] = [
    "और",
    "या",
    "कि",
    "लेकिन",
    "मगर",
    "बल्कि",
    "क्योंकि",
    "अगर",
    "जब",
    "जो",
    "एक",
    "इस",
    "उस",
    "इन",
    "उन",
    "किसी",
    "हर",
    "कोई",
    "बहुत",
    "सबसे",
    "बेहद",
    "मेरा",
    "मेरी",
    "मेरे",
    "तेरा",
    "तेरी",
    "तेरे",
    "अपना",
    "अपनी",
    "अपने",
    "का",
    "की",
    "के",
    "बिना",
];

/// Whether a word leaves the phrase hanging when a piece ends on it. A word
/// carrying punctuation is ending something, not hanging.
pub(crate) fn leads(word: &str) -> bool {
    word.ends_with(is_letter) && LEADS.contains(&bare(word).as_str())
}

/// Words that lean on the one before them and can never begin anything: the
/// postpositions, the particles, and the verb *to be* as an ending.
///
/// `पर` and `तो` are left out: both begin sentences (*"But…"*, *"So…"*).
const LEANS: [&str; 17] = [
    "का",
    "की",
    "के",
    "को",
    "ने",
    "में",
    "से",
    "तक",
    "ही",
    "भी",
    "है",
    "हैं",
    "था",
    "थी",
    "थे",
    "थीं",
    "हूं",
];

/// Verb endings that lean the same way in the middle of a sentence. Kept apart
/// from [`LEANS`] because each can also open one.
const ENDINGS: [&str; 24] = [
    "रहा",
    "रही",
    "रहे",
    "गया",
    "गई",
    "गए",
    "गयी",
    "गये",
    "दिया",
    "दी",
    "दिए",
    "लिया",
    "ली",
    "लिए",
    "चुका",
    "चुकी",
    "चुके",
    "सकता",
    "सकती",
    "सकते",
    "वाला",
    "वाली",
    "वाले",
    "पाया",
];

/// Whether a word belongs to the one before it and can never begin a sentence.
///
/// After a full stop this says the stop was not one: *"बस "उम्म! उम्म!" ही
/// निकला"* is one sentence with a cry quoted inside it.
pub(crate) fn never_begins(word: &str) -> bool {
    LEANS.contains(&bare(word).as_str())
}

/// Whether a cut *before* this word, in the middle of a sentence, takes it
/// away from the word it belongs to.
pub(crate) fn leans(word: &str) -> bool {
    let word = bare(word);
    LEANS.contains(&word.as_str()) || ENDINGS.contains(&word.as_str())
}

/// Spans of time that, followed by *"later"*, mean the story has moved on. A
/// moment (*"एक पल बाद"*) has not.
const SPANS: [&str; 26] = [
    "देर",
    "मिनट",
    "मिनटों",
    "घंटा",
    "घंटे",
    "घंटों",
    "दिन",
    "दिनों",
    "रात",
    "रातों",
    "हफ्ता",
    "हफ्ते",
    "हफ्तों",
    "सप्ताह",
    "महीना",
    "महीने",
    "महीनों",
    "साल",
    "सालों",
    "बरस",
    "बरसों",
    "वर्ष",
    "वर्षों",
    "सदियों",
    "समय",
    "वक्त",
];

/// What time does when it passes: बीतना and गुज़रना.
const PASSED: [&str; 10] = [
    "बीत",
    "बीता",
    "बीती",
    "बीते",
    "बीतने",
    "गुजर",
    "गुजरा",
    "गुजरी",
    "गुजरे",
    "गुजरने",
];

/// Whether the narration says time has passed, or that the story is now
/// somewhere else: the Hindi of *"later"*, *"the next morning"*, *"that
/// night"*, *"three years passed"* and *"meanwhile"*.
#[must_use]
pub fn says_time_passed(text: &str) -> bool {
    let words = words(text);
    let is = |i: usize, list: &[&str]| words.get(i).is_some_and(|w| list.contains(&w.as_str()));
    (0..words.len()).any(|i| {
        // कुछ देर बाद, तीन साल बाद, घंटों बाद; कई दिन बीत गए.
        (is(i, &SPANS) && (is(i + 1, &["बाद"]) || is(i + 1, &PASSED)))
            // कुछ ही देर के बाद.
            || (is(i, &SPANS) && is(i + 1, &["के"]) && is(i + 2, &["बाद"]))
            // अगली सुबह, अगले दिन, अगले महीने.
            || (is(i, &["अगला", "अगली", "अगले"])
                && is(i + 1, &["सुबह", "दिन", "रात", "शाम", "दोपहर", "हफ्ते", "महीने", "साल"]))
            // उस रात, उसी शाम.
            || (is(i, &["उस", "उसी"]) && is(i + 1, &["रात", "शाम", "सुबह"]))
            // इस बीच, इसी बीच.
            || (is(i, &["इस", "इसी"]) && is(i + 1, &["बीच"]))
    }) || is(0, &["उधर"])
}

/// Somebody moving fast, or turning: the Hindi of the English list, past tense
/// and the *"having"* form recaps are written in.
///
/// दौड़ाना is left out — *"नज़र दौड़ाई"* is a glance — and so are उड़ना, which
/// is mostly what someone's senses or enthusiasm does, and पलटना, which is as
/// often a page or a retort as a person.
const MOTION: [&str; 36] = [
    "दौडा",
    "दौडी",
    "दौडे",
    "दौडकर",
    "दौडते",
    "भागा",
    "भागी",
    "भागे",
    "भागकर",
    "भागते",
    "कूदा",
    "कूदी",
    "कूदे",
    "कूदकर",
    "झपटा",
    "झपटी",
    "झपटे",
    "झपटकर",
    "लपका",
    "लपकी",
    "लपके",
    "लपककर",
    "उछला",
    "उछली",
    "उछले",
    "उछलकर",
    "मुडा",
    "मुडी",
    "मुडे",
    "मुडकर",
    "मुडते",
    "घूमा",
    "घूमकर",
    "फेंका",
    "फेंकी",
    "फेंककर",
];

/// Whether the narration moves.
#[must_use]
pub fn moves(text: &str) -> bool {
    let words = words(text);
    words.iter().any(|w| MOTION.contains(&w.as_str()))
        // पीछा किया, पीछा करते — but not उसकी नज़र का पीछा; छलांग लगाई, मारी.
        || words.windows(2).enumerate().any(|(i, pair)| {
            (pair[0] == "पीछा"
                && (pair[1].starts_with("कर") || pair[1].starts_with("कि"))
                && !(i >= 2 && words[i - 2] == "नजर"))
                || (pair[0] == "छलांग" && (pair[1].starts_with("लगा") || pair[1].starts_with("मार")))
        })
}

/// A blow, a blast, a cry, or the word that announces one.
const IMPACT: [&str; 29] = [
    "अचानक",
    "एकाएक",
    "तुरंत",
    "फौरन",
    "धडाम",
    "धमाका",
    "धमाके",
    "विस्फोट",
    "मुक्का",
    "मुक्के",
    "मुक्कों",
    "घूंसा",
    "घूंसे",
    "लात",
    "लातें",
    "थप्पड",
    "तमाचा",
    "हमला",
    "हमले",
    "झटका",
    "झटके",
    "झटकों",
    "सदमा",
    "सदमे",
    "चकनाचूर",
    "तहस",
    "तबाह",
    "ध्वस्त",
    "नष्ट",
];
const IMPACT_STARTS: [&str; 10] = [
    "चिल्ला",
    "चीखा",
    "चीखी",
    "चीखे",
    "चीखते",
    "चीखकर",
    "दहाड",
    "टकरा",
    "पटक",
    "कुचल",
];

/// Written sounds, as a line opens on one: *"धड़ाम!"*, *"ठक-ठक!"*.
const SOUNDS: [&str; 27] = [
    "धडाम",
    "धम",
    "धम्म",
    "धांय",
    "ठांय",
    "भडाम",
    "धूम",
    "बूम",
    "टन",
    "टन्न",
    "टिंग",
    "डिंग",
    "छपाक",
    "सटाक",
    "चटाक",
    "तडाक",
    "कडाक",
    "खटाक",
    "फटाक",
    "ठक",
    "खट",
    "झन्न",
    "छन्न",
    "सर्र",
    "घर्र",
    "गुर्र",
    "थड",
];

/// Quiet, slowness, sleep and remembering.
const CALM: [&str; 17] = [
    "धीरे",
    "धीमे",
    "चुपचाप",
    "शांत",
    "शांति",
    "सुकून",
    "सन्नाटा",
    "खामोशी",
    "सुबह",
    "याद",
    "यादें",
    "यादों",
    "सपना",
    "सपने",
    "सपनों",
    "सपनीली",
    "आहिस्ता",
];

/// The editing energy of a Hindi line, by the same rule `bubble` applies to an
/// English one: two blows, or one said with force, is an impact; a line about
/// quiet or time, with nothing shouted in it, is calm.
#[must_use]
pub fn energy(text: &str) -> SceneEnergy {
    let words = words(text);
    let Some(first) = words.first() else {
        return SceneEnergy::Normal;
    };
    let loud = text.contains('!');
    let hits = words
        .iter()
        .filter(|w| {
            IMPACT.contains(&w.as_str()) || IMPACT_STARTS.iter().any(|start| w.starts_with(start))
        })
        .count()
        // फट पड़ी, फट गया: burst. फट alone is a tear in a shirt.
        + words
            .windows(2)
            .filter(|pair| pair[0] == "फट" && (pair[1].starts_with("पड") || pair[1].starts_with("ग")))
            .count();
    let opens_on_a_sound = SOUNDS.contains(&first.as_str());
    if hits >= 2 || (hits >= 1 && (opens_on_a_sound || loud)) {
        return SceneEnergy::Impact;
    }
    if !loud && (words.iter().any(|w| CALM.contains(&w.as_str())) || says_time_passed(text)) {
        return SceneEnergy::Calm;
    }
    SceneEnergy::Normal
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every list is compared with folded words, so an entry with a nukta or a
    /// chandrabindu in it could never match anything.
    #[test]
    fn every_entry_is_written_the_way_words_are_compared() {
        let lists: [&[&str]; 12] = [
            &OPENERS,
            &LEADS,
            &LEANS,
            &ENDINGS,
            &SPANS,
            &PASSED,
            &MOTION,
            &IMPACT,
            &IMPACT_STARTS,
            &SOUNDS,
            &CALM,
            &["बाद", "अगली", "बीच", "छलांग", "पीछा", "फट", "उधर"],
        ];
        for list in lists {
            for (index, entry) in list.iter().enumerate() {
                assert_eq!(fold(entry), *entry, "{entry} is not folded");
                assert!(entry.chars().all(is_letter), "{entry} is not one word");
                assert!(!list[..index].contains(entry), "{entry} is listed twice");
            }
        }
    }

    #[test]
    fn one_word_however_it_is_typed() {
        // With the nukta as its own sign, built into the letter, and left out.
        assert_eq!(words("ज़ोर"), words("ज\u{093C}ोर"));
        assert_eq!(words("\u{095B}ोर"), ["जोर"]);
        assert_eq!(words("आँख आंख"), ["आंख", "आंख"]);
        // A joiner is not a break in the word.
        assert_eq!(words("क्\u{200D}या"), words("क्या"));
        // And a virama is not one either.
        assert_eq!(words("वो चिल्लाया।"), ["वो", "चिल्लाया"]);
    }

    #[test]
    fn time_that_has_passed_is_heard_and_a_moment_is_not() {
        for line in [
            "अगली सुबह। वीर देर से उठा।",
            "कुछ देर बाद दरवाज़े पर दस्तक हुई।",
            "तीन साल बाद वो लौटा।",
            "कई महीने बीत गए।",
            "दस मिनट के बाद फ़ोन बजा।",
            "उस रात कोई नहीं सोया।",
            "उधर, महल में सन्नाटा था।",
            "इसी बीच दुश्मन पास आ गया।",
        ] {
            assert!(says_time_passed(line), "{line}");
        }
        for line in [
            "एक पल बाद वो हँसा।",
            "दो क़दम बाद वो रुका।",
            "तीन साल से वो यहीं है।",
            "बाद में बात करते हैं।",
            "वो दिन भर सोया।",
            "उसने उधर देखा।",
            "उस लड़के ने देखा।",
            "",
        ] {
            assert!(!says_time_passed(line), "{line}");
        }
    }

    #[test]
    fn a_line_that_moves_is_told_from_one_that_only_uses_the_word() {
        for line in [
            "वो दरवाज़े की ओर दौड़ा।",
            "लड़की मुड़कर चली गई।",
            "दोनों उस पर झपटे!",
            "उसने गेंद को ज़ोर से फेंका।",
            "उसने नदी के पार छलाँग लगाई।",
            "वो चोर का पीछा कर रहा था।",
        ] {
            assert!(moves(line), "{line}");
        }
        for line in [
            "उसने कमरे में नज़र दौड़ाई।",
            "वो बड़ा भाग्यशाली था।",
            "इस भाग में दो कमरे हैं।",
            "उसका सारा जोश उड़ गया।",
            "नंबरों में छलाँग आई।",
            "उसने किताब के पन्ने पलटे।",
            "\"नहीं!\" उसने पलटकर कहा।",
            "उसने उसकी नज़र का पीछा किया।",
        ] {
            assert!(!moves(line), "{line}");
        }
    }

    #[test]
    fn force_and_quiet_are_read_off_the_line() {
        use SceneEnergy::{Calm, Impact, Normal};
        for (line, energy_wanted) in [
            ("अचानक एक ज़ोरदार धमाका हुआ।", Impact),
            ("उसने छाती पर लात मारी!", Impact),
            ("धड़ाम! दीवार टूट गई।", Impact),
            ("पूरी भीड़ फट पड़ी!", Impact),
            // One such word, said quietly, is not a blow.
            ("फिर अचानक उसे याद आया।", Calm),
            ("वो धीरे से मुस्कुराई।", Calm),
            ("अगले दिन वो जल्दी उठा।", Calm),
            // लाता is not लात, and सोमवार holds no blow.
            ("वो रोज़ खाना लाता है!", Normal),
            ("सोमवार को स्कूल खुलेगा!", Normal),
            ("वो कमरे में आया।", Normal),
            ("He slammed the door!", Normal),
            ("", Normal),
        ] {
            assert_eq!(energy(line), energy_wanted, "{line}");
        }
    }

    #[test]
    fn small_words_lean_the_way_hindi_leans_them() {
        for word in ["में", "को", "ही", "था।", "रहा", "चुके", "हूँ!"]
        {
            assert!(leans(word), "{word}");
        }
        for word in ["में", "ही", "है।"] {
            assert!(never_begins(word), "{word}");
        }
        // "But he…", "So then…", and a verb that can open a line.
        for word in ["पर", "तो", "रहा", "वीर", "in", ""] {
            assert!(!never_begins(word), "{word}");
        }
        assert!(leads("और") && leads("\"एक") && !leads("कमरा"));
        assert!(!leads("और,"), "punctuation ends it");
        assert!(opens_clause("\"लेकिन") && !opens_clause("कमरा"));
    }
}
