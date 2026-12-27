//! What is in a picture, as far as the camera needs to know (D-254).
//!
//! The kit on this computer looks at each picture once and says where the heads
//! are, whether there is a thought bubble and where, what sort of moment it is,
//! and what the place looks like. This module is those answers, how they are
//! kept from one render to the next, and what a film's worth of them says that
//! one picture's cannot: that this is a fight and not only a hero with a fierce
//! face ([`telling`]), and that the story has moved somewhere else
//! ([`somewhere_else`]).

use crate::lettering::Area;

/// How many numbers a place is described in.
pub const PLACE_NUMBERS: usize = 32;

/// A thing found in a picture.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Spot {
    /// How sure the reader was, 0 to 1.
    pub sure: f64,
    /// Where, as shares of the picture.
    pub area: Area,
}

/// What CLIP saw in the picture as a whole, used alongside the narration's
/// words to steer the Recap camera and to tell a blow from a figure of speech.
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
    /// Action: pushes in, and quickly.
    Impact,
    /// Quiet: drifts, or eases out.
    Calm,
    /// Held steady, so that a system status panel can be read.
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

/// Read a scene's energy from its line and from what was seen in its picture.
///
/// A picture of action, or a line in which something is struck or broken
/// ([`crate::accent::strikes`]), is an [`SceneEnergy::Impact`]. When neither
/// is, a system status panel stays [`SceneEnergy::System`] so its text can be
/// read, and a quiet portrait or reflective line is [`SceneEnergy::Calm`].
///
/// The line used to be read for keywords — *hit*, *suddenly*, *shock* — which
/// made a scene of every one that so much as mentioned them (D-249).
#[must_use]
pub fn scene_energy(text: &str, visual: VisualMood) -> SceneEnergy {
    if visual == VisualMood::Impact || crate::accent::strikes(text) {
        SceneEnergy::Impact
    } else if visual == VisualMood::System {
        SceneEnergy::System
    } else if visual == VisualMood::Calm || is_quiet(text) || crate::hindi::is_quiet(text) {
        SceneEnergy::Calm
    } else {
        SceneEnergy::Normal
    }
}

/// More pictures of action than this share of a film, and one of them says
/// nothing about its scene.
const MOSTLY_ACTION: f64 = 0.34;

/// What the pictures of a film say about its scenes: what the kit saw in each,
/// and nothing where it says that of every other picture.
///
/// A picture tells a fight from a quiet room only where it stands out. In a
/// film whose hero is a monster, 77 of 120 pictures were *a monster, combat*
/// to the kit, with him sitting by a hospital bed in some of them; there the
/// line has to say that something is struck (D-254).
#[must_use]
pub fn telling(film: &[VisualMood]) -> Vec<VisualMood> {
    let action = film.iter().filter(|mood| **mood == VisualMood::Impact);
    #[allow(clippy::cast_precision_loss)]
    let common = film.len() >= 8 && action.count() as f64 > MOSTLY_ACTION * film.len() as f64;
    let told = |mood: &VisualMood| match mood {
        VisualMood::Impact if common => VisualMood::Normal,
        mood => *mood,
    };
    film.iter().map(told).collect()
}

/// Whether a line is about quiet, memory or time, with nothing shouted in it.
fn is_quiet(text: &str) -> bool {
    const WORDS: &str = "later meanwhile morning quietly softly slowly memory";
    const STARTS: &str = "peaceful calm remember dream";
    const PHRASES: [&str; 5] = [
        "the next day",
        "year later",
        "years passed",
        "year passed",
        "that night",
    ];
    let lower = text.to_lowercase();
    let quiet = lower
        .split(|c: char| !c.is_alphanumeric() && c != '\'' && c != '-')
        .any(|word| {
            WORDS.split_whitespace().any(|w| w == word)
                || STARTS
                    .split_whitespace()
                    .any(|start| word.starts_with(start))
        });
    !lower.contains('!') && (quiet || PHRASES.iter().any(|phrase| lower.contains(phrase)))
}

/// What the kit saw in one picture.
#[derive(Debug, Clone, PartialEq)]
pub struct Look {
    /// What CLIP saw in the picture as a whole.
    pub mood: VisualMood,
    /// The picture's two points of interest, Recap Forge's
    /// `saliency_points` (D-224), as fractions across and down: where to look
    /// when there is nobody in it.
    pub points: [(f64, f64); 2],
    /// Its thought bubble (D-223).
    pub bubble: Option<Spot>,
    /// Every head in it that is not in the bubble, a person's or a creature's,
    /// the most prominent first.
    pub heads: Vec<Spot>,
    /// What the place looks like, as a direction in [`PLACE_NUMBERS`]
    /// dimensions. Only ever compared: see [`somewhere_else`].
    pub place: Option<[i8; PLACE_NUMBERS]>,
}

impl Default for Look {
    /// A picture nobody has looked at.
    fn default() -> Self {
        Look {
            mood: VisualMood::Normal,
            points: [(0.5, 0.45), (0.5, 0.45)],
            bubble: None,
            heads: Vec::new(),
            place: None,
        }
    }
}

impl Look {
    /// The look as one line of its cache file, tab-separated: the mood, the
    /// four numbers of the points, the bubble, the heads and the place.
    #[must_use]
    pub fn line(&self) -> String {
        let spot = |s: &Spot| {
            let a = s.area;
            format!(
                "{:.4}/{:.4}/{:.4}/{:.4}/{:.4}",
                s.sure, a.left, a.top, a.right, a.bottom
            )
        };
        let or_none = |text: String| {
            if text.is_empty() {
                "-".to_owned()
            } else {
                text
            }
        };
        let [(ax, ay), (bx, by)] = self.points;
        let heads: Vec<String> = self.heads.iter().map(spot).collect();
        let place = self.place.map_or_else(String::new, |numbers| {
            numbers
                .iter()
                .map(|n| format!("{:02x}", n.to_le_bytes()[0]))
                .collect()
        });
        format!(
            "{}\t{ax:.4}\t{ay:.4}\t{bx:.4}\t{by:.4}\t{}\t{}\t{}",
            self.mood.as_str(),
            or_none(self.bubble.as_ref().map_or_else(String::new, spot)),
            or_none(heads.join(";")),
            or_none(place),
        )
    }

    /// A line written by [`Look::line`] or by the kit, or `None` for anything
    /// else: a file cut short is looked at again rather than trusted.
    #[must_use]
    pub fn parse(line: &str) -> Option<Self> {
        let fields: Vec<&str> = line.split('\t').collect();
        let [mood, ax, ay, bx, by, bubble, heads, place] = fields[..] else {
            return None;
        };
        let share = |text: &str| {
            let n = text.trim().parse::<f64>().ok()?;
            (0.0..=1.0).contains(&n).then_some(n)
        };
        let spot = |text: &str| {
            let numbers: Vec<f64> = text.split('/').map(share).collect::<Option<_>>()?;
            let [sure, left, top, right, bottom] = numbers[..] else {
                return None;
            };
            (left < right && top < bottom).then_some(Spot {
                sure,
                area: Area {
                    left,
                    top,
                    right,
                    bottom,
                },
            })
        };
        let mut heads: Vec<Spot> = match heads {
            "-" => Vec::new(),
            text => text.split(';').map(spot).collect::<Option<_>>()?,
        };
        heads.sort_by(|a, b| prominence(b).total_cmp(&prominence(a)));
        let place = match place.trim_end() {
            "-" => None,
            text => {
                let bytes: Vec<i8> = (0..text.len() / 2)
                    .map(|k| {
                        let byte = u8::from_str_radix(text.get(2 * k..2 * k + 2)?, 16).ok()?;
                        Some(i8::from_le_bytes([byte]))
                    })
                    .collect::<Option<_>>()?;
                Some(<[i8; PLACE_NUMBERS]>::try_from(bytes).ok()?)
            }
        };
        Some(Self {
            mood: VisualMood::parse(mood)?,
            points: [(share(ax)?, share(ay)?), (share(bx)?, share(by)?)],
            bubble: match bubble {
                "-" => None,
                text => Some(spot(text)?),
            },
            heads,
            place,
        })
    }
}

/// How much a head is what the picture is of: its size, a little less when it
/// is out at the side.
fn prominence(head: &Spot) -> f64 {
    let (x, _) = head.area.middle();
    head.area.height() * (1.0 - 0.5 * (x - 0.5).abs())
}

/// How many pictures on each side of a cut are compared to tell whether the
/// story has moved.
const AROUND: usize = 3;

/// How unlike the pictures before a cut the ones after it have to be. Of the 36
/// highest in three of the author's films, all above this but the last few, 35
/// were a new place by eye and one a green blast that filled its picture.
const ELSEWHERE: f64 = 0.70;

/// For every scene of a film, whether it is the first in a new place.
///
/// The pictures just before a cut are compared with the pictures just after it,
/// a few together so that one close-up does not count as a journey, and only
/// the greatest change among near neighbours is the move itself.
#[must_use]
pub fn somewhere_else(places: &[Option<[i8; PLACE_NUMBERS]>]) -> Vec<bool> {
    let mean = |some: &[Option<[i8; PLACE_NUMBERS]>]| {
        let mut sum = [0.0_f64; PLACE_NUMBERS];
        let mut any = false;
        for place in some.iter().flatten() {
            any = true;
            for (sum, n) in sum.iter_mut().zip(place) {
                *sum += f64::from(*n);
            }
        }
        any.then_some(sum)
    };
    let change: Vec<f64> = (0..places.len())
        .map(|at| {
            let before = mean(&places[at.saturating_sub(AROUND)..at]);
            let after = mean(&places[at..(at + AROUND).min(places.len())]);
            let (Some(a), Some(b)) = (before, after) else {
                return 0.0;
            };
            let dot = |a: &[f64; PLACE_NUMBERS], b: &[f64; PLACE_NUMBERS]| -> f64 {
                a.iter().zip(b).map(|(a, b)| a * b).sum()
            };
            let size = (dot(&a, &a) * dot(&b, &b)).sqrt();
            if size > 0.0 {
                1.0 - dot(&a, &b) / size
            } else {
                0.0
            }
        })
        .collect();
    (0..change.len())
        .map(|at| {
            let near = &change[at.saturating_sub(AROUND)..(at + AROUND + 1).min(change.len())];
            change[at] >= ELSEWHERE && near.iter().all(|other| *other <= change[at])
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn looked() -> Look {
        let spot = |sure, left, top, right, bottom| Spot {
            sure,
            area: Area {
                left,
                top,
                right,
                bottom,
            },
        };
        let mut place = [0_i8; PLACE_NUMBERS];
        for (k, n) in place.iter_mut().enumerate() {
            *n = i8::try_from(k * 7).unwrap_or(i8::MAX) - 100;
        }
        Look {
            mood: VisualMood::Impact,
            points: [(0.5474, 0.4151), (1.0, 0.3019)],
            bubble: Some(spot(0.9744, 0.669, 0.0253, 0.9719, 0.5178)),
            heads: vec![
                spot(0.9675, 0.3271, 0.3722, 0.4583, 0.608),
                spot(0.9646, 0.5643, 0.4548, 0.6595, 0.6285),
            ],
            place: Some(place),
        }
    }

    #[test]
    fn a_look_survives_its_own_cache_line() {
        let empty = Look::default();
        for look in [looked(), empty] {
            assert_eq!(Look::parse(&look.line()), Some(look));
        }
    }

    /// Whatever part of a line is missing or damaged, the picture is looked at
    /// again.
    #[test]
    fn a_damaged_line_is_not_believed() {
        let line = looked().line();
        for short in 1..line.len() {
            // A place cut at a whole number of bytes is still too short.
            assert_eq!(Look::parse(&line[..short]), None, "{short}");
        }
        for (from, to) in [
            ("impact", "fierce"),
            ("0.5474", "x"),
            ("0.6690", "1.6690"),
            ("0.9719", "0.1000"),
            (";", ";;"),
        ] {
            assert_eq!(Look::parse(&line.replacen(from, to, 1)), None, "{to}");
        }
    }

    #[test]
    fn the_largest_head_comes_first() {
        let mut look = looked();
        look.heads.reverse();
        let read = Look::parse(&look.line()).unwrap();
        assert!(read.heads[0].area.height() > read.heads[1].area.height());
    }

    /// Where the picture says "a monster, combat" of every other scene, only
    /// the line can say that this one is a blow.
    #[test]
    fn a_fierce_hero_is_not_a_fight() {
        let mut film = vec![VisualMood::Impact; 7];
        film.extend([VisualMood::Normal, VisualMood::Calm, VisualMood::System]);
        let told = telling(&film);
        assert!(told[..8].iter().all(|mood| *mood == VisualMood::Normal));
        assert_eq!(told[8..], film[8..]);
        // Where it is one in ten it is believed.
        let mut film = vec![VisualMood::Normal; 9];
        film.push(VisualMood::Impact);
        assert_eq!(telling(&film), film);
    }

    #[test]
    fn a_new_place_is_told_once_and_a_close_up_is_not_one() {
        let place = |k: usize, tilt: i8| {
            let mut own = [0_i8; PLACE_NUMBERS];
            own[k] = 120;
            own[(k + 5) % PLACE_NUMBERS] = tilt;
            Some(own)
        };
        let mut film: Vec<_> = (0..8_i8).map(|k| place(0, 5 * k)).collect();
        film.extend((0..8_i8).map(|k| place(9, 40 - 5 * k)));
        // One odd picture among the first eight.
        film[4] = place(20, 0);
        let moved = somewhere_else(&film);
        let at: Vec<usize> = (0..film.len()).filter(|k| moved[*k]).collect();
        assert_eq!(at, vec![8]);
        // Half unlike the ones before is the same place from another side.
        let turned = |k: usize| {
            let mut own = [0_i8; PLACE_NUMBERS];
            (own[0], own[3]) = if k < 8 { (120, 0) } else { (60, 104) };
            Some(own)
        };
        let film: Vec<_> = (0..16).map(turned).collect();
        assert!(somewhere_else(&film).iter().all(|moved| !moved));
        // Pictures nobody looked at say nothing.
        assert!(somewhere_else(&[None; 6]).iter().all(|m| !m));
        assert!(somewhere_else(&[]).is_empty());
    }

    /// D-236: a Hindi line says how hard its scene is, as an English one does.
    #[test]
    fn a_hindi_line_is_read_for_its_energy() {
        for (line, energy) in [
            ("धड़ाम! पूरी दीवार गिर गई।", SceneEnergy::Impact),
            ("कमरे में सन्नाटा छा गया।", SceneEnergy::Calm),
            ("वह बाज़ार से सब्ज़ी लाया।", SceneEnergy::Normal),
            ("अचानक उसे एक बात सूझी!", SceneEnergy::Normal),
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
        // D-249: said loudly, about nothing that was hit.
        assert_eq!(
            scene_energy("Suddenly, a shocking idea struck her!", VisualMood::Normal),
            SceneEnergy::Normal
        );
    }
}
