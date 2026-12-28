//! What in a line makes a viewer jump, for the Story camera (D-259).
//!
//! Something goes off, somebody freezes, shouts or shakes with fear: about one
//! scene in fifty of the film this camera was measured on, and the picture then
//! jumps with it. A word is not enough. *"Lightning Blade"* is a spell, *"he
//! would explode"* has not happened, *"the lake froze"* is weather, and what
//! somebody says of a thing is not the thing. So every rule here asks who it
//! happens to, or whether it happened at all, and a line that is only lively has
//! nothing.
//!
//! Pure. Which scenes are then given it, and how far apart, is
//! [`crate::story`]'s to say.

use crate::accent::{self, Mark, NOT_SO, Word, among};
use crate::hindi;

/// What the picture does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Jolt {
    /// White, and the picture out of it: something goes off.
    Flash,
    /// The picture drops into its place: somebody is struck by something.
    Land,
    /// It swells and settles: a shout.
    Bounce,
    /// It trembles: fear, rage, a blow.
    Shake,
}

impl Jolt {
    /// A short stable name, for the log and the segment key.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Jolt::Flash => "flash",
            Jolt::Land => "land",
            Jolt::Bounce => "bounce",
            Jolt::Shake => "shake",
        }
    }
}

/// Something that makes a viewer jump.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Shock {
    pub(crate) jolt: Jolt,
    /// The byte of the line it is said at.
    pub(crate) at: usize,
    /// How strong it is, against the others of a film.
    pub(crate) weight: f64,
    /// What it was, for the log.
    pub(crate) because: &'static str,
}

/// Who can freeze, gasp and panic. A name is one as well.
const PEOPLE: &str = "i he she they we you everyone everybody someone somebody man woman boy girl \
    guard guards soldier soldiers student students crowd class people father mother brother \
    sister friend teacher professor king queen prince princess body whole room eyes hands legs \
    who and them him her elder elders disciple disciples master captain hunter hunters knight \
    knights warrior warriors examiner principal doctor nurse driver reporter reporters villagers \
    opponent enemy enemies clerk judge audience";

/// What may stand between them and what they do.
const ADVERBS: &str = "instantly immediately completely suddenly just almost all both even \
    simply abruptly finally still now then visibly nearly";

/// Said of a thing that goes off.
const GOES_OFF: &str = "explod detonat erupt";
/// The nouns of it.
const BLASTS: &str = "explosion explosions blast eruption shockwave lightning thunder";

/// Those who go off without anything breaking.
const CROWDS: &str = "crowd crowds room classroom class hall street army audience stadium arena \
    students soldiers players people everyone everybody company corporation internet chat city \
    shouting shouts cheers cheering applause laughter chaos uproar commotion murmurs whispers \
    argument fight protests gossip";

/// What is let loose in a story with powers in it.
const POWERS: &str = "power energy mana aura light lightning flame flames fire magic qi";

/// What people do with a voice when they are not talking.
const CRIES: &str = "screamed screams scream roared roars roar shrieked shrieks shriek bellowed \
    bellows howled howls yelled yells";

/// Fear and rage by name, as what somebody shakes *with* or is *in*.
const DREAD: &str = "fear terror horror rage fury anger dread panic";

/// Exclamations that nobody jumps at.
const CIVIL: &str = "yes yeah yep thanks thank hello hi hey good okay ok sure welcome \
    congratulations happy please great nice sorry right exactly cool perfect well morning";

/// The strongest thing in a line that makes a viewer jump.
pub(crate) fn shock(text: &str) -> Option<Shock> {
    let words = accent::read(text);
    let mut all: Vec<Shock> = (0..words.len())
        .filter_map(|at| happens(&words, at))
        .collect();
    all.extend(shouted(&words));
    all.extend(struck(&words));
    all.extend(hindi::jolt_at(text).map(|(at, jolt)| Shock {
        jolt,
        at,
        weight: 2.0,
        because: "a shock",
    }));
    // The first of the strongest: what comes second in a line is an echo.
    all.into_iter().reduce(|best, next| {
        if next.weight > best.weight + 1e-9 {
            next
        } else {
            best
        }
    })
}

/// The first blow of a line. What is both heard and seen to do something is
/// the strongest there is.
fn struck(words: &[Word]) -> Option<Shock> {
    let first = |is: fn(&[Word], usize) -> bool| {
        (0..words.len()).find(|at| is(words, *at) && !in_doubt(words, *at))
    };
    let (sound, force) = (first(accent::is_a_sound), first(lands_on_something));
    let at = sound.into_iter().chain(force).min()?;
    let both = sound.is_some() && force.is_some();
    Some(Shock {
        jolt: if sound.is_some() {
            Jolt::Flash
        } else {
            Jolt::Shake
        },
        at: words[at].at,
        weight: if both { 3.0 } else { 2.0 },
        because: "a blow",
    })
}

/// Whether the word at `at` is force, where that is the only witness there is:
/// the thing it is done to is right after it. *"She hit level three"* struck
/// nobody, and neither did *"he hit the log-in button"* or *"slick stones"*.
fn lands_on_something(words: &[Word], at: usize) -> bool {
    let is = |k: usize, list: &str| words.get(k).is_some_and(|word| among(list, &word.text));
    let pressed =
        is(at + 1, "log level levels rank a") || words.get(at + 1).is_some_and(|w| w.named);
    let goes_off = GOES_OFF.split_whitespace();
    let bursts = goes_off
        .into_iter()
        .any(|own| words[at].text.starts_with(own));
    let only_pressed = is(at, "hit hits") && pressed;
    // Somebody at the door, and a shutter in the wind.
    let only_knocks = is(at, "knock knocks knocked knocking") && is(at + 1, "on at against");
    accent::is_force(words, at)
        && !bursts
        && !is(at, "slick slicker")
        && !only_pressed
        && !only_knocks
}

/// What happens at one word of the narration.
fn happens(words: &[Word], at: usize) -> Option<Shock> {
    let word = &words[at];
    if word.quoted || word.named || in_doubt(words, at) {
        return None;
    }
    let is = |k: usize, list: &str| words.get(k).is_some_and(|word| among(list, &word.text));
    let before = |back: usize, list: &str| at >= back && is(at - back, list);
    let begins = |list: &str| {
        list.split_whitespace()
            .any(|own| word.text.starts_with(own))
    };
    let near = |reach: usize, list: &str| (at + 1..=at + reach).any(|k| is(k, list));
    let found = |jolt, weight, because| {
        Some(Shock {
            jolt,
            at: word.at,
            weight,
            because,
        })
    };
    let text = word.text.as_str();

    // Somebody: whoever stands before the word, past *instantly* and *all*.
    let mut who = at;
    while who > 0 && is(who - 1, ADVERBS) {
        who -= 1;
    }
    let person = |k: usize| words[k].named || is(k, PEOPLE);
    // *Everyone in the kitchen froze.*
    let in_a_place = who > 3
        && is(who - 3, "in at on around behind inside near")
        && is(who - 2, "the his her their this that");
    let somebody = who > 0 && (person(who - 1) || (in_a_place && person(who - 4)));

    // Something goes off; or a crowd does, which is a shout. A number that
    // explodes has only grown, and a room that explodes into silence has not.
    if begins(GOES_OFF)
        && !before(1, "had has have")
        && !is(at + 1, "to for by past from")
        && !near(
            4,
            "silence motion action movement laughter laughing tears with",
        )
    {
        let clause = (0..at).rev().take_while(|k| words[*k].mark < Mark::Comma);
        return if clause.into_iter().any(|k| is(k, CROWDS)) {
            found(Jolt::Bounce, 1.7, "a crowd roars")
        } else {
            found(Jolt::Flash, 2.5, "something goes off")
        };
    }
    if among(BLASTS, text) && !is(at + 1, "of radius damage magic spell attribute element") {
        let struck = near(
            3,
            "strikes struck strike splits split tore tears rips ripped flashes \
             flashed crashes crashed cracks cracked rocks rocked shakes shook booms boomed \
             explodes exploded hits hit roars rolled rolls lights lit",
        );
        let let_loose =
            before(1, "an a the massive huge deafening") && !among("lightning thunder", text);
        if struck || let_loose {
            return found(
                Jolt::Flash,
                if struck { 2.6 } else { 2.1 },
                "something goes off",
            );
        }
    }
    if among("burst bursts surge surges surged flash flood wave", text)
        && is(at + 1, "of")
        && (is(at + 2, POWERS) || is(at + 3, POWERS))
    {
        return found(Jolt::Flash, 2.1, "something goes off");
    }
    if among("surges surged erupts flares flared", text) && before(1, POWERS) {
        return found(Jolt::Flash, 2.1, "something goes off");
    }

    // Somebody is struck by something.
    if among("froze freezes", text) && somebody && !is(at + 1, "the his her their my over solid") {
        return found(Jolt::Land, 2.3, "somebody freezes");
    }
    if among("heart hearts", text)
        && near(
            3,
            "skips skip skipped stopped stops sank sinks dropped drops lurched leapt pounds",
        )
    {
        return found(Jolt::Land, 2.3, "a heart stops");
    }
    if text == "blood" && near(3, "cold ice") && near(2, "ran runs turned turns went goes") {
        return found(Jolt::Land, 2.3, "somebody's blood runs cold");
    }
    if text == "eyes" && near(2, "widen widens widened bulge bulged") {
        return found(Jolt::Land, 1.7, "somebody's eyes widen");
    }
    if among("jaw jaws", text) && near(2, "drop drops dropped fell falls hit hits") {
        return found(Jolt::Land, 1.8, "a jaw drops");
    }
    if among("stopped stops", text)
        && somebody
        && (is(at + 1, "dead cold") || (is(at + 1, "in") && is(at + 3, "tracks")))
    {
        return found(Jolt::Land, 2.0, "somebody stops dead");
    }
    if text == "suddenly" || (text == "sudden" && before(3, "all") && before(1, "a")) {
        // *Suddenly, the door opens*, and not *he suddenly felt tired*.
        let opens =
            word.first || words[at - 1].mark >= Mark::Comma || before(1, "then and but when");
        let opens = opens || text == "sudden";
        let from = match text {
            "sudden" => at - 3,
            _ if before(1, "then and but when") => at - 1,
            _ => at,
        };
        return opens.then_some(Shock {
            jolt: Jolt::Land,
            at: words[from].at,
            weight: 1.9,
            because: "all of a sudden",
        });
    }

    // Fear and rage.
    if among(CRIES, text) && somebody {
        return found(Jolt::Shake, 1.9, "somebody screams");
    }
    if (text.starts_with("trembl") || among("shakes shook shaking shudders shuddered", text))
        && near(3, DREAD)
    {
        return found(Jolt::Shake, 2.1, "somebody shakes");
    }
    if among("panics panicked", text) && somebody {
        return found(Jolt::Shake, 1.9, "somebody panics");
    }
    if among("in with pure sheer", text) && is(at + 1, "terror horror rage fury panic") {
        return found(Jolt::Shake, 1.8, "fear or rage");
    }
    None
}

/// Whether what is said at a word did not happen, by the words before it in its
/// clause.
fn in_doubt(words: &[Word], at: usize) -> bool {
    let clause = (0..at)
        .rev()
        .take_while(|k| words[*k].mark < Mark::Comma)
        .take(8);
    clause.into_iter().any(|k| {
        let text = words[k].text.as_str();
        let next_time = among("next every each", text) && among("time", &words[k + 1].text);
        among(NOT_SO, text) || text.ends_with("n't") || among("like as whenever", text) || next_time
    })
}

/// A shout by itself: *"Stop!"*, *"No way!"*. Said by somebody or told, it is
/// loud either way.
fn shouted(words: &[Word]) -> Option<Shock> {
    let mut from = 0;
    for at in 0..words.len() {
        if words[at].mark < Mark::Stop {
            continue;
        }
        let sentence = &words[from..=at];
        let civil = sentence.iter().any(|word| among(CIVIL, &word.text));
        if words[at].mark == Mark::Loud && sentence.len() <= 3 && !civil {
            #[allow(clippy::cast_precision_loss)]
            let short = 0.1 * (3 - sentence.len()) as f64;
            return Some(Shock {
                jolt: Jolt::Bounce,
                at: words[from].at,
                weight: 1.7 + short,
                because: "somebody shouts",
            });
        }
        from = at + 1;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn jolt(line: &str) -> Option<Jolt> {
        shock(line).map(|found| found.jolt)
    }

    /// Something goes off, somebody is struck by something, somebody shouts,
    /// somebody shakes: each is told by who it happens to.
    #[test]
    fn what_makes_a_viewer_jump_is_known_by_who_it_happens_to() {
        for (line, wanted) in [
            ("The boiler exploded.", Jolt::Flash),
            (
                "A deafening explosion threw them off the pier.",
                Jolt::Flash,
            ),
            ("Lightning struck the mast.", Jolt::Flash),
            ("A burst of golden light filled the chapel.", Jolt::Flash),
            ("Boom! The gate came down.", Jolt::Flash),
            ("The guard froze.", Jolt::Land),
            ("Everyone instantly froze.", Jolt::Land),
            ("Everyone in the kitchen froze.", Jolt::Land),
            ("His heart skipped a beat.", Jolt::Land),
            ("Her blood ran cold.", Jolt::Land),
            ("Suddenly, the lamp went out.", Jolt::Land),
            ("All of a sudden the dogs were quiet.", Jolt::Land),
            ("The captain stopped dead in the doorway.", Jolt::Land),
            ("\"Stop!\" The oars came up.", Jolt::Bounce),
            ("The crowd exploded into cheers.", Jolt::Bounce),
            ("She screamed and let go of the rope.", Jolt::Shake),
            ("He was trembling with rage.", Jolt::Shake),
            ("The villagers panicked.", Jolt::Shake),
        ] {
            assert_eq!(jolt(line), Some(wanted), "{line}");
        }
    }

    /// The same words where nothing happened: talk, weather, names, wishes,
    /// likenesses, numbers.
    #[test]
    fn a_strong_word_is_not_a_jolt_by_itself() {
        for line in [
            "The old man looked at the river, and then he picked up his hat.",
            "The boiler would explode by morning.",
            "If it erupts, we leave.",
            "It was like an explosion of colour.",
            "\"The boiler exploded,\" she told the clerk.",
            "Orders exploded from ten to two hundred.",
            "The kitchen exploded with laughter.",
            "The lake froze overnight.",
            "The water in the barrel froze.",
            "Nobody froze.",
            "He suddenly felt tired.",
            "He learned the Thunder Slash.",
            "\"Thank you!\" She took the bread.",
            "Good morning!",
            "She hit level three before supper.",
            "He crossed the slick stones.",
            "A shutter knocked against the wall.",
            "She knocked on the door twice.",
            "",
        ] {
            assert_eq!(jolt(line), None, "{line}");
        }
    }

    /// The strongest thing in a line is the one shown, where it is said.
    #[test]
    fn the_strongest_of_a_line_is_the_one_and_it_is_placed_where_it_is_said() {
        let line = "Suddenly, the powder store exploded.";
        let found = shock(line).expect("it explodes");
        assert_eq!(found.jolt, Jolt::Flash);
        assert_eq!(&line[found.at..], "exploded.");
        let line = "The door opened, and then suddenly, it was dark.";
        let found = shock(line).expect("it is sudden");
        assert_eq!(&line[found.at..], "then suddenly, it was dark.");
        // A shout is less than something going off, and something both heard
        // and seen is the most there is.
        let weight = |line: &str| shock(line).expect(line).weight;
        let (shout, blast, blow) = (
            weight("\"Wait!\" He ran."),
            weight("The boiler exploded."),
            weight("Crack! The rock split the hull in two."),
        );
        assert!(shout < blast && blast < blow, "{shout} {blast} {blow}");
    }
}
