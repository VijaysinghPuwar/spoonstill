//! How one scene gives way to the next, under the Recap camera (D-221).
//!
//! Four cuts, and no more. The first version ported all of Recap Forge's
//! eleven effects — glitch, light leak, iris, push, zoom-through and the rest —
//! and the author, watching the film, called them distracting, glitchy and
//! cheap-looking. Read frame by frame beside their own reference video, they
//! were right: the effects that read as editing are the ones a recap channel
//! uses on almost every cut, and the rest read as effects. What is kept:
//!
//! - **the zoom punch**, on most cuts — the look the author first asked for,
//!   112% easing to 100% over about six frames ([`crate::MotionSpec::punch_in`]);
//! - **a whip**, now and then and more when the line moves — the fast,
//!   motion-blurred slide of the reference at 15.4 s and 71.3 s;
//! - **a short dissolve**, for a softer change;
//! - **a dip to black**, only when the narration says time has passed;
//!
//! and the film opens out of black.
//!
//! Each cut is drawn **at the start of the incoming scene** from the outgoing
//! scene's last frame, held, as Recap Forge draws it — so every segment stays
//! its own, the scenes still render in parallel, and the film is still joined
//! by copying.
//!
//! Pure. The FFmpeg text is built here, like the camera's, so what a segment
//! is asked to draw is fixed by its inputs and pinned by tests.

use crate::bubble::SceneEnergy;
use crate::hash::fnv1a_fields;
use crate::hindi;

/// Which way a whip travels. Left means the pictures move towards the left
/// edge: the incoming one enters from the right.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Side {
    Left,
    Right,
}

impl Side {
    const fn as_str(self) -> &'static str {
        match self {
            Side::Left => "left",
            Side::Right => "right",
        }
    }
}

/// One cut's effect.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Transition {
    /// The film's first scene, out of black.
    FadeIn,
    /// A cut that lands with the camera's zoom punch.
    Punch,
    /// Both shots fly sideways, smeared by their speed.
    Whip(Side),
    /// A short crossfade.
    Dissolve,
    /// Down to black and up again: time has passed.
    DipBlack,
}

/// The kinds the chooser weighs, without their direction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Punch,
    Whip,
    Dissolve,
    DipBlack,
}

/// Seconds, and the weight a cut starts with. The punch's and the whip's
/// lengths are Recap Forge's; the dissolve is shorter than its 0.40 s, which
/// at an even speed left two scenes on screen at once for too long.
const KINDS: [(Kind, f64, f64); 4] = [
    (Kind::Punch, 0.23, 3.0),
    (Kind::Whip, 0.28, 1.2),
    (Kind::Dissolve, 0.25, 0.8),
    (Kind::DipBlack, 0.50, 0.0),
];

/// The opening fade's length.
const FADE_IN_SECONDS: f64 = 0.45;

impl Transition {
    /// A short stable name, for logs and the segment key.
    #[must_use]
    pub fn as_str(self) -> String {
        match self {
            Transition::FadeIn => "fade-in".into(),
            Transition::Punch => "punch".into(),
            Transition::Whip(side) => format!("whip-{}", side.as_str()),
            Transition::Dissolve => "dissolve".into(),
            Transition::DipBlack => "dip-black".into(),
        }
    }

    const fn kind(self) -> Option<Kind> {
        Some(match self {
            Transition::FadeIn => return None,
            Transition::Punch => Kind::Punch,
            Transition::Whip(_) => Kind::Whip,
            Transition::Dissolve => Kind::Dissolve,
            Transition::DipBlack => Kind::DipBlack,
        })
    }

    /// How long it lasts, before the scene's own length caps it.
    #[must_use]
    pub fn seconds(self) -> f64 {
        match self.kind() {
            None => FADE_IN_SECONDS,
            Some(kind) => KINDS
                .iter()
                .find(|(k, _, _)| *k == kind)
                .map_or(0.3, |(_, seconds, _)| *seconds),
        }
    }

    /// Whether the cut lands with the camera's zoom punch.
    #[must_use]
    pub const fn punches(self) -> bool {
        matches!(self, Transition::Punch)
    }

    /// Whether it is drawn from the previous scene's last frame. The rest are
    /// drawn on the incoming shot alone.
    #[must_use]
    pub const fn needs_previous(self) -> bool {
        matches!(
            self,
            Transition::Whip(_) | Transition::Dissolve | Transition::DipBlack
        )
    }

    /// Its length in frames for a scene of `scene_frames`: Recap Forge's
    /// rule, never fewer than three and never more than a third of the scene
    /// (35%), so a short shot is still mostly itself.
    #[must_use]
    pub fn frames(self, fps: u32, scene_frames: u32) -> u32 {
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let wanted = (self.seconds() * f64::from(fps)).round().max(3.0) as u32;
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let room = ((f64::from(scene_frames) * 0.35).floor() as u32).max(3);
        wanted.min(room).min(scene_frames.saturating_sub(1)).max(1)
    }

    /// The filter text that draws it, from the labelled incoming shot `new`
    /// and — for a transition that [`needs_previous`](Self::needs_previous) —
    /// the held outgoing frame `old`, into the label `out`. Every label is
    /// given bare, without brackets.
    ///
    /// `None` when the shot is its own transition: the punch is the camera's.
    /// Also `None` when the previous frame is needed and not given — a scene
    /// whose predecessor could not be measured cuts rather than guessing.
    #[must_use]
    pub fn graph(
        self,
        frames: u32,
        fps: u32,
        height: u32,
        new: &str,
        old: Option<&str>,
        out: &str,
    ) -> Option<String> {
        let frames = frames.max(1);
        let duration = f64::from(frames) / f64::from(fps);
        // Recap Forge's sizes are for a 1080-line frame.
        let k = f64::from(height) / 1080.0;
        let xfade = |name: &str, old: &str| {
            format!("[{old}][{new}]xfade=transition={name}:duration={duration:.6}:offset=0")
        };

        let body = match (self, old) {
            (Transition::Punch, _) => return None,
            (Transition::FadeIn, _) => format!("[{new}]fade=t=in:s=0:n={frames}"),
            (_, None) => return None,
            // Recap Forge's whip: a 61-pixel box blur at full speed — a
            // Gaussian of about 17.6 — rising and falling with the speed of
            // the move, sin(πp), set frame by frame and sideways only.
            (Transition::Whip(side), Some(old)) => {
                let steps: Vec<String> = (0..=frames)
                    .map(|n| {
                        let p = f64::from(n + 1) / f64::from(frames + 1);
                        let sigma = if n == frames {
                            0.0
                        } else {
                            17.6 * k * (std::f64::consts::PI * p).sin()
                        };
                        format!("{} gblur@tr sigma {sigma:.3}", at(n, fps))
                    })
                    .collect();
                // Off once the shot has landed. At a strength of nothing it
                // still worked on every frame left in the scene, which was
                // five sixths of what a whip cost to draw (D-239).
                format!(
                    "{},sendcmd=c='{}',gblur@tr=sigma=0:sigmaV=0:enable='lt(t,{})'",
                    xfade(&format!("slide{}", side.as_str()), old),
                    steps.join(";"),
                    at(frames, fps)
                )
            }
            (Transition::Dissolve, Some(old)) => xfade("fade", old),
            (Transition::DipBlack, Some(old)) => xfade("fadeblack", old),
        };
        // `xfade` works in full-resolution colour and hands back 4:4:4, which
        // the encoder's High profile refuses: every cut ends where the camera
        // chain does, in 4:2:0.
        Some(format!("{body},format=yuv420p[{out}];"))
    }
}

/// When frame `n` starts, half a frame early, so a command is in place before
/// the frame it is for arrives whatever the rounding of its timestamp.
fn at(n: u32, fps: u32) -> String {
    format!("{:.4}", (f64::from(n) - 0.5).max(0.0) / f64::from(fps))
}

/// The filter that holds the outgoing scene's last frame for a transition of
/// `frames`, from the `final_frame` chain ([`crate::motion::final_frame_filter`])
/// on input `input`, into `out`. One picture, repeated: no `-loop` on the
/// input (D-030), and a frame count that is the transition's own.
#[must_use]
pub fn held_frame(input: usize, final_frame: &str, frames: u32, fps: u32, out: &str) -> String {
    format!(
        "[{input}:v]{final_frame},loop=loop={frames}:size=1:start=0,setpts=N/({fps}*TB)[{out}];"
    )
}

/// Narration that says time has passed, as Recap Forge matches it.
const TIME: [&str; 9] = [
    "later",
    "meanwhile",
    "year",
    "years",
    "month",
    "months",
    "week",
    "weeks",
    "elsewhere",
];
const TIME_PHRASES: [&str; 8] = [
    "the next day",
    "the next morning",
    "the next night",
    "that night",
    "hour passed",
    "hours passed",
    "day passed",
    "days passed",
];
/// Narration that moves, as Recap Forge matches it.
const MOTION: [&str; 18] = [
    "ran", "rushed", "dashed", "charged", "sprinted", "flew", "leapt", "jumped", "lunged", "swung",
    "threw", "turned", "spun", "whipped", "zoomed", "raced", "chased", "fled",
];

fn words(text: &str) -> Vec<String> {
    text.split(|c: char| !c.is_alphanumeric() && c != '\'')
        .filter(|w| !w.is_empty())
        .map(str::to_lowercase)
        .collect()
}

/// The cut for every scene of a film, in order.
///
/// `scenes` holds each scene's narration and a stable seed for it — the same
/// film gives the same cuts on every machine. Most cuts punch. A whip or a
/// dissolve never follows itself, and three punches in a row make a fourth
/// less likely; a line that moves makes a whip likelier, and a line that
/// says time has passed dips to black or dissolves.
#[must_use]
pub fn plan(scenes: &[(&str, u64)]) -> Vec<Transition> {
    let neutral: Vec<(&str, SceneEnergy, u64)> = scenes
        .iter()
        .map(|(text, seed)| (*text, SceneEnergy::Normal, *seed))
        .collect();
    plan_with_energy(&neutral)
}

/// [`plan`], also shaded by each scene's visual and spoken [`SceneEnergy`]:
/// action impacts favour hard punches and whips over cross-fades, calm scenes
/// favour dissolves over whips, and system panels avoid unprompted whip blurs.
#[must_use]
pub fn plan_with_energy(scenes: &[(&str, SceneEnergy, u64)]) -> Vec<Transition> {
    let mut history: Vec<Kind> = Vec::new();
    let mut planned = Vec::with_capacity(scenes.len());
    for (index, (text, energy, seed)) in scenes.iter().enumerate() {
        if index == 0 {
            planned.push(Transition::FadeIn);
            continue;
        }
        let lower = text.to_lowercase();
        let said = words(text);
        let has = |list: &[&str]| said.iter().any(|w| list.contains(&w.as_str()));

        let mut weights: Vec<(Kind, f64)> = KINDS.iter().map(|(k, _, w)| (*k, *w)).collect();
        let mut set = |kind: Kind, f: &dyn Fn(f64) -> f64| {
            for (k, w) in &mut weights {
                if *k == kind {
                    *w = f(*w);
                }
            }
        };
        let time_skip = has(&TIME)
            || TIME_PHRASES.iter().any(|p| lower.contains(p))
            || hindi::says_time_passed(text);
        let moving = has(&MOTION) || hindi::moves(text);
        if time_skip {
            set(Kind::DipBlack, &|_| 8.0);
            set(Kind::Dissolve, &|w| w * 2.0);
        }
        if moving {
            set(Kind::Whip, &|w| w * 2.5);
        }
        if !time_skip {
            match energy {
                SceneEnergy::Impact => {
                    set(Kind::Punch, &|w| w * 1.4);
                    set(Kind::Whip, &|w| w * 1.6);
                    set(Kind::Dissolve, &|w| w * 0.35);
                }
                SceneEnergy::Calm => {
                    set(Kind::Dissolve, &|w| w * 1.8);
                    if !moving {
                        set(Kind::Whip, &|w| w * 0.5);
                    }
                }
                SceneEnergy::System => {
                    if !moving {
                        set(Kind::Whip, &|w| w * 0.4);
                    }
                }
                SceneEnergy::Normal => {}
            }
        }
        let last = history.last().copied();
        let punches = history
            .iter()
            .rev()
            .take_while(|k| **k == Kind::Punch)
            .count();
        for (kind, weight) in &mut weights {
            if *kind != Kind::Punch && Some(*kind) == last {
                *weight = 0.0;
            }
            if *kind == Kind::Punch && punches >= 3 {
                *weight *= 0.4;
            }
        }

        let total: f64 = weights.iter().map(|(_, w)| w).sum();
        let draw = fnv1a_fields(&[b"transition-v2", &seed.to_le_bytes()]);
        #[allow(clippy::cast_precision_loss)]
        let mut aim = (draw >> 11) as f64 / (1u64 << 53) as f64 * total;
        let mut chosen = Kind::Punch;
        for (kind, weight) in &weights {
            if *weight <= 0.0 {
                continue;
            }
            chosen = *kind;
            if aim < *weight {
                break;
            }
            aim -= weight;
        }
        history.push(chosen);
        let side = if (draw >> 7) & 1 == 0 {
            Side::Left
        } else {
            Side::Right
        };
        planned.push(match chosen {
            Kind::Punch => Transition::Punch,
            Kind::Whip => Transition::Whip(side),
            Kind::Dissolve => Transition::Dissolve,
            Kind::DipBlack => Transition::DipBlack,
        });
    }
    planned
}

#[cfg(test)]
mod tests {
    use super::*;

    fn film(n: usize, text: &str, salt: u64) -> Vec<Transition> {
        let scenes: Vec<(&str, u64)> = (0..n)
            .map(|i| (text, salt.wrapping_mul(1_000_003).wrapping_add(i as u64)))
            .collect();
        plan(&scenes)
    }

    #[test]
    fn a_film_opens_out_of_black_and_no_effect_follows_itself() {
        for salt in 0..50 {
            let cuts = film(60, "He walked into the room.", salt);
            assert_eq!(cuts[0], Transition::FadeIn);
            let kinds: Vec<Kind> = cuts[1..].iter().filter_map(|t| t.kind()).collect();
            for pair in kinds.windows(2) {
                assert!(
                    pair[0] == Kind::Punch || pair[0] != pair[1],
                    "salt {salt}: {:?} twice in {cuts:?}",
                    pair[0]
                );
            }
        }
    }

    #[test]
    fn the_same_film_cuts_the_same_way_every_time() {
        assert_eq!(film(30, "A line.", 7), film(30, "A line.", 7));
        assert_ne!(film(30, "A line.", 7), film(30, "A line.", 8));
    }

    /// Most cuts punch, and the rest are whips and dissolves — over a long
    /// film, all three, and the punch the most common.
    #[test]
    fn most_cuts_punch_and_some_whip_or_dissolve() {
        let cuts = film(301, "He walked into the room.", 3);
        let count = |kind: Kind| cuts.iter().filter(|t| t.kind() == Some(kind)).count();
        let (punch, whip, dissolve) =
            (count(Kind::Punch), count(Kind::Whip), count(Kind::Dissolve));
        assert_eq!(count(Kind::DipBlack), 0, "nothing said time passed");
        assert!(
            punch > whip && punch > dissolve,
            "{punch} {whip} {dissolve}"
        );
        assert!(
            punch > 150 && whip > 30 && dissolve > 20,
            "{punch} {whip} {dissolve}"
        );
    }

    /// "Years later" dips to black or dissolves 9.6 times in 13.8 (70%); a
    /// line that does not, never dips and dissolves 0.8 in 5.0 (16%).
    #[test]
    fn time_passing_is_told_by_the_cut() {
        let told = |line: &str| {
            (0..400u64)
                .filter(|salt| {
                    matches!(
                        plan(&[("Start.", *salt), (line, salt ^ 0xABCD)])[1],
                        Transition::DipBlack | Transition::Dissolve
                    )
                })
                .count()
        };
        let (later, plain) = (told("Years later, the city fell."), told("The city fell."));
        assert!(
            (240..=320).contains(&later),
            "{later} of 400, expected about 278"
        );
        assert!(
            (40..=90).contains(&plain),
            "{plain} of 400, expected about 64"
        );
    }

    /// D-236: the same film in Hindi is told the same way.
    #[test]
    fn a_hindi_film_marks_time_and_movement_as_an_english_one_does() {
        let share = |text: &str, kind: fn(&Transition) -> bool| {
            let film = film(400, text, 7);
            film.iter().filter(|t| kind(t)).count()
        };
        let dips = |t: &Transition| matches!(t, Transition::DipBlack);
        let whips = |t: &Transition| matches!(t, Transition::Whip(_));
        let (still, later) = ("वह कमरे में बैठा था।", "तीन दिन बाद वह कमरे में बैठा था।");
        assert!(share(later, dips) > share(still, dips) * 2, "time passing");
        let runs = "वह दौड़कर दरवाज़े तक पहुँचा।";
        assert!(share(runs, whips) > share(still, whips), "movement");
        assert_eq!(
            share(later, dips),
            share("Three days later he sat in the room.", dips),
            "Hindi and English read the same"
        );
    }

    #[test]
    fn a_short_scene_keeps_most_of_itself() {
        assert_eq!(Transition::Whip(Side::Left).frames(30, 300), 8);
        assert_eq!(Transition::Whip(Side::Left).frames(60, 300), 17);
        assert_eq!(Transition::DipBlack.frames(30, 20), 7);
        // Never fewer than three, and never the whole of a tiny scene.
        assert_eq!(Transition::Dissolve.frames(30, 4), 3);
        assert_eq!(Transition::Dissolve.frames(30, 2), 1);
    }

    #[test]
    fn the_whip_blur_rises_and_falls_and_ends_at_nothing() {
        let graph = Transition::Whip(Side::Right)
            .graph(8, 30, 1080, "cam", Some("old"), "vbase")
            .expect("a whip draws");
        assert!(graph.starts_with(
            "[old][cam]xfade=transition=slideright:duration=0.266667:offset=0,sendcmd=c='"
        ));
        assert!(
            graph.ends_with(
                ",gblur@tr=sigma=0:sigmaV=0:enable='lt(t,0.2500)',format=yuv420p[vbase];"
            ),
            "{graph}"
        );
        let sigmas: Vec<f64> = graph
            .split("gblur@tr sigma ")
            .skip(1)
            .map(|s| s.split([';', '\'']).next().unwrap().parse().unwrap())
            .collect();
        assert_eq!(sigmas.len(), 9);
        assert!(sigmas[0] < sigmas[3] && sigmas[3] > sigmas[7], "{sigmas:?}");
        assert!((sigmas[3] - 17.6 * (std::f64::consts::PI * 4.0 / 9.0).sin()).abs() < 0.01);
        assert_eq!(sigmas[8], 0.0);
    }

    #[test]
    fn a_punch_is_the_camera_and_a_missing_predecessor_is_a_cut() {
        assert_eq!(
            Transition::Punch.graph(7, 30, 1080, "cam", Some("old"), "v"),
            None
        );
        assert_eq!(
            Transition::Dissolve.graph(7, 30, 1080, "cam", None, "v"),
            None
        );
        assert_eq!(
            Transition::FadeIn
                .graph(13, 30, 1080, "cam", None, "v")
                .as_deref(),
            Some("[cam]fade=t=in:s=0:n=13,format=yuv420p[v];")
        );
        assert_eq!(
            Transition::Dissolve
                .graph(8, 30, 1080, "cam", Some("old"), "v")
                .as_deref(),
            Some("[old][cam]xfade=transition=fade:duration=0.266667:offset=0,format=yuv420p[v];")
        );
        assert!(Transition::Punch.punches() && !Transition::Punch.needs_previous());
        assert!(Transition::Dissolve.needs_previous() && !Transition::Dissolve.punches());
    }

    #[test]
    fn the_held_frame_is_one_picture_repeated_for_the_transition() {
        assert_eq!(
            held_frame(2, "scale=1:1", 8, 30, "old"),
            "[2:v]scale=1:1,loop=loop=8:size=1:start=0,setpts=N/(30*TB)[old];"
        );
    }

    #[test]
    fn visual_energy_steers_cuts_between_hard_impacts_and_soft_dissolves() {
        let run = |energy: SceneEnergy| {
            let scenes: Vec<(&str, SceneEnergy, u64)> = (0..400u64)
                .map(|i| ("A quiet line.", energy, i.wrapping_mul(1_000_003) ^ 0x5A5A))
                .collect();
            plan_with_energy(&scenes)
        };
        let impact = run(SceneEnergy::Impact);
        let calm = run(SceneEnergy::Calm);

        let impact_dissolves = impact
            .iter()
            .filter(|t| **t == Transition::Dissolve)
            .count();
        let calm_dissolves = calm.iter().filter(|t| **t == Transition::Dissolve).count();
        assert!(
            calm_dissolves > impact_dissolves * 3,
            "calm dissolves ({calm_dissolves}) should far exceed impact dissolves ({impact_dissolves})"
        );

        let impact_whips = impact
            .iter()
            .filter(|t| matches!(t, Transition::Whip(_)))
            .count();
        let calm_whips = calm
            .iter()
            .filter(|t| matches!(t, Transition::Whip(_)))
            .count();
        assert!(
            impact_whips > calm_whips * 2,
            "impact whips ({impact_whips}) should clearly exceed calm whips ({calm_whips})"
        );
    }
}
