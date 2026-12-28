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

use crate::shock::Jolt;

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
    placed(text).map(|(_, word)| word).collect()
}

/// The same, each with the byte it begins at.
fn placed(text: &str) -> impl Iterator<Item = (usize, String)> {
    let own = |c: char| is_letter(c) || matches!(c, '\u{200C}' | '\u{200D}');
    text.split(move |c: char| !own(c))
        .map(|word| (word.as_ptr() as usize - text.as_ptr() as usize, fold(word)))
        .filter(|(_, word)| !word.is_empty())
}

/// The words of a line, and whether somebody is saying each of them. A single
/// quote inside a word or after it is an apostrophe, unless one was opened.
fn read(text: &str) -> Vec<(String, bool)> {
    let mut found = Vec::new();
    let (mut from, mut quoted, mut before) = (0, false, ' ');
    let own = |piece: &str, quoted| words(piece).into_iter().map(move |word| (word, quoted));
    for (at, c) in text.char_indices() {
        let then = match c {
            '"' => !quoted,
            '\'' => before.is_whitespace(),
            '\u{201C}' | '\u{2018}' => true,
            '\u{201D}' | '\u{2019}' => false,
            _ => quoted,
        };
        if then != quoted {
            found.extend(own(&text[from..at], quoted));
            (from, quoted) = (at, then);
        }
        before = c;
    }
    found.extend(own(&text[from..], quoted));
    found
}

/// The first sentence of a line, without the mark it ends on. Three dots do not
/// end one.
fn first_sentence(text: &str) -> &str {
    let mut said = false;
    let end = text.char_indices().find(|&(at, c)| {
        said |= is_letter(c);
        let trails = text[..at].ends_with('.') || text[at + c.len_utf8()..].starts_with('.');
        said && (matches!(c, '\u{0964}' | '\u{0965}' | '!' | '?') || (c == '.' && !trails))
    });
    end.map_or(text, |(at, _)| &text[..at])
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
const ENDINGS: [&str; 49] = [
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
    "पाई",
    "पाए",
    "हुआ",
    "हुई",
    "हुए",
    "होगा",
    "होगी",
    "होंगे",
    "जाता",
    "जाती",
    "जाते",
    "जाएगा",
    "जाएगी",
    "जाएंगे",
    "लगा",
    "लगी",
    "लगे",
    "पडा",
    "पडी",
    "पडे",
    "पडता",
    "पडती",
    "पडते",
    "कर",
    "करके",
];

/// And these, which are no verbs: *"दस साल | बाद"*, *"रात | भर"*, *"छोटा |
/// सा"*.
const TRAILING: [&str; 8] = ["बाद", "पहले", "भर", "सा", "सी", "जैसा", "जैसी", "समेत"];

/// Written with a full stop that ends no sentence: *"डॉ. वर्मा"*.
const ABBREVIATIONS: [&str; 7] = ["डॉ", "प्रो", "मि", "पं", "स्व", "कु", "रु"];

/// Whether a full stop after these letters only shortens them.
pub(crate) fn is_shortened(stem: &str) -> bool {
    ABBREVIATIONS.contains(&fold(stem).as_str())
}

/// What a word is still waiting for when a line is parted after it (D-248).
///
/// A caption breaks its lines far more often than a chapter is cut, so this
/// knows more words than [`leads`] does. Nothing here is a grammar either: a
/// word is on a list, or it is not.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Waits {
    /// *"श्रीमती | वर्मा"*
    AName,
    /// *"तीन | दिन"*, *"सारे | पहरेदार"*, *"उसकी | बहन"*
    ItsNoun,
    /// *"वह | लौटा"*, *"नहीं | आया"*, *"इतनी | तेज़"*
    TheRest,
    /// *"पुराने | पुल"*, *"जल्दी | उठा"*
    WhatItDescribes,
}

const TITLES: [&str; 26] = [
    "श्री",
    "श्रीमती",
    "श्रीमान",
    "सुश्री",
    "कुमारी",
    "मिस्टर",
    "मिसेज",
    "मिस",
    "डॉ",
    "डॉक्टर",
    "प्रो",
    "प्रोफेसर",
    "मास्टर",
    "कप्तान",
    "कैप्टन",
    "जनरल",
    "सेनापति",
    "पंडित",
    "पं",
    "स्वामी",
    "गुरु",
    "राजकुमार",
    "राजकुमारी",
    "महारानी",
    "लॉर्ड",
    "लेडी",
];

const BEFORE_A_NOUN: [&str; 97] = [
    // How many, and which of them.
    "दो",
    "तीन",
    "चार",
    "पांच",
    "छह",
    "छः",
    "सात",
    "आठ",
    "नौ",
    "दस",
    "ग्यारह",
    "बारह",
    "तेरह",
    "चौदह",
    "पंद्रह",
    "सोलह",
    "अठारह",
    "बीस",
    "इक्कीस",
    "चौबीस",
    "पच्चीस",
    "तीस",
    "चालीस",
    "पचास",
    "साठ",
    "सत्तर",
    "अस्सी",
    "नब्बे",
    "सौ",
    "हजार",
    "लाख",
    "करोड",
    "हजारों",
    "सैकडों",
    "लाखों",
    "दर्जनों",
    "डेढ",
    "ढाई",
    "आधा",
    "आधी",
    "आधे",
    "पूरा",
    "पूरी",
    "पूरे",
    "सारा",
    "सारी",
    "सारे",
    "सभी",
    "दोनों",
    "तीनों",
    "चारों",
    "कई",
    "कुछ",
    "पहला",
    "पहली",
    "दूसरा",
    "दूसरी",
    "दूसरे",
    "तीसरा",
    "तीसरी",
    "तीसरे",
    "आखिरी",
    "अगला",
    "अगली",
    "अगले",
    "पिछला",
    "पिछली",
    "पिछले",
    // Whose.
    "उसका",
    "उसकी",
    "उसके",
    "इसका",
    "इसकी",
    "इसके",
    "उनका",
    "उनकी",
    "उनके",
    "इनका",
    "इनकी",
    "इनके",
    "हमारा",
    "हमारी",
    "हमारे",
    "तुम्हारा",
    "तुम्हारी",
    "तुम्हारे",
    "आपका",
    "आपकी",
    "आपके",
    "किसका",
    "किसकी",
    "किसके",
    "जिसका",
    "जिसकी",
    "जिसके",
    "जिस",
    "किस",
];

const BEFORE_THE_REST: [&str; 59] = [
    "मैं",
    "हम",
    "तुम",
    "आप",
    "तू",
    "यह",
    "वह",
    "वो",
    "ये",
    "वे",
    "वही",
    "यही",
    "मैंने",
    "हमने",
    "तुमने",
    "आपने",
    "उसने",
    "इसने",
    "जिसने",
    "किसने",
    "उन्होंने",
    "इन्होंने",
    "मुझे",
    "हमें",
    "तुम्हें",
    "उसे",
    "इसे",
    "जिसे",
    "किसे",
    "उन्हें",
    "इन्हें",
    "जिन्हें",
    "उसमें",
    "तो",
    "नहीं",
    "मत",
    "न",
    "ना",
    "इतना",
    "इतनी",
    "इतने",
    "उतना",
    "उतनी",
    "उतने",
    "कितना",
    "कितनी",
    "कितने",
    "ऐसा",
    "ऐसी",
    "ऐसे",
    "काफी",
    "ज्यादा",
    "थोडा",
    "थोडी",
    "थोडे",
    "सिर्फ",
    "केवल",
    "लगभग",
    "करीब",
];

const DESCRIBING: [&str; 62] = [
    "पुराना",
    "पुरानी",
    "पुराने",
    "नया",
    "नई",
    "नए",
    "बडा",
    "बडी",
    "बडे",
    "छोटा",
    "छोटी",
    "छोटे",
    "लंबा",
    "लंबी",
    "लंबे",
    "ऊंचा",
    "ऊंची",
    "ऊंचे",
    "गहरा",
    "गहरी",
    "गहरे",
    "काला",
    "काली",
    "काले",
    "नीला",
    "नीली",
    "नीले",
    "लाल",
    "सफेद",
    "ठंडा",
    "ठंडी",
    "ठंडे",
    "सूखा",
    "सूखी",
    "सूखे",
    "टूटा",
    "टूटी",
    "टूटे",
    "बूढा",
    "बूढी",
    "बूढे",
    "अच्छा",
    "अच्छी",
    "अच्छे",
    "बुरा",
    "बुरी",
    "बुरे",
    "अजीब",
    "भारी",
    "विशाल",
    "अद्भुत",
    "खतरनाक",
    "तेज",
    "जल्दी",
    "धीरे",
    "अचानक",
    "तुरंत",
    "चुपचाप",
    "बिल्कुल",
    "अब",
    "अभी",
    "ठीक",
];

/// Whether a word only stresses the one before it, which may be waiting still:
/// *"कुछ ही | पलों में"*, *"एक भी | आदमी"*.
pub(crate) fn stresses(word: &str) -> bool {
    ["ही", "भी"].contains(&word)
}

/// Whether the `पर` at this place is *"but"*, which opens a clause, or *"on"*,
/// which leans on the word before it; `None` for any other word.
///
/// *"But"* begins a line, or comes after a mark or a verb: *"उसने बुलाया था पर
/// कोई नहीं आया"*.
pub(crate) fn is_but(words: &[&str], at: usize) -> Option<bool> {
    const TO_BE: [&str; 7] = ["है", "हैं", "था", "थी", "थे", "थीं", "हूं"];
    if bare(words.get(at)?) != "पर" {
        return None;
    }
    Some(at.checked_sub(1).is_none_or(|before| {
        let before = words[before];
        let word = bare(before);
        !before.ends_with(is_letter)
            || TO_BE.contains(&word.as_str())
            || ENDINGS.contains(&word.as_str())
    }))
}

/// Whether the word here is the `तो` that answers an *if* or a *when*: *"अगर
/// वह मुड़ता | तो सब देख लेता"*.
pub(crate) fn answers(words: &[&str], at: usize) -> bool {
    const ASKS: [&str; 5] = ["अगर", "यदि", "जब", "जैसे", "ज्योंही"];
    words.get(at).is_some_and(|word| bare(word) == "तो")
        && words[..at]
            .iter()
            .rev()
            .take_while(|word| !word.ends_with(['।', '.', '!', '?']))
            .any(|word| ASKS.contains(&bare(word).as_str()))
}

/// Whether the word is one that opens a clause, and only stresses or repeats
/// after a word that waits for more: *"वह | फिर कभी"*, *"तुम | तो जानते हो"*.
pub(crate) fn may_only_stress(word: &str) -> bool {
    ["फिर", "तो"].contains(&bare(word).as_str())
}

/// What a word waits for, or nothing if a line may end on it. A word with a
/// mark after it is ending something; only a title has a full stop of its own.
pub(crate) fn waits(word: &str) -> Option<Waits> {
    let stem = word.strip_suffix('.').filter(|stem| is_shortened(stem));
    let word = stem.unwrap_or(word);
    if !word.ends_with(is_letter) {
        return None;
    }
    let word = bare(word);
    let on = |list: &[&str]| list.contains(&word.as_str());
    if on(&TITLES) {
        Some(Waits::AName)
    } else if on(&BEFORE_A_NOUN) {
        Some(Waits::ItsNoun)
    } else if on(&BEFORE_THE_REST) {
        Some(Waits::TheRest)
    } else if on(&DESCRIBING) {
        Some(Waits::WhatItDescribes)
    } else {
        None
    }
}

/// What a span of time or a length is counted in, and what is said of so much
/// of it: *"तीन सौ साल | पुराना"*, *"सौ मील | दूर"*.
const UNITS: [&str; 17] = [
    "साल",
    "सालों",
    "महीने",
    "महीनों",
    "हफ्ते",
    "हफ्तों",
    "दिन",
    "दिनों",
    "घंटे",
    "घंटों",
    "मिनट",
    "सेकंड",
    "मील",
    "मीटर",
    "फुट",
    "गज",
    "कदम",
];
const AFTER_UNITS: [&str; 15] = [
    "पुराना",
    "पुरानी",
    "पुराने",
    "दूर",
    "ऊंचा",
    "ऊंची",
    "ऊंचे",
    "लंबा",
    "लंबी",
    "लंबे",
    "गहरा",
    "गहरी",
    "गहरे",
    "पीछे",
    "आगे",
];

/// Whether the two are one measurement.
pub(crate) fn measures(word: &str, next: &str) -> bool {
    word.ends_with(is_letter)
        && UNITS.contains(&bare(word).as_str())
        && AFTER_UNITS.contains(&bare(next).as_str())
}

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
    [&LEANS[..], &ENDINGS, &TRAILING]
        .iter()
        .any(|list| list.contains(&word.as_str()))
}

/// Spans of time that, followed by *"later"*, mean the story has moved on, and
/// how far, on the scale `accent` gives the English ones. A moment (*"एक पल
/// बाद"*) has not, and the first three are over within a scene.
const SPANS: [(f64, &[&str]); 4] = [
    (0.5, &["देर", "मिनट", "मिनटों"]),
    (1.2, &["घंटा", "घंटे", "घंटों"]),
    (1.6, &["दिन", "रात", "समय", "वक्त"]),
    (
        2.0,
        &[
            "दिनों",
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
        ],
    ),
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

/// How a verb ends that has not happened yet: *लौटूंगा*, *आएगी*, *करेंगे*. Not
/// every word in *गा* is one: *लगा* began, *भागा* ran, and *आगे* is ahead.
const TO_COME: [&str; 19] = [
    "ूंगा",
    "ूंगी",
    "ऊंगा",
    "ऊंगी",
    "ेगा",
    "ेगी",
    "एगा",
    "एगी",
    "ेंगे",
    "ेंगी",
    "एंगे",
    "एंगी",
    "ोगे",
    "ओगे",
    "ओगी",
    "होगा",
    "होगी",
    "होंगे",
    "होंगी",
];

fn is_to_come(word: &str) -> bool {
    TO_COME.iter().any(|end| word.ends_with(end))
}

/// Whether the narration says time has passed, or that the story is now
/// somewhere else: the Hindi of *"later"*, *"the next morning"*, *"that
/// night"*, *"three years passed"* and *"meanwhile"*.
#[must_use]
pub fn says_time_passed(text: &str) -> bool {
    let words = words(text);
    let is = |i: usize, own: &[&str]| words.get(i).is_some_and(|w| own.contains(&w.as_str()));
    (0..words.len()).any(|at| {
        // इस बीच, इसी बीच.
        gone_by(&words, at).is_some() || (is(at, &["इस", "इसी"]) && is(at + 1, &["बीच"]))
    }) || is(0, &["उधर"])
}

/// How long a time a line **opens** by saying has gone by (D-249): what a
/// dissolve is for. *"तीन दिन पहले"* is three days ago, *"तीन दिन बाद शादी
/// होगी"* has not come yet, *"अगली सुबह तक पैसे देने हैं"* is a deadline, *"इस
/// बीच"* is the same time in another place, and a time somebody only talks of
/// has not gone by either.
#[must_use]
pub fn opens_on_time_passed(text: &str) -> Option<f64> {
    let sentence = read(first_sentence(text));
    let has_to_be_done = |pair: &[(String, bool)]| {
        let (verb, says_so) = (pair[0].0.as_str(), pair[1].0.as_str());
        ["ना", "नी", "ने"].iter().any(|end| verb.ends_with(end))
            && ["है", "हैं", "चाहिए"].contains(&says_so)
    };
    if (sentence.iter()).any(|(w, _)| w == "पहले" || is_to_come(w))
        || sentence.windows(2).any(has_to_be_done)
    {
        return None;
    }
    // As far as somebody speaking, or *"that…"*.
    let opening: Vec<String> = sentence
        .into_iter()
        .take(6)
        .take_while(|(word, quoted)| !quoted && word != "कि")
        .map(|(word, _)| word)
        .collect();
    (0..opening.len())
        .filter_map(|at| gone_by(&opening, at))
        .reduce(f64::max)
}

/// How long a time the words at `at` say has gone by.
fn gone_by(words: &[String], at: usize) -> Option<f64> {
    let is = |i: usize, own: &[&str]| words.get(i).is_some_and(|w| own.contains(&w.as_str()));
    // कुछ देर बाद, तीन साल बाद, घंटों बाद; कुछ ही देर के बाद; कई दिन बीत गए.
    if let Some((long, _)) = SPANS.iter().find(|(_, own)| is(at, own)) {
        let later = is(at + 1, &["बाद"]) || (is(at + 1, &["के"]) && is(at + 2, &["बाद"]));
        return (later || is(at + 1, &PASSED)).then_some(*long);
    }
    // अगली सुबह, अगले दिन, अगले महीने.
    if is(at, &["अगला", "अगली", "अगले"]) {
        let day = is(at + 1, &["सुबह", "दिन", "रात", "शाम", "दोपहर"]);
        let long = is(at + 1, &["हफ्ते", "महीने", "साल"]);
        return (day || long).then_some(if long { 2.0 } else { 1.6 });
    }
    // उस रात, उसी शाम.
    (is(at, &["उस", "उसी"]) && is(at + 1, &["रात", "शाम", "सुबह"])).then_some(1.2)
}

/// The written sounds of something struck or gone off — *"धड़ाम!"* — and not of
/// a bell, a splash or a growl.
const STRUCK: [&str; 15] = [
    "धडाम",
    "धम",
    "धम्म",
    "धांय",
    "ठांय",
    "भडाम",
    "धूम",
    "बूम",
    "सटाक",
    "चटाक",
    "तडाक",
    "कडाक",
    "खटाक",
    "फटाक",
    "थड",
];

/// Where in a line a blow is heard, as a share of its words (D-249): only at
/// its head, where a line written for a recap puts it.
#[must_use]
pub fn sound_at(text: &str) -> Option<f64> {
    let (first, quoted) = read(text).into_iter().next()?;
    (!quoted && STRUCK.contains(&first.as_str())).then_some(0.0)
}

/// Whether the last word of a line is one, so that it falls on the next cut.
#[must_use]
pub fn ends_on_a_sound(text: &str) -> bool {
    let words = read(text);
    let struck = |(word, quoted): &(String, bool)| !quoted && STRUCK.contains(&word.as_str());
    words.len() > 1 && words.last().is_some_and(struck)
}

/// What a blow is in Hindi: not the word that announces one (*"अचानक"*), the
/// shock of a piece of news, or an attack that is only talked of.
const BLOWS: [&str; 14] = [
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
    "चकनाचूर",
    "ध्वस्त",
];
const BLOW_STARTS: [&str; 3] = ["टकरा", "पटक", "कुचल"];
/// Said of something that has not happened.
const NOT_SO: [&str; 8] = ["नहीं", "मत", "अगर", "शायद", "सकता", "सकती", "सकते", "मानो"];

/// Where in a line a blow is struck, as a share of its words (D-249).
#[must_use]
pub fn blow_at(text: &str) -> Option<f64> {
    let words = read(text);
    if (words.iter()).any(|(w, _)| NOT_SO.contains(&w.as_str()) || is_to_come(w)) {
        return None;
    }
    let at = words.iter().position(|(word, quoted)| {
        let strikes = BLOW_STARTS.iter().any(|start| word.starts_with(start));
        !quoted && (strikes || BLOWS.contains(&word.as_str()))
    })?;
    #[allow(clippy::cast_precision_loss)]
    let share = at as f64 / words.len() as f64;
    Some(share)
}

/// How a line opens that is somewhere else at the same time.
const MEANWHILE: [&[&str]; 6] = [
    &["इस", "बीच"],
    &["इसी", "बीच"],
    &["उधर"],
    &["दूसरी", "ओर"],
    &["दूसरी", "तरफ"],
    &["वहीं", "दूसरी"],
];

/// Whether a line opens by saying that the story is somewhere else (D-259):
/// *"इस बीच"*, *"उधर"*, *"दूसरी ओर"*.
#[must_use]
pub fn opens_elsewhere(text: &str) -> bool {
    let words = read(first_sentence(text));
    let opens = |own: &&[&str]| {
        let own = own.iter();
        words.len() > own.len()
            && words
                .iter()
                .zip(own)
                .all(|((w, quoted), o)| !quoted && w == o)
    };
    MEANWHILE.iter().any(opens)
}

/// All of a sudden, when a clause opens with it.
const SUDDENLY: [&str; 3] = ["अचानक", "एकाएक", "यकायक"];
/// What somebody does who is struck by something, by how it begins.
const STARTLED: [&str; 3] = ["चौंक", "ठिठक", "सहम"];
/// And who is afraid, or shouts.
const SHAKEN: [&str; 6] = ["कांप", "थरथरा", "चीख", "चिल्ला", "दहाड", "घबरा"];
/// What goes off.
const GOES_OFF: [&str; 3] = ["धमाका", "धमाके", "विस्फोट"];
/// What lightning does.
const LIGHTNING: [&str; 6] = ["गिरी", "कडकी", "चमकी", "कौंध", "कौंधी", "टूटी"];
/// Exclamations that nobody jumps at.
const CIVIL: [&str; 11] = [
    "हां",
    "जी",
    "धन्यवाद",
    "शुक्रिया",
    "नमस्ते",
    "ठीक",
    "अच्छा",
    "वाह",
    "बधाई",
    "बिल्कुल",
    "सही",
];

/// What makes a viewer jump in a Hindi line, and the byte it is said at, for the
/// Story camera (D-259, [`crate::shock`]).
pub(crate) fn jolt_at(text: &str) -> Option<(usize, Jolt)> {
    let words: Vec<(usize, String)> = placed(text).collect();
    let is = |at: usize, own: &[&str]| {
        (words.get(at)).is_some_and(|(_, word)| own.contains(&word.as_str()))
    };
    let shout = |(at, _): &(usize, String)| {
        let sentence = first_sentence(&text[*at..]);
        let said = self::words(sentence);
        let loud = text[at + sentence.len()..].starts_with('!');
        loud && said.len() <= 2 && !said.iter().any(|word| CIVIL.contains(&word.as_str()))
    };
    if words.first().is_some_and(shout) {
        let struck = is(0, &STRUCK);
        return Some((words[0].0, if struck { Jolt::Flash } else { Jolt::Bounce }));
    }
    if (words.iter()).any(|(_, w)| NOT_SO.contains(&w.as_str()) || is_to_come(w)) {
        return None;
    }
    // Who is saying it, word by word, so that talk of a thing is not the thing.
    let quoted: Vec<bool> = read(text).into_iter().map(|(_, quoted)| quoted).collect();
    (0..words.len()).find_map(|at| {
        let (byte, word) = &words[at];
        if quoted.get(at).copied().unwrap_or(false) {
            return None;
        }
        let begins = |own: &[&str]| own.iter().any(|own| word.starts_with(own));
        let opens = at == 0
            || text[..*byte]
                .trim_end()
                .ends_with([',', '\u{0964}', '.', '!', '?']);
        let near = |own: &[&str]| (at + 1..=at + 3).any(|k| is(k, own));
        let jolt = if is(at, &GOES_OFF) || (word == "बिजली" && near(&LIGHTNING)) {
            Jolt::Flash
        } else if (is(at, &SUDDENLY) && opens)
            || begins(&STARTLED)
            || (word == "सन्न" && is(at + 1, &["रह"]))
            || (["धडकन", "धडकनें", "दिल"].contains(&word.as_str()) && near(&["रुक", "थम", "बैठ"]))
        {
            Jolt::Land
        } else if begins(&SHAKEN) || BLOWS.contains(&word.as_str()) {
            Jolt::Shake
        } else {
            return None;
        };
        Some((*byte, jolt))
    })
}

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

/// Whether a line is about quiet, memory or time, with nothing shouted in it.
#[must_use]
pub fn is_quiet(text: &str) -> bool {
    !text.contains('!')
        && (words(text).iter().any(|w| CALM.contains(&w.as_str())) || says_time_passed(text))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every list is compared with folded words, so an entry with a nukta or a
    /// chandrabindu in it could never match anything.
    #[test]
    fn every_entry_is_written_the_way_words_are_compared() {
        let lists: [&[&str]; 20] = [
            &OPENERS,
            &LEADS,
            &LEANS,
            &ENDINGS,
            &SPANS.map(|(_, own)| own).concat(),
            &TO_COME,
            &PASSED,
            &STRUCK,
            &BLOWS,
            &BLOW_STARTS,
            &NOT_SO,
            &CALM,
            &SUDDENLY,
            &STARTLED,
            &SHAKEN,
            &GOES_OFF,
            &LIGHTNING,
            &CIVIL,
            &[
                "इस",
                "इसी",
                "दूसरी",
                "ओर",
                "तरफ",
                "वहीं",
                "बिजली",
                "सन्न",
                "धडकन",
                "दिल",
            ],
            &["बाद", "अगली", "बीच", "उधर", "पहले", "होगी"],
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

    /// D-249. A dissolve is for a line that opens on it, of a time longer than
    /// a scene, that has already gone by. The longer the time, the better the
    /// case for one.
    #[test]
    fn only_an_opening_that_skips_time_opens_on_it() {
        for (line, long) in [
            ("तीन साल बाद वो लौटा।", 2.0),
            ("फिर दो हफ़्ते बाद एक चिट्ठी आई।", 2.0),
            ("कई महीने बीत गए।", 2.0),
            ("अगली सुबह रोटी गायब थी।", 1.6),
            ("दो दिन बाद बारिश थमी, और सब बाहर भागे।", 1.6),
            ("उस रात कोई नहीं सोया।", 1.2),
            ("दस मिनट बाद फ़ोन बजा।", 0.5),
            ("कुछ देर बाद दरवाज़े पर दस्तक हुई।", 0.5),
            ("अगली सुबह उसे गाँव जाना था।", 1.6),
            ("अगले दिन वह सामने वाली दुकान पर जाता है।", 1.6),
        ] {
            assert_eq!(opens_on_time_passed(line), Some(long), "{line}");
        }
        for line in [
            "तीन दिन पहले वो लौटा था।",
            // It has not come yet, wherever the verb that says so stands.
            "तीन दिन बाद शादी होगी।",
            "उसने कहा कि वो ज़रूर तीन दिन बाद आएगा।",
            "तीन साल बाद वो अपने पुराने गाँव के उसी घर में लौटेगा।",
            // Or has to be done by then.
            "अगली सुबह तक तुम्हें पैसे देने हैं।",
            "अगले हफ़्ते तक यह पुल बनाना है।",
            "अगली सुबह तुम्हें स्कूल जाना चाहिए।",
            // Talk of a time.
            "\"तीन साल बाद मैं लौटूंगा,\" उसने कहा।",
            "“दो हफ़्ते बाद मेला है,” वीर बोला।",
            "वीर बोला, 'दो दिन बाद मिलते हैं।'",
            "माँ बोली कि दो दिन बाद चिट्ठी मिली।",
            // The same time, in another place.
            "इस बीच, बाकी लोग खाना खाने लगे थे।",
            "उधर, महल में सन्नाटा था।",
            // Its second sentence does.
            "वीर रुका। तीन साल बाद वो लौटा।",
            "",
        ] {
            assert_eq!(opens_on_time_passed(line), None, "{line}");
        }
    }

    #[test]
    fn what_somebody_says_is_not_what_happens() {
        let quoted = |text: &str| -> Vec<String> {
            let said = read(text).into_iter().filter(|(_, quoted)| *quoted);
            said.map(|(word, _)| word).collect()
        };
        assert_eq!(quoted("वो बोला, \"रुको ज़रा\" और चला गया।"), ["रुको", "जरा"]);
        assert_eq!(quoted("‘रुको’ वो बोला। “अब चलो।”"), ["रुको", "अब", "चलो"]);
        assert_eq!(quoted("Rohan's घर, 'पुराना घर' और गाँव"), ["पुराना", "घर"]);
        assert_eq!(
            first_sentence("तीन साल बाद... वो लौटा। अब?"),
            "तीन साल बाद... वो लौटा"
        );
        assert_eq!(first_sentence("\"रुको!\" वो बोला।"), "\"रुको");
    }

    #[test]
    fn a_blow_is_heard_and_seen_where_it_falls() {
        assert_eq!(sound_at("धड़ाम! दीवार टूट गई।"), Some(0.0));
        assert_eq!(
            sound_at("दरवाज़ा खुला। धड़ाम!"),
            None,
            "that is the next cut's"
        );
        assert!(ends_on_a_sound("दरवाज़ा खुला। धड़ाम!"));
        assert!(!ends_on_a_sound("धड़ाम!") && !ends_on_a_sound("घंटी बजी, टन!"));
        assert_eq!(sound_at("\"धड़ाम!\" बच्चा चिल्लाया।"), None);
        assert!(!ends_on_a_sound("बच्चा चिल्लाया, \"धड़ाम!\""));
        assert_eq!(blow_at("उसने एक मुक्का मारा।"), Some(0.5));
        assert_eq!(blow_at("गाड़ी पेड़ से टकराई।"), Some(0.75));
        for line in [
            // लाता is not लात, and सोमवार holds no blow.
            "वो रोज़ खाना लाता है!",
            "सोमवार को स्कूल खुलेगा!",
            // Announced, and not what was announced.
            "अचानक उसे एक बात सूझी!",
            // It has not happened.
            "अगर उसने लात मारी, तो दरवाज़ा टूटेगा।",
            "वो उसे मुक्का नहीं मार पाया।",
            "कल वो दरवाज़े पर एक लात मारेगा।",
            // Somebody is talking of one.
            "\"एक मुक्का और बस,\" वीर हँसा।",
            "He slammed the door!",
            "",
        ] {
            assert_eq!(blow_at(line), None, "{line}");
        }
    }

    #[test]
    fn quiet_is_read_off_the_line() {
        for line in [
            "फिर अचानक उसे याद आया।",
            "वो धीरे से मुस्कुराई।",
            "अगले दिन वो जल्दी उठा।",
        ] {
            assert!(is_quiet(line), "{line}");
        }
        for line in ["सुबह हो गई!", "वो कमरे में आया।", "He slammed the door!", ""]
        {
            assert!(!is_quiet(line), "{line}");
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

    /// D-259. What makes a viewer jump, and a change of place, in Hindi; and the
    /// same words where it has not happened or somebody only says it.
    #[test]
    fn a_hindi_line_jolts_and_moves_elsewhere_as_an_english_one_does() {
        for (line, wanted, at) in [
            ("घाट पर धमाका हुआ।", Jolt::Flash, "धमाका"),
            ("पेड़ पर बिजली गिरी।", Jolt::Flash, "बिजली"),
            ("अचानक दीया बुझ गया।", Jolt::Land, "अचानक"),
            ("वह चौंक गया।", Jolt::Land, "चौंक"),
            ("नाविक डर से कांपने लगा।", Jolt::Shake, "कांपने"),
            ("रुको! नाव मत खोलो।", Jolt::Bounce, "रुको"),
        ] {
            let (byte, jolt) = jolt_at(line).unwrap_or_else(|| panic!("{line}"));
            assert_eq!(jolt, wanted, "{line}");
            assert!(line[byte..].starts_with(at), "{line}: at {byte}");
        }
        for line in [
            "बूढ़े ने नदी को देखा और टोपी उठाई।",
            "धन्यवाद! रोटी अच्छी है।",
            "\"धमाका हुआ,\" उसने कहा।",
            "The boiler exploded.",
            "",
        ] {
            assert_eq!(jolt_at(line), None, "{line}");
        }
        assert!(opens_elsewhere("इस बीच, नाव टापू पर पहुंच गई।"));
        assert!(opens_elsewhere("उधर, कुत्ते जाग गए।"));
        assert!(!opens_elsewhere("नाव टापू पर पहुंच गई।"));
        assert!(!opens_elsewhere("इस नाव में पानी है।"));
    }
}
