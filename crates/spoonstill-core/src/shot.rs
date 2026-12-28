//! A shot of the Recap camera: where it is at every moment (D-254).
//!
//! A shot is a few places to be and when to be there. Between two of them the
//! camera goes at one pace, and every change of pace or direction is spread
//! over a little more than half a second, so it leaves a place gently, does not
//! slow down on the way, and goes round a corner rather than stopping at it.
//! Two places at the same moment are a cut inside the picture: the wide view,
//! then the face.
//!
//! **Where a shot ends, and how fast it is going there, does not depend on how
//! long it is.** The next scene draws the end of this one going on under its
//! transition, and may be drawn before this one's voice exists. So a shot
//! that turns out longer or shorter than planned ([`Shot::lasting`]) keeps its
//! last second or so and stretches what comes before.
//!
//! Which shot a scene gets is [`crate::direct`]'s to say. Pure.

use crate::phrase::{Script, inside_a_number, run_together};
use crate::window::Window;
use crate::{chapter, language};

/// The most places one shot goes to: twice each panel of a page (D-255), and all
/// of it.
pub const MOST_KEYS: usize = 16;

/// The share of a line that may come before it turns, for the camera to wait
/// for the turn: enough to have looked, and not so much that going closer is
/// rushed.
const TURN: std::ops::RangeInclusive<f64> = 0.18..=0.62;

/// How long the leg is that a shot ends on, in seconds: long enough to be drawn
/// under any transition, and short, because it is the part of a shot that does
/// not stretch. All that a scene lasts longer or shorter than was planned is
/// spread over what comes before it.
const LAST_LEG: f64 = 1.3;

/// How much faster than it was planned a shot is made at the most, when its
/// line turns out to be shorter.
const QUICKER: f64 = 1.4;

/// How long a page takes to go from one of its panels being lit to the next, in
/// seconds (D-255).
const LIT: f64 = 0.45;

/// In how many steps a change of pace is worked out.
const SOFT_STEPS: u32 = 16;

/// In how a line is said: the breath after a sentence, and the moment a scene
/// waits before the next one, in seconds.
const BREATH: f64 = 0.45;
const WAIT: f64 = 0.3;

/// A place to be, and when.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Key {
    /// When, in seconds from the shot's first frame.
    pub t: f64,
    /// Where.
    pub at: Window,
}

/// Which move.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ShotKind {
    /// Closer to somebody.
    Push,
    /// From somebody out to the whole picture.
    Pull,
    /// From a detail out to the whole picture, which is the surprise.
    Reveal,
    /// Across the picture, to whom it is about.
    Slide,
    /// From one face to another.
    Between,
    /// Up a figure to its face, or down from the sky to it.
    Tilt,
    /// To whoever is thinking or talking, and from them to the bubble (D-223).
    Bubble,
    /// Out of the bubble, to who says it or to the whole picture.
    Speaker,
    /// From the first thing that is said in the picture to the last.
    Read,
    /// The wide view, a cut, and the face: two shots of one picture.
    CutIn,
    /// A face, and nothing else: for a line that is over in a moment.
    Close,
    /// Slowly nowhere in particular: a quiet picture.
    Drift,
    /// The camera stays and the room turns round whoever is in it: the living
    /// picture (D-225) does the moving.
    Orbit,
    /// As good as still, because the picture says enough.
    Hold,
    /// A blow lands: closer at once, and then barely.
    Settle,
    /// Close for a moment, then out to the whole picture: what a blow did.
    Context,
    /// As good as still, so that the words in the picture can be read.
    Steady,
    /// Down a tall strip of panels, close enough to read it (D-246).
    Scroll,
    /// From panel to panel of a page ([`crate::tour`], D-255).
    Page,
    /// Into the smaller picture laid over a drawing ([`crate::inset`], D-256).
    Inset,
    /// A little closer all the time, and nothing else: most of what the Story
    /// camera does ([`crate::story`], D-259).
    Creep,
}

impl ShotKind {
    /// A short stable name, for logs and the segment key.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            ShotKind::Push => "push",
            ShotKind::Pull => "pull",
            ShotKind::Reveal => "reveal",
            ShotKind::Slide => "slide",
            ShotKind::Between => "between",
            ShotKind::Tilt => "tilt",
            ShotKind::Bubble => "bubble",
            ShotKind::Speaker => "speaker",
            ShotKind::Read => "read",
            ShotKind::CutIn => "cut-in",
            ShotKind::Close => "close-up",
            ShotKind::Drift => "drift",
            ShotKind::Orbit => "orbit",
            ShotKind::Hold => "hold",
            ShotKind::Settle => "settle",
            ShotKind::Context => "context",
            ShotKind::Steady => "steady",
            ShotKind::Scroll => "scroll",
            ShotKind::Page => "page",
            ShotKind::Inset => "inset",
            ShotKind::Creep => "creep",
        }
    }
}

/// Where a camera is going at some moment, in what the viewer sees move.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Travel {
    /// Across, in frame widths a second, right being positive.
    pub x: f64,
    /// Down, in frame heights a second.
    pub y: f64,
    /// Closer, as the share it grows by in a second.
    pub z: f64,
}

/// Which part of a page is being told at some moment: from one to another, or
/// the same one twice. 0 is all of it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Light {
    /// The one that was, and the one that is.
    pub from: usize,
    pub to: usize,
    /// How much of the way it is from the one to the other, 0 to 1.
    pub share: f64,
}

/// A whole shot.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Shot {
    /// Which move it is.
    pub kind: ShotKind,
    /// The places, in order; only the first [`Shot::count`] are used.
    keys: [Key; MOST_KEYS],
    /// How many: at least two.
    count: usize,
    /// Over how many seconds a change of pace or direction is spread.
    soft: f64,
    /// The middle of whom, or what, it is about, on the canvas.
    subject: (f64, f64),
    /// Into how many parts it takes a page, and which of them it is on at every
    /// place, counted from 1, or 0 for all of it (D-255).
    parts: u8,
    looks: [u8; MOST_KEYS],
    /// Whether it may look past the edge of the canvas ([`Shot::loose`]).
    loose: bool,
}

impl Shot {
    /// A shot through these places, in order, the last of them at its end.
    ///
    /// # Panics
    ///
    /// With fewer than two places, more than [`MOST_KEYS`], or two in the
    /// wrong order: a planner's mistake, which its tests would meet.
    #[must_use]
    pub fn new(kind: ShotKind, places: &[Key], soft: f64) -> Shot {
        assert!(
            (2..=MOST_KEYS).contains(&places.len()),
            "{} places",
            places.len()
        );
        assert!(
            places.windows(2).all(|two| two[0].t <= two[1].t)
                && places[places.len() - 2].t < places[places.len() - 1].t,
            "out of order: {places:?}"
        );
        let (count, end) = (places.len(), places[places.len() - 1]);
        let mut keys = [end; MOST_KEYS];
        keys[..count].copy_from_slice(places);
        let mut shot = Shot {
            kind,
            keys,
            count,
            soft: 0.0,
            subject: (end.at.x, end.at.y),
            parts: 0,
            looks: [0; MOST_KEYS],
            loose: false,
        };
        // A long last leg is passed through on the way to its end, and so is
        // the only one of a shot that is a single move.
        let long = shot.last_leg();
        if (long > LAST_LEG || count == 2) && count < MOST_KEYS {
            let last = LAST_LEG.min(long / 2.0);
            let from = shot.keys[count - 2].at;
            shot.keys[count - 1] = Key {
                t: end.t - last,
                at: from.toward(&end.at, 1.0 - last / long),
            };
            shot.count += 1;
        }
        // The last leg goes on at its own pace into the next scene, so nothing
        // before it may be felt at the end.
        shot.soft = soft.clamp(0.0, 2.0 * shot.last_leg());
        shot
    }

    /// The same shot, of this: whose depth stays in its place while the room
    /// moves ([`crate::living`]), and where a transition opens. Without it a
    /// shot is about the middle of where it ends.
    #[must_use]
    pub fn of(mut self, subject: (f64, f64)) -> Shot {
        self.subject = subject;
        self
    }

    /// The same shot, over a page in so many parts: which of them it is on at
    /// every place that it was made from, counted from 1, or 0 for all of it.
    #[must_use]
    pub fn through(mut self, parts: usize, looks: &[usize]) -> Shot {
        #[allow(clippy::cast_possible_truncation)]
        let look = |at: usize| looks.get(at).or(looks.last()).map_or(0, |look| *look as u8);
        self.parts = u8::try_from(parts).unwrap_or(0);
        self.looks = std::array::from_fn(look);
        self
    }

    /// The same shot, free to go past the edge of the canvas: for a camera that
    /// has something to show there. The Story camera (D-259) moves a picture
    /// about over a background that stays.
    #[must_use]
    pub const fn loose(mut self) -> Shot {
        self.loose = true;
        self
    }

    /// See [`Shot::loose`].
    #[must_use]
    pub const fn is_loose(&self) -> bool {
        self.loose
    }

    /// The same shot, with each of its quick moves begun at the nearest of some
    /// moments, when there is one within `within` seconds and room to go there:
    /// a caption that changes as the picture slides is one change and not two
    /// (D-259). Where and when it ends stays as it was.
    #[must_use]
    pub fn begun_at(mut self, moments: &[f64], within: f64) -> Shot {
        /// The longest move that is a quick one, and the least time to look at
        /// anything between two.
        const QUICK: f64 = 0.6;
        const ROOM: f64 = 0.35;
        for from in 1..self.count - 2 {
            let (a, b) = (self.keys[from], self.keys[from + 1]);
            let goes = a.at.apart(&b.at) + (a.at.w / b.at.w).ln().abs();
            if b.t <= a.t || b.t - a.t > QUICK || goes < 0.05 {
                continue;
            }
            // It is seen to begin when the first of the softness reaches it.
            let begins = a.t - self.soft / 2.0;
            let away = |moment: &f64| moment - begins;
            let Some(by) = (moments.iter().map(away))
                .min_by(|one, other| one.abs().total_cmp(&other.abs()))
                .filter(|by| by.abs() <= within)
            else {
                continue;
            };
            let (after, before) = (self.keys[from - 1].t + ROOM, self.keys[from + 2].t - ROOM);
            if a.t + by >= after && b.t + by <= before {
                self.keys[from].t += by;
                self.keys[from + 1].t += by;
            }
        }
        self
    }

    /// Into how many parts it takes a page: 0 for a picture that is one drawing.
    #[must_use]
    pub const fn parts(&self) -> usize {
        self.parts as usize
    }

    /// Which part of the page is being told, `seconds` from the first frame.
    /// The next one is lit on the way to it, by when the camera is there, and at
    /// once on a cut.
    #[must_use]
    pub fn light(&self, seconds: f64) -> Light {
        let keys = self.keys();
        let now = keys.iter().rposition(|key| key.t <= seconds).unwrap_or(0);
        let look = |at: usize| usize::from(self.looks[at]);
        let (from, to) = (look(now), look((now + 1).min(self.count - 1)));
        let share = if from == to {
            1.0
        } else {
            let way = keys[now + 1].t - keys[now].t;
            let lit = LIT.min(way);
            // Three quarters of the way along what is left of it.
            let from = keys[now].t + 0.75 * (way - lit);
            let share = ((seconds - from) / lit).clamp(0.0, 1.0);
            share * share * (3.0 - 2.0 * share)
        };
        Light { from, to, share }
    }

    /// The middle of whom, or what, it is about, on the canvas.
    #[must_use]
    pub const fn subject(&self) -> (f64, f64) {
        self.subject
    }

    /// The places in use.
    #[must_use]
    pub fn keys(&self) -> &[Key] {
        &self.keys[..self.count]
    }

    /// How long it is.
    #[must_use]
    pub fn seconds(&self) -> f64 {
        self.keys[self.count - 1].t
    }

    fn last_leg(&self) -> f64 {
        self.keys[self.count - 1].t - self.keys[self.count - 2].t
    }

    /// The closest it ever goes, as a zoom.
    #[must_use]
    pub fn closest(&self) -> f64 {
        self.keys().iter().map(|k| k.at.zoom()).fold(1.0, f64::max)
    }

    /// Whether it cuts inside the picture, and when.
    #[must_use]
    pub fn cuts_at(&self) -> Option<f64> {
        self.keys()
            .windows(2)
            .find(|two| is_a_cut(two))
            .map(|two| two[1].t)
    }

    /// Whether it cuts inside the picture between two moments: nothing that is
    /// seen of them belongs to one picture.
    #[must_use]
    pub fn cuts_within(&self, from: f64, to: f64) -> bool {
        self.keys()
            .windows(2)
            .any(|two| is_a_cut(two) && from < two[1].t && two[1].t <= to)
    }

    /// The shot, now that its narration has been measured.
    ///
    /// The last leg is as long as it was planned, so the shot ends where and
    /// as fast as it was going to; what comes before is stretched or squeezed
    /// into the rest. A line too short for that, by more than [`QUICKER`],
    /// leaves the beginning out: the shot is on its way when the scene begins.
    /// But never the first panel of a page: all of them are told (D-255), so
    /// that goes through every one of them, quicker.
    #[must_use]
    pub fn lasting(self, seconds: f64) -> Shot {
        let seconds = seconds.max(0.1);
        if self.parts > 0 && self.last_leg() > 0.4 * seconds {
            let mut shot = self;
            for key in &mut shot.keys[..shot.count] {
                key.t *= seconds / self.seconds();
            }
            return shot;
        }
        let before = |shot: &Shot| shot.seconds() - shot.last_leg();
        let left = seconds - self.last_leg();
        let mut shot = if self.parts == 0 && QUICKER * left < before(&self) {
            // Under the last leg, that is all there is, and not all of it.
            let some = if left > 0.0 { QUICKER * left } else { left };
            self.after(before(&self) - some)
        } else {
            self
        };
        let (planned, left) = (before(&shot), seconds - shot.last_leg());
        let end = shot.count - 1;
        shot.keys[end].t = seconds;
        for key in &mut shot.keys[..end] {
            key.t = if key.t < planned {
                key.t * left / planned
            } else {
                left
            };
        }
        shot
    }

    /// The same shot from some moment on, which is before its end.
    fn after(mut self, from: f64) -> Shot {
        let start = self.along(self.run(from), from);
        let gone = (self.keys().iter().take_while(|key| key.t <= from)).count();
        // Its first place is one of those that are gone, and its last is not.
        let gone = gone.clamp(1, self.count - 1);
        self.keys.copy_within(gone - 1..self.count, 0);
        self.looks.copy_within(gone - 1..self.count, 0);
        self.count -= gone - 1;
        for key in &mut self.keys[..self.count] {
            key.t = (key.t - from).max(0.0);
        }
        self.keys[0] = Key { t: 0.0, at: start };
        self
    }

    /// Where the camera is, `seconds` from the first frame. After the end it
    /// goes on as it was going, which is what the next scene draws under a
    /// transition.
    #[must_use]
    pub fn at(&self, seconds: f64) -> Window {
        let run = self.run(seconds);
        if self.soft < 1e-3 {
            return self.along(run, seconds);
        }
        // The average of where it would be over the moments around this one,
        // the near ones counting most. An average of windows that are all
        // canvas is all canvas.
        let (mut w, mut x, mut y) = (0.0, 0.0, 0.0);
        for step in 0..SOFT_STEPS {
            let off = (f64::from(step) + 0.5) / f64::from(SOFT_STEPS) - 0.5;
            let share = (1.0 + (std::f64::consts::TAU * off).cos()) / f64::from(SOFT_STEPS);
            let there = self.along(run, seconds + off * self.soft);
            w += share * there.w;
            x += share * there.x;
            y += share * there.y;
        }
        Window { w, x, y }
    }

    /// Where a camera that turned its corners sharply would be.
    fn along(&self, run: &[Key], seconds: f64) -> Window {
        if run.len() < 2 {
            return run[0].at;
        }
        let leg = (1..run.len() - 1).find(|to| seconds < run[*to].t);
        let to = leg.unwrap_or(run.len() - 1);
        let (a, b) = (&run[to - 1], &run[to]);
        let there = a.at.toward(&b.at, (seconds - a.t) / (b.t - a.t));
        if self.loose { there } else { there.inside() }
    }

    /// The places between two cuts inside the picture that hold at a moment.
    fn run(&self, seconds: f64) -> &[Key] {
        let keys = self.keys();
        let mut from = 0;
        for at in 1..keys.len() {
            if is_a_cut(&keys[at - 1..=at]) {
                if keys[at].t > seconds {
                    return &keys[from..at];
                }
                from = at;
            }
        }
        &keys[from..]
    }

    /// How the picture is seen to move as the shot ends.
    #[must_use]
    pub fn leaves(&self) -> Travel {
        let (a, b) = (
            self.at(self.seconds() - 0.05),
            self.at(self.seconds() + 0.05),
        );
        Travel {
            x: (b.x - a.x) / (0.1 * b.w),
            y: (b.y - a.y) / (0.1 * b.w),
            z: (a.w / b.w).ln() / 0.1,
        }
    }

    /// A stable description, for the segment key and the log.
    #[must_use]
    pub fn descriptor(&self) -> String {
        let keys: Vec<String> = self
            .keys()
            .iter()
            .map(|k| format!("{:.3}/{:.4}/{:.4}/{:.4}", k.t, k.at.w, k.at.x, k.at.y))
            .collect();
        let (x, y) = self.subject;
        let looks: String = if self.parts == 0 {
            String::new()
        } else {
            let looks = self.looks[..self.count].iter().map(u8::to_string);
            format!(":{}/{}", self.parts, looks.collect::<Vec<_>>().join("-"))
        };
        let loose = if self.loose { ":loose" } else { "" };
        format!(
            "{}:{}:{:.3}:{x:.4}/{y:.4}{looks}{loose}",
            self.kind.as_str(),
            keys.join(","),
            self.soft
        )
    }
}

/// Two places at one moment.
fn is_a_cut(two: &[Key]) -> bool {
    two[1].t <= two[0].t
}

/// A piece of a line as it is said: a word, as a rule.
struct Piece {
    /// Where it begins in the line, in bytes.
    from: usize,
    /// When it begins, and when it has been said, in seconds.
    begins: f64,
    ends: f64,
    /// Whether a sentence ends with it, or else a clause, and more is said.
    sentence: bool,
    clause: bool,
}

impl Piece {
    /// The middle of the pause after it.
    fn pause(&self) -> f64 {
        self.ends + if self.sentence { BREATH / 2.0 } else { 0.0 }
    }
}

/// How a line will be said, piece by piece, and how long all of it will take:
/// its characters at the pace its script is read at, a breath after every
/// sentence but the last, and the moment a scene waits before the next one.
///
/// Measured over 840 scenes of two films read by three voices: nine in ten
/// lasted between 0.88 and 1.12 times this in two of the voices, and the
/// fastest one takes a tenth less. Counting words alone (2.6 a second, as
/// before D-254) made it a sixth to a quarter too long, and every move faster
/// on the screen than it had been planned. And over 2,022 pauses in three films
/// half were heard within 0.10 to 0.14 s of where this puts them, film by film;
/// after a sentence, the count of words was two to three times as far off.
fn said(line: &str) -> (Vec<Piece>, f64) {
    // Characters a second, without the breaths. A character of Chinese is a
    // syllable or a word; and the scripts of India write a vowel as a sign of
    // its own.
    let pace = match language::of(line) {
        Some("zh") => 6.0,
        Some("ja") => 6.9,
        Some("ko") => 8.0,
        Some("hi" | "bn" | "pa" | "gu" | "or" | "ta" | "te" | "kn" | "ml" | "si") => 12.0,
        _ => 18.5,
    };
    let (mut texts, mut spaced) = (Vec::new(), Vec::new());
    let mut quoting = false;
    for token in line.split_whitespace() {
        for mut word in run_together(token, &mut quoting) {
            while let Some(at) = parted(word) {
                let (one, rest) = word.split_at(at);
                texts.push(one);
                spaced.push(false);
                word = rest;
            }
            texts.push(word);
            spaced.push(false);
        }
        if let Some(last) = spaced.last_mut() {
            *last = true;
        }
    }
    let says = |text: &&str| text.contains(char::is_alphanumeric);
    let first = texts.iter().position(says).unwrap_or(usize::MAX);
    let last = texts.iter().rposition(says).unwrap_or(0);
    let mut now = 0.0;
    let pieces = (texts.iter().enumerate())
        .map(|(at, text)| {
            let begins = now;
            #[allow(clippy::cast_precision_loss)]
            let ends = begins + text.chars().count() as f64 / pace;
            let more = first <= at && at < last;
            let sentence = more && chapter::sentence_ends_at(&texts, at);
            let clause = more && !sentence && parts(text);
            now = ends
                + if sentence { BREATH } else { 0.0 }
                + if spaced[at] { 1.0 / pace } else { 0.0 };
            Piece {
                from: text.as_ptr() as usize - line.as_ptr() as usize,
                begins,
                ends,
                sentence,
                clause,
            }
        })
        .collect::<Vec<_>>();
    let all = pieces.last().map_or(0.0, |piece| piece.ends);
    (pieces, all + WAIT)
}

/// The marks of Chinese and Japanese that part a line, which has no spaces.
const UNSPACED: [char; 6] = [
    '\u{3002}', '\u{ff01}', '\u{ff1f}', '\u{ff0c}', '\u{3001}', '\u{ff1b}',
];

/// Where a word is parted though it has no space in it: after such a mark, and
/// after a dash.
fn parted(word: &str) -> Option<usize> {
    let ends = |(at, c): (usize, char)| (at + c.len_utf8()).min(word.len());
    word.char_indices()
        .find(|(at, c)| {
            let after = &word[ends((*at, *c))..];
            let dash = *c == '\u{2014}' && !inside_a_number(&word[..*at], after);
            !after.is_empty() && (dash || UNSPACED.contains(c))
        })
        .map(ends)
}

/// Whether a clause ends with a piece.
fn parts(piece: &str) -> bool {
    chapter::ends_clause(piece) || piece.ends_with(UNSPACED)
}

/// How long a line will take to say, estimated before anything is spoken
/// ([`said`]). Four seconds for a line with nothing in it to say.
#[must_use]
pub fn estimated_seconds(narration: Option<&str>) -> f64 {
    let text = narration.unwrap_or_default();
    if text.contains(char::is_alphanumeric) {
        said(text).1
    } else {
        4.0
    }
}

/// When a line says the word at byte `at`, as a share of its length.
#[must_use]
pub fn when_said(narration: &str, at: usize) -> f64 {
    let (pieces, seconds) = said(narration);
    let piece = pieces
        .partition_point(|piece| piece.from <= at)
        .checked_sub(1);
    piece.map_or(0.0, |piece| pieces[piece].begins / seconds)
}

/// Where a line turns toward something, as a share of its length: *"He opened
/// the box — and it was empty."* `None` for a line that does not, or that does
/// too early to have looked or too late to go anywhere.
///
/// It is also where the voice waits, which is what makes it the moment to
/// move. A pair of dashes is a parenthesis, and turns nothing.
#[must_use]
pub fn turn(narration: &str) -> Option<f64> {
    let mut turns: Vec<usize> = Vec::new();
    // The dashes of the sentence being read.
    let mut dashes: Vec<usize> = Vec::new();
    let mut inside = false;
    for (at, c) in narration.char_indices() {
        let (before, after) = (&narration[..at], &narration[at + c.len_utf8()..]);
        let next = after.chars().next();
        let then_a_space = next.is_none_or(char::is_whitespace);
        // Not *7:30*, not *well-known* and not *1990–1995*.
        let long = matches!(c, '\u{2014}' | '\u{2013}') && !inside_a_number(before, after);
        let dash = long || (c == '-' && !inside && then_a_space);
        let waits =
            c == '\u{2026}' || (c == ':' && then_a_space) || (c == '.' && next == Some('.'));
        if dash {
            dashes.push(at);
        } else if waits {
            turns.push(at);
        }
        if dash || waits || c.is_whitespace() {
            inside = false;
        } else if c.is_alphanumeric() {
            inside = true;
        }
        if next.is_none() || (matches!(c, '.' | '!' | '?' | '\u{0964}') && then_a_space) {
            if let [only] = dashes[..] {
                turns.push(only);
            }
            dashes.clear();
        }
    }
    if turns.is_empty() {
        return None;
    }
    turns.sort_unstable();
    let (pieces, seconds) = said(narration);
    let when = |at: usize| {
        let piece = &pieces[pieces.partition_point(|p| p.from <= at).checked_sub(1)?];
        // At the end of a word, or a mark by itself after one.
        let word = narration[piece.from..at].contains(char::is_alphanumeric);
        Some(if word { piece.pause() } else { piece.begins } / seconds)
    };
    (turns.into_iter().filter_map(when)).find(|share| TURN.contains(share))
}

/// Everywhere a line could be parted between two of its words, as a share of its
/// length, and what that costs: nothing at the end of a sentence, a little where
/// a phrase ends, and more inside one ([`crate::phrase`]).
///
/// Two sentences typed without a space between them are two sentences here.
#[must_use]
pub fn partings(narration: &str) -> Vec<(f64, f64)> {
    let script = Script::new(narration);
    let (pieces, seconds) = said(script.text());
    let mut parted: Vec<(f64, f64)> = (script.costs().iter().enumerate())
        .filter_map(|(word, cost)| {
            let ends = script.ends(word);
            let piece = &pieces[pieces.partition_point(|p| p.from < ends).checked_sub(1)?];
            Some((piece.pause() / seconds, *cost))
        })
        .collect();
    // The line ends with its last word, and is not parted there.
    parted.pop();
    parted.dedup_by(|b, a| {
        let same = (b.0 - a.0).abs() < 1e-9;
        if same {
            a.1 = a.1.min(b.1);
        }
        same
    });
    parted
}

/// Where a line pauses, as shares of its length: the ends of its sentences, and
/// of its clauses where it has only one. When to cut inside a picture, or to
/// stop looking at one thing and go to the next.
#[must_use]
pub fn breaks(narration: &str) -> Vec<f64> {
    let (pieces, seconds) = said(narration);
    let after = |which: fn(&Piece) -> bool| -> Vec<f64> {
        let pauses = pieces.iter().filter(|piece| which(piece));
        pauses.map(|piece| piece.pause() / seconds).collect()
    };
    let sentences = after(|piece| piece.sentence);
    if sentences.is_empty() {
        after(|piece| piece.clause)
    } else {
        sentences
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn key(t: f64, w: f64, x: f64, y: f64) -> Key {
        Key {
            t,
            at: Window { w, x, y },
        }
    }

    /// The whole picture, a face, a bubble, and staying there.
    fn thought() -> Shot {
        Shot::new(
            ShotKind::Bubble,
            &[
                key(0.0, 1.0, 0.5, 0.5),
                key(0.8, 0.99, 0.5, 0.5),
                key(2.4, 0.66, 0.35, 0.42),
                key(3.2, 0.655, 0.35, 0.42),
                key(4.6, 0.55, 0.70, 0.30),
                key(6.0, 0.54, 0.70, 0.30),
            ],
            0.6,
        )
    }

    fn cut_in() -> Shot {
        Shot::new(
            ShotKind::CutIn,
            &[
                key(0.0, 1.0, 0.5, 0.5),
                key(2.0, 0.97, 0.5, 0.5),
                key(2.0, 0.60, 0.40, 0.40),
                key(5.0, 0.58, 0.40, 0.40),
            ],
            0.6,
        )
    }

    #[test]
    fn it_is_where_it_was_asked_to_be() {
        let shot = thought();
        for (t, w, x) in [(0.0, 1.0, 0.5), (2.8, 0.657, 0.35), (6.0, 0.54, 0.70)] {
            let at = shot.at(t);
            assert!(
                (at.w - w).abs() < 0.01 && (at.x - x).abs() < 0.01,
                "{t}: {at:?}"
            );
        }
    }

    /// No frame moves much further than the one before it, nor changes its
    /// pace all at once: measured on every frame at 30 a second.
    #[test]
    fn it_never_jerks() {
        let shot = thought();
        let at: Vec<Window> = (0..=195).map(|k| shot.at(f64::from(k) / 30.0)).collect();
        let step: Vec<f64> = at
            .windows(2)
            .map(|two| (two[1].x - two[0].x) / two[1].w)
            .collect();
        let quickest = step.iter().copied().map(f64::abs).fold(0.0, f64::max);
        let change = step
            .windows(2)
            .map(|two| (two[1] - two[0]).abs())
            .fold(0.0, f64::max);
        assert!(quickest < 0.02, "{quickest}");
        assert!(change < 0.12 * quickest, "{change} of {quickest}");
    }

    #[test]
    fn every_window_on_the_way_is_all_canvas() {
        let corners = Shot::new(
            ShotKind::Slide,
            &[
                key(0.0, 0.8, 0.4, 0.4),
                key(1.0, 0.8, 0.6, 0.4),
                key(1.4, 0.7, 0.65, 0.65),
                key(3.0, 0.5, 0.25, 0.75),
            ],
            0.9,
        );
        for shot in [thought(), cut_in(), corners] {
            for k in -10..=140 {
                let own = shot.at(f64::from(k) / 20.0);
                let area = own.area();
                assert!(area.left > -1e-9 && area.right < 1.0 + 1e-9, "{own:?}");
                assert!(area.top > -1e-9 && area.bottom < 1.0 + 1e-9, "{own:?}");
            }
        }
    }

    /// A cut inside the picture is between two frames, and both sides of it are
    /// already moving.
    #[test]
    fn a_cut_inside_the_picture_is_a_cut() {
        let shot = cut_in();
        assert_eq!(shot.cuts_at(), Some(2.0));
        assert!(shot.at(2.0 - 1e-6).w > 0.96 && shot.at(2.0).w < 0.61);
        assert!(shot.at(1.9).w > shot.at(1.99).w);
        assert!(shot.at(2.0).w > shot.at(2.1).w);
        assert_eq!(thought().cuts_at(), None);
    }

    /// The next scene knows only what was planned, and draws this one going on.
    #[test]
    fn how_a_shot_ends_does_not_depend_on_how_long_it_is() {
        let one = Shot::new(
            ShotKind::Push,
            &[key(0.0, 1.0, 0.5, 0.5), key(5.0, 0.8, 0.45, 0.42)],
            0.6,
        );
        for planned in [thought(), cut_in(), one] {
            for seconds in [0.1, 0.3, 0.8, 1.0, 1.31, 1.4, 2.6, 4.4, 5.5, 7.0, 60.0] {
                let shot = planned.lasting(seconds);
                assert!((shot.seconds() - seconds).abs() < 1e-9);
                for after in [0.0, 0.2, 0.7] {
                    let real = shot.at(seconds + after);
                    let known = planned.at(planned.seconds() + after);
                    assert!(
                        (real.w - known.w).abs() < 1e-9 && (real.x - known.x).abs() < 1e-9,
                        "{seconds} s, {after} after: {real:?} {known:?}"
                    );
                }
                let mut ordered = shot.keys().windows(2);
                assert!(ordered.all(|two| two[0].t <= two[1].t), "{shot:?}");
            }
        }
        // A cut stays a cut, and a shot asked for at its own length is itself.
        assert!(cut_in().lasting(8.0).cuts_at().is_some());
        assert!(cut_in().lasting(3.3).cuts_at().is_some());
        assert_eq!(thought().lasting(6.0), thought());
    }

    /// A line that turns out to be a third of what was thought, or nothing at
    /// all, is not a shot at three times the speed: it begins later.
    #[test]
    fn a_shot_for_a_short_line_begins_later_and_is_not_hurried() {
        let fastest = |shot: &Shot| {
            let frames = (0..=(shot.seconds() * 60.0) as u32).map(|k| f64::from(k) / 60.0);
            frames
                .filter(|t| !shot.cuts_within(*t, t + 1.0 / 60.0))
                .map(|t| shot.at(t).apart(&shot.at(t + 1.0 / 60.0)) * 60.0)
                .fold(0.0, f64::max)
        };
        for planned in [thought(), cut_in()] {
            for seconds in [0.1, 0.3, 0.8, 1.2, 1.5, 2.0, 3.0, 4.0, 5.0] {
                let shot = planned.lasting(seconds);
                let most = QUICKER * fastest(&planned) + 1e-6;
                assert!(fastest(&shot) <= most, "{seconds}: {shot:?}");
            }
        }
        // What it leaves out is the beginning: here the whole picture and the
        // way to the face.
        let late = thought().lasting(2.6);
        assert!((late.at(0.0).x - 0.35).abs() < 0.05, "{late:?}");
        // With a little less time than planned nothing is left out.
        assert!((thought().lasting(5.0).at(0.0).w - 1.0).abs() < 0.01);
    }

    #[test]
    fn it_says_how_it_leaves() {
        let right = Shot::new(
            ShotKind::Slide,
            &[key(0.0, 0.8, 0.4, 0.5), key(4.0, 0.8, 0.56, 0.5)],
            0.6,
        );
        let going = right.leaves();
        assert!(
            (going.x - 0.05).abs() < 1e-6 && going.z.abs() < 1e-9,
            "{going:?}"
        );
        let closer = Shot::new(
            ShotKind::Push,
            &[key(0.0, 1.0, 0.5, 0.5), key(4.0, 0.8, 0.5, 0.5)],
            0.6,
        );
        assert!((closer.leaves().z - (1.25_f64).ln() / 4.0).abs() < 1e-3);
    }

    #[test]
    fn a_line_turns_where_the_voice_waits() {
        let at = |line: &str| turn(line).map(|share| (share * 100.0).round());
        // Seventeen characters of thirty-seven, and the wait at the end.
        assert_eq!(
            at("He opened the box \u{2014} and it was empty."),
            Some(42.0)
        );
        // Too late to go anywhere.
        assert_eq!(at("There was only one way out of it: the window."), None);
        assert_eq!(at("He walked home."), None);
        // A pair of dashes is an aside.
        assert_eq!(
            at("The man \u{2014} old and tired \u{2014} sat down slowly."),
            None
        );
    }

    /// Where the voice pauses, in tenths of a second.
    fn pauses(line: &str) -> Vec<f64> {
        let seconds = estimated_seconds(Some(line));
        let tenths = |share: &f64| (share * seconds * 10.0).round();
        breaks(line).iter().map(tenths).collect()
    }

    #[test]
    fn a_line_breaks_at_its_sentences_and_else_at_its_commas() {
        // Thirteen characters, and half of the breath after them.
        assert_eq!(pauses("He looked up. And there it was."), [9.0]);
        assert_eq!(pauses("When he looked up, there it was."), [10.0]);
        // A number is not a pause, and the end of the line is not a break.
        assert!(pauses("It cost 1,000 coins.").is_empty());
        assert!(pauses("Run!").is_empty());
        assert!(pauses("He left. \u{2014}").is_empty());
        assert_eq!(pauses("वह रुका। फिर चला।"), [9.0]);
    }

    /// Two sentences with no space between them, as text pasted from a page has
    /// them, are paused between all the same, and a full stop inside a word is
    /// no pause.
    #[test]
    fn a_missing_space_does_not_hide_a_pause() {
        let apart = pauses("He looked up. And there it was.");
        assert_eq!(pauses("He looked up.And there it was."), apart);
        assert_eq!(pauses("\"He looked up.\"And there it was.").len(), 1);
        assert_eq!(pauses("\"He looked up?\"\"There it was.\"").len(), 1);
        assert!(pauses("The file e.g.Notes was empty").is_empty());
        assert!(pauses("It was version 2.5 of the map").is_empty());
    }

    /// The cheapest place to part a line is between its sentences, then at a
    /// comma, and then before the *and*; and never after its last word.
    #[test]
    fn a_line_can_be_parted_at_any_word_for_a_price() {
        let line = "He looked up, and the lamp went out and fell. It was dark.";
        let partings = partings(line);
        assert_eq!(partings.len(), line.split_whitespace().count() - 1);
        assert!(partings.windows(2).all(|two| two[0].0 < two[1].0));
        assert!(partings.iter().all(|(at, _)| (0.0..1.0).contains(at)));
        let after = |word: usize| partings[word].1;
        assert_eq!(after(9), 0.0, "fell.");
        assert!(after(9) < after(2) && after(2) < after(7) && after(7) < after(4));
        assert!((partings[9].0 - breaks(line)[0]).abs() < 1e-9);
        assert!(super::partings("").is_empty());
        assert!(super::partings("No.").is_empty());
    }

    /// What somebody says ends as a sentence does, whatever closes it, and a
    /// title ends nothing.
    #[test]
    fn a_quotation_ends_a_sentence_and_a_title_does_not() {
        assert_eq!(
            pauses("\"You came back.\" She put the lamp down. \"I had stopped counting.\"").len(),
            2
        );
        assert_eq!(pauses("\"Where are you going?\" he asked.").len(), 1);
        assert_eq!(pauses("(It was empty.) He left.").len(), 1);
        assert!(pauses("The guard told Mr. Chen that nobody had come home.").is_empty());
        assert!(pauses("The guard told J. Chen that nobody had come home.").is_empty());
        assert!(pauses("डॉ. चेन ने कहा कि कोई घर नहीं आया।").is_empty());
        // Chinese and Japanese write no spaces after a mark, nor English
        // around a dash.
        assert_eq!(pauses("他打开了箱子。里面是空的。").len(), 1);
        assert_eq!(pauses("老人は川を見つめて、帽子を手に取った。").len(), 1);
        assert_eq!(pauses("He opened the box\u{2014}it was empty."), [10.0]);
        assert!(pauses("It was so from 1990\u{2014}1995.").is_empty());
    }

    #[test]
    fn a_length_is_estimated_from_what_there_is_to_say() {
        // What these took to say, and the wait after them.
        for (line, seconds) in [
            ("Nobody talks.", 1.12),
            ("He smiles to himself. The timing is perfect.", 3.11),
            (
                "\"Then we take it ourselves,\" he says, and nobody answers him.",
                3.93,
            ),
            (
                "The leader draws a map in the dirt. Another nest, on the other side of the \
                 mine, was wiped out last week. What is left of it is hiding right here.",
                8.72,
            ),
            ("बूढ़े आदमी ने नदी को देखा और धीरे से अपनी टोपी उठाई।", 4.53),
            ("노인은 강을 바라보다가 천천히 모자를 집어 들었다.", 3.74),
            ("老人は川を見つめて、ゆっくりと帽子を手に取った。", 3.75),
            ("老人看着河水，慢慢地拿起了他的帽子。", 3.13),
            // Two sentences, and a breath between them.
            ("他打开了箱子。里面是空的。", 2.9),
        ] {
            let estimate = estimated_seconds(Some(line));
            let off = estimate / seconds;
            assert!(
                (0.85..1.18).contains(&off),
                "{line}: {estimate} for {seconds}"
            );
        }
        for nothing in [None, Some("  "), Some("\u{2014} \u{2026} !")] {
            assert!((estimated_seconds(nothing) - 4.0).abs() < 1e-12);
        }
    }

    /// Two panels, and the page first.
    fn a_page() -> Shot {
        let on = |t, w, x, y| Key {
            t,
            at: Window { w, x, y },
        };
        let keys = [
            on(0.0, 1.0, 0.5, 0.5),
            on(1.0, 0.99, 0.5, 0.5),
            on(1.8, 0.6, 0.35, 0.5),
            on(3.5, 0.59, 0.35, 0.5),
            on(4.4, 0.6, 0.65, 0.5),
            on(6.0, 0.59, 0.65, 0.5),
        ];
        Shot::new(ShotKind::Page, &keys, 0.55).through(2, &[0, 0, 1, 1, 2, 2])
    }

    /// All of it, then the first panel, then the second: the light gets there
    /// with the camera, takes less than half a second, and is out of nothing it
    /// is not on its way from.
    #[test]
    fn the_light_gets_there_with_the_camera() {
        let page = a_page();
        let light = |t: f64| {
            let Light { from, to, share } = page.light(t);
            (from, to, (share * 100.0).round() / 100.0)
        };
        assert_eq!(light(0.5), (0, 0, 1.0));
        assert_eq!((light(1.02).0, light(1.02).1), (0, 1));
        assert_eq!(light(1.2).2, 0.0);
        assert!(light(1.7).2 > 0.98);
        assert_eq!(light(1.8), (1, 1, 1.0));
        assert_eq!(light(3.8), (1, 2, 0.0));
        assert_eq!(light(4.4), (2, 2, 1.0));
        assert_eq!(light(6.0).1, 2);
        assert_eq!(light(60.0).2, 1.0);
        let mut last = page.light(0.0);
        for t in (1..700).map(|t| f64::from(t) / 100.0) {
            let now = page.light(t);
            let on = |light: &Light| {
                if light.share < 0.5 {
                    light.from
                } else {
                    light.to
                }
            };
            assert!(on(&now) >= on(&last), "{t}");
            last = now;
        }
    }

    /// A line said faster than it was planned for loses none of its panels, and
    /// one said slower stays on the last.
    #[test]
    fn a_page_keeps_every_panel_however_long_the_line_is() {
        for seconds in [2.5, 3.0, 4.0, 5.5, 6.0, 7.5, 12.0] {
            let page = a_page().lasting(seconds);
            assert!((page.seconds() - seconds).abs() < 1e-9);
            let mut lit = [0.0; 3];
            for t in 0..1000 {
                lit[page.light(f64::from(t) / 1000.0 * seconds).to] += seconds / 1000.0;
            }
            let least = lit.iter().copied().fold(f64::MAX, f64::min);
            assert!(least > 0.12 * seconds.min(6.0), "{seconds}: {lit:?}");
        }
    }

    /// Which panel is lit when is part of what a page's shot is; and a shot of
    /// one drawing says what it always has.
    #[test]
    fn a_page_is_told_apart_and_a_drawing_is_as_it_was() {
        let page = a_page();
        let plain = Shot::new(ShotKind::Page, page.keys(), 0.55);
        // It comes to rest over a place of its own, which is on the last panel too.
        assert_eq!(
            page.descriptor(),
            format!("{}:2/0-0-1-1-2-2-2", plain.descriptor())
        );
        let other = Shot::new(ShotKind::Page, page.keys(), 0.55).through(2, &[0, 0, 1, 1, 1, 2]);
        assert_ne!(page.descriptor(), other.descriptor());
        assert_eq!(
            plain.light(3.0),
            Light {
                from: 0,
                to: 0,
                share: 1.0
            }
        );
    }

    /// D-259. A quick slide waits for the caption that changes with it; a slow
    /// move does not, nor does one that would leave no time to look.
    #[test]
    fn a_quick_move_begins_with_the_words_and_a_slow_one_as_it_was() {
        let to = |x: f64| Window { w: 0.8, x, y: 0.5 };
        let slides = |leaves: f64, takes: f64| {
            let keys = [
                Key {
                    t: 0.0,
                    at: to(0.4),
                },
                Key {
                    t: leaves,
                    at: to(0.4),
                },
                Key {
                    t: leaves + takes,
                    at: to(0.6),
                },
                Key {
                    t: 5.0,
                    at: to(0.6),
                },
            ];
            Shot::new(ShotKind::Page, &keys, 0.2)
        };
        let quick = slides(2.1, 0.3);
        // It is seen to begin at 2.0, when the softness reaches it.
        let leaves = |shot: &Shot| (shot.keys()[1].t, shot.keys()[2].t);
        let near = |shot: Shot, a: f64| {
            let (from, until) = leaves(&shot);
            (from - a).abs() < 1e-9 && (until - a - 0.3).abs() < 1e-9
        };
        assert!(near(quick.begun_at(&[0.0, 1.8, 3.1], 0.35), 1.9));
        assert!(near(quick.begun_at(&[2.3], 0.35), 2.4));
        assert_eq!(quick.begun_at(&[0.0, 1.2, 3.1], 0.35), quick);
        assert_eq!(quick.begun_at(&[], 0.35), quick);
        let slow = slides(1.0, 2.0);
        assert_eq!(slow.begun_at(&[1.1], 0.35), slow);
        let late = slides(4.2, 0.3);
        assert_eq!(late.begun_at(&[4.35], 0.35), late, "no time to look at it");
        assert_eq!(quick.begun_at(&[2.3], 0.35).seconds(), 5.0);
    }

    /// D-259. Only a loose shot looks past the edge of the canvas, and it is not
    /// the same shot in a segment's key.
    #[test]
    fn only_a_loose_shot_goes_past_the_edge() {
        let past = Window {
            w: 1.0,
            x: 0.58,
            y: 0.5,
        };
        let keys = [
            Key {
                t: 0.0,
                at: Window::WHOLE,
            },
            Key { t: 2.0, at: past },
        ];
        let held = Shot::new(ShotKind::Page, &keys, 0.0);
        assert!((held.at(2.0).x - 0.5).abs() < 1e-9);
        assert!((held.loose().at(2.0).x - 0.58).abs() < 1e-9);
        assert_eq!(
            held.loose().descriptor(),
            format!("{}:loose", held.descriptor())
        );
        assert!(held.loose().lasting(4.0).is_loose());
    }

    /// D-259. A word is said after what is before it.
    #[test]
    fn a_word_is_said_at_its_place_in_the_line() {
        let line = "She put the lamp down. Then the boiler exploded.";
        assert!(when_said(line, 0) < 0.05);
        let at = when_said(line, line.find("exploded").expect("there"));
        assert!((0.6..0.95).contains(&at), "{at}");
        assert_eq!(when_said("", 0), 0.0);
    }
}
