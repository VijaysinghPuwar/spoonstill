//! Whether a picture's thought bubble is trusted enough to move the camera to
//! (D-223).
//!
//! The kit on this computer reads each picture with CLIP and answers four
//! numbers; this decides what they are worth. The thresholds were measured on
//! the 280 pictures of the author's Samir chapter, each labelled by eye — 267
//! with a thought bubble and 13 without:
//!
//! - **Sureness.** No picture without a bubble scored above 0.11; the lowest
//!   with one scored 0.29. At [`MIN_PRESENCE`] none of the 13 is moved to.
//! - **Agreement.** The large and the small windows each find the bubble on
//!   their own; when they land more than [`MAX_APART`] apart the place is not
//!   trusted. That turned away the two pictures whose place was wrong.
//!
//! With both, 227 of the 267 bubbles are moved to and the rest keep their
//! ordinary move — a missed bubble costs a plain shot, a wrong one a camera
//! diving into a corner, so the rule leans the safe way.

/// How sure the reading must be that the picture holds a thought bubble.
pub const MIN_PRESENCE: f64 = 0.55;

/// How far apart the two independent guesses at the bubble's place may land,
/// in heights of the picture.
pub const MAX_APART: f64 = 0.25;

/// What CLIP saw in the picture as a whole, used alongside the narration's
/// words to steer Recap camera moves and cut pacing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum VisualMood {
    /// An ordinary scene with no dominant action, quiet room, or status screen.
    #[default]
    Normal,
    /// Combat, explosion, monster, energy blast, or crash.
    Impact,
    /// Quiet portrait, indoor conversation, meal, or reflection.
    Calm,
    /// A holographic or game-like system status window.
    System,
}

impl VisualMood {
    /// Stable cache and wire spelling.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            VisualMood::Normal => "normal",
            VisualMood::Impact => "impact",
            VisualMood::Calm => "calm",
            VisualMood::System => "system",
        }
    }

    /// Parse back what [`VisualMood::as_str`] or the helper wrote.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        match text.trim() {
            "normal" => Some(VisualMood::Normal),
            "impact" => Some(VisualMood::Impact),
            "calm" => Some(VisualMood::Calm),
            "system" => Some(VisualMood::System),
            _ => None,
        }
    }
}

/// Combined picture + narration energy for a Recap scene.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SceneEnergy {
    /// Balanced Recap pacing.
    #[default]
    Normal,
    /// Fast out-cubic push or hard/whip cut, with no floaty depth breath.
    Impact,
    /// Slower drift or pull, softer dissolves, fewer whips.
    Calm,
    /// Steady push or drift so a system status panel stays legible.
    System,
}

impl SceneEnergy {
    /// Stable short name for diagnostics.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            SceneEnergy::Normal => "normal",
            SceneEnergy::Impact => "impact",
            SceneEnergy::Calm => "calm",
            SceneEnergy::System => "system",
        }
    }
}

/// Read the scene's editing energy from both its narration text and what CLIP
/// saw in the picture.
///
/// Either an action picture (explosion, monster, punch, sword, blast) or an
/// impact line calls for [`SceneEnergy::Impact`]. When neither is an impact, a
/// system status panel stays [`SceneEnergy::System`] so its text can be read,
/// and a quiet portrait or reflective line becomes [`SceneEnergy::Calm`].
#[must_use]
pub fn scene_energy(text: &str, visual: VisualMood) -> SceneEnergy {
    let from_text = match text_energy(text) {
        // A Hindi line has no English words to read, and an English one no
        // Hindi: whichever has something to say, says it (D-236).
        SceneEnergy::Normal => crate::hindi::energy(text),
        read => read,
    };
    if visual == VisualMood::Impact || from_text == SceneEnergy::Impact {
        SceneEnergy::Impact
    } else if visual == VisualMood::System {
        SceneEnergy::System
    } else if visual == VisualMood::Calm || from_text == SceneEnergy::Calm {
        SceneEnergy::Calm
    } else {
        SceneEnergy::Normal
    }
}

fn text_energy(text: &str) -> SceneEnergy {
    const SOUND_WORDS: &[&str] = &[
        "whoosh", "woosh", "swoosh", "swish", "fwoosh", "chomp", "munch", "gulp", "crunch",
        "slurp", "boom", "bang", "crash", "slam", "thud", "thump", "wham", "bam", "pow", "whack",
        "smack", "crack", "snap", "clang", "clank", "ding", "zap", "roar", "rumble", "sizzle",
        "splash", "poof", "thwack", "kaboom", "screech", "growl", "click", "clack", "rip", "shing",
        "shwing", "swing", "whirr", "buzz", "hiss", "drip", "tap", "knock", "boing", "pop",
        "ka-boom", "ba-dum", "thunk", "clap", "creak", "rattle", "vroom", "ting", "plop", "squish",
        "tsk",
    ];
    const IMPACT_EXACT: &[&str] = &[
        "boom",
        "bang",
        "crash",
        "struck",
        "hit",
        "kaboom",
        "wham",
        "pow",
        "bam",
        "whack",
        "suddenly",
        "instantly",
    ];
    const IMPACT_PREFIX: &[&str] = &[
        "slam",
        "smash",
        "explo",
        "blast",
        "shatter",
        "punch",
        "kick",
        "strike",
        "slash",
        "stab",
        "roar",
        "thunder",
        "collaps",
        "erupt",
        "burst",
        "shock",
        "scream",
        "crush",
        "destroy",
        "annihilat",
    ];
    const CALM_EXACT: &[&str] = &[
        "later",
        "meanwhile",
        "morning",
        "quietly",
        "softly",
        "slowly",
        "memory",
    ];
    const CALM_PREFIX: &[&str] = &["peaceful", "calm", "remember", "dream"];
    const CALM_PHRASES: &[&str] = &[
        "the next day",
        "the next morning",
        "years later",
        "year later",
        "years passed",
        "year passed",
        "that night",
    ];

    let lower = text.to_lowercase();
    let tokens: Vec<&str> = lower
        .split(|c: char| !c.is_alphanumeric() && c != '\'' && c != '-')
        .filter(|w| !w.is_empty())
        .collect();
    if tokens.is_empty() {
        return SceneEnergy::Normal;
    }

    let is_impact = |w: &str| {
        IMPACT_EXACT.contains(&w) || IMPACT_PREFIX.iter().any(|prefix| w.starts_with(prefix))
    };
    let leading_sound = SOUND_WORDS.contains(&tokens[0]);
    let hits = tokens.iter().filter(|w| is_impact(w)).count();
    if hits >= 2 || (hits >= 1 && (leading_sound || lower.contains('!'))) {
        return SceneEnergy::Impact;
    }

    let is_calm =
        |w: &str| CALM_EXACT.contains(&w) || CALM_PREFIX.iter().any(|prefix| w.starts_with(prefix));
    if !lower.contains('!')
        && (tokens.iter().any(|w| is_calm(w)) || CALM_PHRASES.iter().any(|p| lower.contains(p)))
    {
        return SceneEnergy::Calm;
    }

    SceneEnergy::Normal
}

/// What the kit read in one picture.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Reading {
    /// How sure it is that there is a thought bubble, 0 to 1. Negative when
    /// the picture could not be read.
    pub presence: f64,
    /// Where, across, 0 at the left.
    pub x: f64,
    /// Where, down, 0 at the top.
    pub y: f64,
    /// How far apart its two guesses at the place landed.
    pub apart: f64,
    /// The picture's two points of interest, Recap Forge's
    /// `saliency_points` (D-224), as fractions across and down.
    pub points: [(f64, f64); 2],
    /// What CLIP saw in the picture as a whole.
    pub mood: VisualMood,
}

impl Reading {
    /// Where the bubble is, or `None` when the reading is not trusted.
    #[must_use]
    pub fn bubble(&self) -> Option<(f64, f64)> {
        let finite = [self.presence, self.x, self.y, self.apart]
            .iter()
            .all(|v| v.is_finite());
        let trusted = finite && self.presence >= MIN_PRESENCE && self.apart <= MAX_APART;
        trusted.then_some((self.x.clamp(0.0, 1.0), self.y.clamp(0.0, 1.0)))
    }

    /// The reading as one line of the cache: the eight numbers and the visual
    /// mood, tab-separated.
    #[must_use]
    pub fn line(&self) -> String {
        let [(ax, ay), (bx, by)] = self.points;
        format!(
            "{:.4}\t{:.4}\t{:.4}\t{:.4}\t{ax:.4}\t{ay:.4}\t{bx:.4}\t{by:.4}\t{}",
            self.presence,
            self.x,
            self.y,
            self.apart,
            self.mood.as_str()
        )
    }

    /// A line written by [`Reading::line`] or by the kit (with or without the
    /// ninth visual-mood field), or `None`.
    #[must_use]
    pub fn parse(fields: &[&str]) -> Option<Self> {
        let (nums, mood) = match fields {
            [presence, x, y, apart, ax, ay, bx, by] => {
                ([presence, x, y, apart, ax, ay, bx, by], VisualMood::Normal)
            }
            [presence, x, y, apart, ax, ay, bx, by, mood] => (
                [presence, x, y, apart, ax, ay, bx, by],
                VisualMood::parse(mood)?,
            ),
            _ => return None,
        };
        let n = |s: &str| s.trim().parse::<f64>().ok();
        Some(Self {
            presence: n(nums[0])?,
            x: n(nums[1])?,
            y: n(nums[2])?,
            apart: n(nums[3])?,
            points: [(n(nums[4])?, n(nums[5])?), (n(nums[6])?, n(nums[7])?)],
            mood,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reading(presence: f64, apart: f64) -> Reading {
        Reading {
            presence,
            x: 0.8,
            y: 0.25,
            apart,
            points: [(0.55, 0.40), (0.25, 0.43)],
            mood: VisualMood::Normal,
        }
    }

    #[test]
    fn only_a_sure_and_agreed_bubble_moves_the_camera() {
        assert!(reading(0.55, 0.25).bubble().is_some());
        assert!(reading(0.549, 0.1).bubble().is_none(), "not sure enough");
        assert!(
            reading(0.9, 0.251).bubble().is_none(),
            "the guesses disagree"
        );
        assert!(reading(-1.0, 0.0).bubble().is_none(), "unreadable picture");
        assert!(reading(f64::NAN, 0.0).bubble().is_none());
        assert_eq!(reading(0.9, 0.1).bubble(), Some((0.8, 0.25)));
    }

    #[test]
    fn a_reading_survives_its_own_cache_line() {
        let r = Reading {
            presence: 0.8123,
            x: 0.6071,
            y: 0.144,
            apart: 0.0661,
            points: [(0.5474, 0.4151), (1.0, 0.3019)],
            mood: VisualMood::Impact,
        };
        let line = r.line();
        let fields: Vec<&str> = line.split('\t').collect();
        assert_eq!(Reading::parse(&fields), Some(r));
        // Eight-column lines written by older caches still read as Normal.
        assert_eq!(
            Reading::parse(&fields[..8]),
            Some(Reading {
                mood: VisualMood::Normal,
                ..r
            })
        );
        assert_eq!(
            Reading::parse(&[
                "0.5", "0.5", "0.5", "0.1", "0.5", "0.5", "0.5", "0.5", "unknown"
            ]),
            None
        );
        assert_eq!(
            Reading::parse(&["0.5", "x", "0", "0", "0", "0", "0", "0"]),
            None
        );
        assert_eq!(Reading::parse(&["0.5", "0.5"]), None);
    }

    /// D-236: a Hindi line says how hard its scene is, as an English one does.
    #[test]
    fn a_hindi_line_is_read_for_its_energy() {
        for (line, energy) in [
            ("धड़ाम! पूरी दीवार गिर गई।", SceneEnergy::Impact),
            ("कमरे में सन्नाटा छा गया।", SceneEnergy::Calm),
            ("वह बाज़ार से सब्ज़ी लाया।", SceneEnergy::Normal),
        ] {
            assert_eq!(scene_energy(line, VisualMood::Normal), energy, "{line}");
        }
    }

    #[test]
    fn picture_and_line_energy_combine_with_impact_winning() {
        assert_eq!(
            scene_energy("He stood by the window.", VisualMood::Impact),
            SceneEnergy::Impact
        );
        assert_eq!(
            scene_energy("Suddenly the wall exploded!", VisualMood::Calm),
            SceneEnergy::Impact
        );
        assert_eq!(
            scene_energy("Boom. Everything shattered.", VisualMood::Normal),
            SceneEnergy::Impact
        );
        assert_eq!(
            scene_energy("Strength: 128. Spirit: 128.", VisualMood::System),
            SceneEnergy::System
        );
        assert_eq!(
            scene_energy("He looked at the ceiling.", VisualMood::Calm),
            SceneEnergy::Calm
        );
        assert_eq!(
            scene_energy("Quietly, he remembered that morning.", VisualMood::Normal),
            SceneEnergy::Calm
        );
        assert_eq!(
            scene_energy("He walked across the yard.", VisualMood::Normal),
            SceneEnergy::Normal
        );
    }
}
