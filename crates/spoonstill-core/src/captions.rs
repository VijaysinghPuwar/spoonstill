//! Subtitles: what to show, when, and in what style (D-106). Pure. No I/O.
//!
//! This module owns three separable things, and keeping them separate is the
//! point:
//!
//! - **[`SubtitleTheme`]** — the looks an operator can choose between,
//!   each resolving to a [`ThemeStyle`] of plain numbers and colours. Every
//!   length is a *fraction* of the output frame, never a pixel, so one theme
//!   means the same thing at 720p and at 4K and in all three of D-070's
//!   aspects.
//! - **[`timed`]**, **[`cues`]** and **[`word_timed`]** — one scene's caption
//!   text, cut into timed pieces where it reads best ([`crate::phrase`]) — and
//!   **[`srt`]**, the same pieces as a subtitle file.
//! - **[`SubtitleSpec`]** — what the cache key hashes, so that changing a theme
//!   re-renders and changing nothing does not (D-043).
//!
//! What is deliberately **not** here is anything that needs a font. Line
//! wrapping by real glyph metrics, and the rasterizing itself, live in
//! `spoonstill_media::caption`, because a font file is concrete and D-010 keeps
//! this crate free of concrete things. The division shows up in [`ThemeStyle`]:
//! `max_chars` is a *character budget* used to cut cues without measuring
//! anything, and the renderer re-wraps the result properly once it has metrics.
//! A look timed by the word is cut by what fits, and asks the renderer how wide
//! its words are ([`Measure`]).
//!
//! # Where the timings come from
//!
//! From the narration, where there is one to listen to (D-214). A voice stops
//! at a full stop and breathes at a comma, so a scene's words are cut at
//! those marks and each change between two cues is put on the pause the voice
//! made there — found in the samples by [`crate::speech`], which needs nobody's
//! word timings and so works for a supplied recording exactly as it does for
//! synthesized speech. [`timed`] is that.
//!
//! By character count, where there is not: a silent scene, or a caption that
//! is one cue and has no change to place. A cue's share of the scene is then
//! its share of the characters, which is what every scene had before D-214 —
//! stable, and still what [`cues`] returns.

use core::fmt;
use std::ops::Range;

use crate::chapter::{ends_clause, ends_sentence};
use crate::dialogue;
use crate::geometry::OutputSpec;
use crate::hindi;
use crate::lettering::Area;
use crate::phrase::{Room, Said, Script, Widths};
use crate::speech::{Pause, Speech};

/// Shortest a cue may stay on screen, in seconds.
///
/// Below this a caption reads as a flicker rather than as words. It is not a
/// clamp applied afterwards — it *bounds the cue count* in [`cues`], so the
/// text is cut into fewer, longer pieces rather than into pieces that are then
/// silently stretched into overlapping each other.
pub const MIN_CUE_SECONDS: f64 = 0.9;

/// Most cues one scene may produce.
///
/// Each cue costs the renderer one FFmpeg input and one `overlay` filter, so
/// this is a real resource bound rather than a taste one. It binds only on the
/// pathological scene D-095 describes — an hour of narration in a single row —
/// where cues become long rather than absent. A scene of ordinary length is
/// nowhere near it: at [`ThemeStyle::max_chars`] of around ninety, sixty cues
/// is some five thousand characters, about six minutes of speech.
pub const MAX_CUES: usize = 60;

/// A colour, straight 8-bit RGBA, not premultiplied.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Rgba {
    /// Red.
    pub r: u8,
    /// Green.
    pub g: u8,
    /// Blue.
    pub b: u8,
    /// Alpha. `0` means the element is off, which is how a theme declines an
    /// outline or a shadow without a second boolean to disagree with.
    pub a: u8,
}

impl Rgba {
    /// A colour from its four channels.
    #[must_use]
    pub const fn new(r: u8, g: u8, b: u8, a: u8) -> Self {
        Rgba { r, g, b, a }
    }

    /// Fully transparent — the "this theme has no such element" value.
    pub const NONE: Rgba = Rgba::new(0, 0, 0, 0);

    /// Whether this colour draws anything at all.
    #[must_use]
    pub const fn is_visible(self) -> bool {
        self.a > 0
    }
}

impl fmt::Display for Rgba {
    /// `#rrggbbaa`, which is what goes into the cache key and the logs.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "#{:02x}{:02x}{:02x}{:02x}",
            self.r, self.g, self.b, self.a
        )
    }
}

/// Which bundled face a theme draws with.
///
/// Named faces, not a numeric axis: the renderer holds real font files, and a
/// weight that does not exist would otherwise have to be faked by dilating the
/// glyph mask — which is what makes synthetic bold look like a mistake.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Weight {
    /// The lightest bundled weight.
    Regular,
    /// The default for captions: heavy enough to hold an edge against a busy
    /// photograph without reading as shouting.
    SemiBold,
    /// For themes whose whole idea is emphasis.
    Bold,
    /// Montserrat ExtraBold, the one face that is not Inter (D-208): the wide
    /// geometric caption recap channels use. Inter Bold behind it draws what
    /// Montserrat has no glyph for, so no character is lost by choosing it.
    Heavy,
    /// Fraunces SemiBold Soft: warm old-style display serif for fantasy and
    /// storybook narration, with Inter SemiBold and Noto Sans Devanagari behind
    /// it.
    Serif,
    /// Fraunces Black Soft: heavy high-contrast serif for title-card horror and
    /// dark-fantasy lines, with Inter Bold and Noto Sans Devanagari behind it.
    SerifBlack,
    /// Bebas Neue Regular: tall condensed display capitals for trailer and
    /// action lines, with Inter Bold and Noto Sans Devanagari behind it.
    Condensed,
    /// Orbitron Bold: geometric squared display capitals for LitRPG and sci-fi
    /// status windows, with Inter SemiBold and Noto Sans Devanagari behind it.
    Tech,
    /// Bangers: the slanted brush capitals of a comic's own lettering, with
    /// Inter Bold and Noto Sans Devanagari behind it (D-258).
    Comic,
    /// Noto Sans Black: heavy, upright and open, for a line of capitals that is
    /// read in a second, with Inter Bold and Noto Sans Devanagari behind it
    /// (D-259).
    Humanist,
}

impl Weight {
    /// Stable word for the cache key and the logs.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Weight::Regular => "regular",
            Weight::SemiBold => "semibold",
            Weight::Bold => "bold",
            Weight::Heavy => "heavy",
            Weight::Serif => "serif",
            Weight::SerifBlack => "serif-black",
            Weight::Condensed => "condensed",
            Weight::Tech => "tech",
            Weight::Comic => "comic",
            Weight::Humanist => "humanist",
        }
    }
}

impl fmt::Display for Weight {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// What sits behind the words.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Backdrop {
    /// Nothing. The text carries its own legibility through outline or shadow.
    None,
    /// A rounded rectangle hugging the text block.
    Fitted,
    /// A bar spanning the full frame width.
    Band,
}

impl Backdrop {
    /// Stable word for the cache key and the logs.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Backdrop::None => "none",
            Backdrop::Fitted => "fitted",
            Backdrop::Band => "band",
        }
    }
}

/// Where the caption block sits vertically.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Placement {
    /// Bottom of the frame — where a viewer looks for subtitles.
    Bottom,
    /// Top. For footage whose subject lives along the bottom edge.
    Top,
}

impl Placement {
    /// Stable word for the cache key, the logs and `project.yaml`.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Placement::Bottom => "bottom",
            Placement::Top => "top",
        }
    }

    /// Parse the `subtitles.position` cell. Case-insensitive.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        match text.trim().to_ascii_lowercase().as_str() {
            "bottom" => Some(Placement::Bottom),
            "top" => Some(Placement::Top),
            _ => None,
        }
    }

    /// Every placement, in the order a chooser should offer them.
    pub const ALL: [Placement; 2] = [Placement::Bottom, Placement::Top];

    /// The other end of the frame.
    #[must_use]
    pub const fn other(self) -> Self {
        match self {
            Placement::Bottom => Placement::Top,
            Placement::Top => Placement::Bottom,
        }
    }
}

impl fmt::Display for Placement {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// The twenty-eight caption looks.
///
/// They span the actual editorial decisions rather than arbitrary colours:
/// outlined or boxed, dark or light, quiet or loud, line-timed or word-timed,
/// there until the next one is or gone the way they came.
/// An operator picking between them is choosing how much the caption is allowed
/// to cover the picture and how closely it follows the voice.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SubtitleTheme {
    /// White text with a hard black edge and a soft drop shadow, no box. The
    /// broadcast default, and the one that covers least of the image.
    Classic,
    /// White text on a rounded translucent black plate that hugs the words.
    /// The most legible thing here over a bright or busy still.
    Boxed,
    /// White text on a black bar across the full width, flush to the edge.
    /// Documentary.
    Band,
    /// Near-black text on a warm off-white card. Editorial, and the only light
    /// theme — it reads as a printed caption rather than as television.
    Card,
    /// Heavy yellow with a thick black edge. Loud on purpose: social video,
    /// watched muted on a phone in daylight.
    Punch,
    /// Small, light, close to the edge, shadow only. For footage that should
    /// not have to share the frame.
    Minimal,
    /// Heavy white Montserrat with a thin crimson edge, one short line at a
    /// time (D-208). The manhwa and story-recap look: a few words per cue, so
    /// the eye catches the line without leaving the picture.
    Recap,
    /// Heavy white with a thick black edge and a hard drop shadow, one line.
    /// The loud short-form look, in white rather than [`SubtitleTheme::Punch`]'s
    /// yellow (D-208).
    Bold,
    /// Heavy white with a soft cyan halo and no dark edge — a neon sign rather
    /// than a subtitle. For night scenes and anything sci-fi (D-208).
    Glow,
    /// Heavy near-black on a white rounded tag that hugs a few words. The
    /// phone-editor look: reads over anything, covers little (D-208).
    Pill,
    /// Heavy white capitals with a thick black edge, three words at a time,
    /// and the word being said drawn yellow and a sixth bigger (D-220). The
    /// short-form recap look; timed by the word rather than by the cue. See
    /// [`SubtitleTheme::highlight`].
    Karaoke,
    /// One to three big words at a time, the group popping in from a little
    /// too large, the word being said in yellow. Recap Forge's "Clean · Word
    /// pop" (D-222).
    Pop,
    /// One line that builds word by word as it is said, each word popping in
    /// and the newest in yellow. Recap Forge's "Clean · Word reveal" (D-222).
    Reveal,
    /// White capitals with no edge, the word being said on a bright purple
    /// rounded box. Recap Forge's "Highlight Box", the CapCut look (D-222).
    WordBox,
    /// One line of white capitals with a dark-blue edge and a soft blue glow.
    /// Recap Forge's "Story Glow", after the story-recap channels (D-222).
    StoryGlow,
    /// Heavy Fraunces serif capitals in warm ivory with a deep crimson outline
    /// and dark drop shadow. Dark fantasy, thriller, and horror recaps.
    Stranger,
    /// Warm Fraunces serif in cream with a deep espresso outline; timed by the
    /// word, lighting the spoken word in warm gold. Fantasy and period dramas.
    Storybook,
    /// Tall condensed Bebas Neue capitals with wide letter tracking; timed by
    /// the word, lighting the spoken word in crimson. Action and trailer cuts.
    Cinematic,
    /// Geometric Orbitron capitals inside a translucent navy status plate with
    /// a crisp cyan border and ambient glow. LitRPG and manhwa system windows.
    System,
    /// The whole line at once on a quiet dark plate, grey, each word turning
    /// white as it is said and staying white. Nothing pops, grows or moves,
    /// and the plate holds the line apart from lettering in the picture
    /// (D-245).
    Lyric,
    /// A whole phrase in quiet white, on one line or two, there before it is
    /// said and gone once it has been read. A fine dark edge and a wide soft
    /// shadow in place of a plate, and nothing in it lights or moves: the one
    /// for an episode an hour long, where the picture is what is watched
    /// (D-248).
    Episode,
    /// [`SubtitleTheme::Episode`]'s phrase with the word being said in a pale
    /// gold, for reading along. No word changes size or place, so the eye may
    /// follow the gold or read straight past it (D-248).
    Follow,
    /// A few white capitals that spring up together and are gone with a snap;
    /// the word being said turns yellow and hops (D-258).
    Bounce,
    /// [`SubtitleTheme::Reveal`]'s line with a real pop in it: each word springs
    /// up from nothing as it is said, and the whole line pops away (D-258).
    WordPop,
    /// Yellow comic lettering with a hard black shadow, a few words at a time,
    /// springing up at a slant and snapping away. For manga and manhwa (D-258).
    Comic,
    /// A white speech balloon that pops up out of the bottom of the frame and
    /// is let down again, the word being said in red (D-258).
    Bubble,
    /// A word or two at a time, very large and red, landing from larger still.
    /// The loudest thing here, for a fight or a trailer (D-258).
    Slam,
    /// Whole phrases that rise into place as they fade in, and float off as
    /// they fade out: the quiet way in and out, for a long film (D-258).
    Float,
    /// One line of capitals at a time, white where somebody in the story is
    /// talking and yellow where it is told, with no movement at all: the
    /// captions of a long manhwa recap (D-259).
    Dialogue,
}

/// What captions have to keep clear of at one moment, as places on the frame.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct OnScreen {
    /// The rows of writing in the picture.
    pub writing: Vec<Area>,
    /// The faces in it.
    pub faces: Vec<Area>,
}

impl SubtitleTheme {
    /// Every theme, in the order a chooser should offer them.
    ///
    /// [`SubtitleTheme::Classic`] is first because it is the default, and the
    /// two made for a long narrated film come next.
    pub const ALL: [SubtitleTheme; 29] = [
        SubtitleTheme::Classic,
        SubtitleTheme::Episode,
        SubtitleTheme::Follow,
        SubtitleTheme::Dialogue,
        SubtitleTheme::Float,
        SubtitleTheme::Bounce,
        SubtitleTheme::WordPop,
        SubtitleTheme::Comic,
        SubtitleTheme::Bubble,
        SubtitleTheme::Slam,
        SubtitleTheme::Boxed,
        SubtitleTheme::Band,
        SubtitleTheme::Card,
        SubtitleTheme::Punch,
        SubtitleTheme::Minimal,
        SubtitleTheme::Recap,
        SubtitleTheme::Bold,
        SubtitleTheme::Glow,
        SubtitleTheme::Pill,
        SubtitleTheme::Karaoke,
        SubtitleTheme::Pop,
        SubtitleTheme::Reveal,
        SubtitleTheme::WordBox,
        SubtitleTheme::StoryGlow,
        SubtitleTheme::Stranger,
        SubtitleTheme::Storybook,
        SubtitleTheme::Cinematic,
        SubtitleTheme::System,
        SubtitleTheme::Lyric,
    ];

    /// The name in `project.yaml`, on the command line, and in the cache key.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            SubtitleTheme::Classic => "classic",
            SubtitleTheme::Boxed => "boxed",
            SubtitleTheme::Band => "band",
            SubtitleTheme::Card => "card",
            SubtitleTheme::Punch => "punch",
            SubtitleTheme::Minimal => "minimal",
            SubtitleTheme::Recap => "recap",
            SubtitleTheme::Bold => "bold",
            SubtitleTheme::Glow => "glow",
            SubtitleTheme::Pill => "pill",
            SubtitleTheme::Karaoke => "karaoke",
            SubtitleTheme::Pop => "pop",
            SubtitleTheme::Reveal => "reveal",
            SubtitleTheme::WordBox => "wordbox",
            SubtitleTheme::StoryGlow => "storyglow",
            SubtitleTheme::Stranger => "stranger",
            SubtitleTheme::Storybook => "storybook",
            SubtitleTheme::Cinematic => "cinematic",
            SubtitleTheme::System => "system",
            SubtitleTheme::Lyric => "lyric",
            SubtitleTheme::Episode => "episode",
            SubtitleTheme::Follow => "follow",
            SubtitleTheme::Bounce => "bounce",
            SubtitleTheme::WordPop => "wordpop",
            SubtitleTheme::Comic => "comic",
            SubtitleTheme::Bubble => "bubble",
            SubtitleTheme::Slam => "slam",
            SubtitleTheme::Float => "float",
            SubtitleTheme::Dialogue => "dialogue",
        }
    }

    /// One line an operator can choose between, for `still subtitles` and the
    /// window's theme list.
    #[must_use]
    pub const fn description(self) -> &'static str {
        match self {
            SubtitleTheme::Classic => {
                "White with a black edge and a soft shadow. No box — covers the least image."
            }
            SubtitleTheme::Boxed => {
                "White on a rounded translucent black plate. The most legible over a busy still."
            }
            SubtitleTheme::Band => "White on a black bar across the full width. Documentary.",
            SubtitleTheme::Card => {
                "Near-black on a warm off-white card. The one light theme; reads as print."
            }
            SubtitleTheme::Punch => {
                "Heavy yellow with a thick black edge. For social video watched muted."
            }
            SubtitleTheme::Minimal => "Small, light, shadow only, close to the edge. Understated.",
            SubtitleTheme::Recap => {
                "Heavy white with a thin crimson edge, a few words at a time. Manhwa recap style."
            }
            SubtitleTheme::Bold => {
                "Heavy white, thick black edge, hard shadow, one line. Loud short-form video."
            }
            SubtitleTheme::Glow => {
                "Heavy white with a soft cyan neon halo. Night scenes and sci-fi."
            }
            SubtitleTheme::Pill => {
                "Heavy dark text on a white rounded tag, a few words at a time. Phone-editor look."
            }
            SubtitleTheme::Karaoke => {
                "White capitals, three words at a time; the word being said turns yellow and grows."
            }
            SubtitleTheme::Pop => {
                "One to three big words at a time, popping in; the word being said is yellow."
            }
            SubtitleTheme::Reveal => {
                "One line that builds word by word as it is said; the newest word is yellow."
            }
            SubtitleTheme::WordBox => {
                "White capitals; the word being said sits on a bright purple box. CapCut look."
            }
            SubtitleTheme::StoryGlow => {
                "White capitals with a dark-blue edge and a soft blue glow, one line. Story recaps."
            }
            SubtitleTheme::Stranger => {
                "Heavy serif capitals in warm ivory with a crimson edge. Dark fantasy and thriller."
            }
            SubtitleTheme::Storybook => {
                "Warm serif in cream with an espresso edge; the spoken word lights in gold."
            }
            SubtitleTheme::Cinematic => {
                "Tall condensed capitals with wide tracking; the spoken word lights in crimson."
            }
            SubtitleTheme::System => {
                "Squared tech capitals on a navy HUD plate with a cyan border. LitRPG system panels."
            }
            SubtitleTheme::Lyric => {
                "The whole line on a dark plate, each word turning white as it is said. Nothing moves."
            }
            SubtitleTheme::Episode => {
                "Whole phrases in quiet white, a fine edge and a soft shadow; keeps off writing in the picture. For long episodes."
            }
            SubtitleTheme::Follow => {
                "Whole phrases that stay still while the word being said turns pale gold. Read along."
            }
            SubtitleTheme::Bounce => {
                "A few capitals spring up, the word being said hops in yellow, and they pop away."
            }
            SubtitleTheme::WordPop => {
                "Each word springs up as it is said, the newest in yellow; then the line pops away."
            }
            SubtitleTheme::Comic => {
                "Yellow comic lettering at a slant, springing up and snapping away. Manga and manhwa."
            }
            SubtitleTheme::Bubble => {
                "A white speech balloon that pops up and back down; the word being said is red."
            }
            SubtitleTheme::Slam => {
                "A huge red word or two at a time, slamming down into place. Fights, trailers and Shorts."
            }
            SubtitleTheme::Float => {
                "Whole phrases that rise and fade in, then float away; keeps off writing in the picture. For long episodes."
            }
            SubtitleTheme::Dialogue => {
                "One still line of capitals: white for what is in quotation marks, yellow for the telling. Goes with the story camera."
            }
        }
    }

    /// Parse the `subtitles.theme` cell. Case-insensitive, whitespace-tolerant.
    ///
    /// Returns `None` rather than a default, because D-055's rule holds here as
    /// everywhere: present-but-wrong is not the same as absent, and a
    /// misspelled theme is a problem to report rather than a look to substitute.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        let wanted = text.trim().to_ascii_lowercase();
        SubtitleTheme::ALL
            .into_iter()
            .find(|theme| theme.as_str() == wanted)
    }

    /// Every theme name, comma-separated — for the `expected` half of a
    /// problem message, so the list can never drift from [`SubtitleTheme::ALL`].
    #[must_use]
    pub fn names() -> String {
        SubtitleTheme::ALL
            .iter()
            .map(|t| t.as_str())
            .collect::<Vec<_>>()
            .join(", ")
    }

    /// The numbers behind the look.
    #[must_use]
    pub const fn style(self) -> ThemeStyle {
        // Every length below is a fraction: of the frame height for anything
        // vertical, of the frame width for anything horizontal, of the type
        // size for anything belonging to the type itself. Nothing here is a
        // pixel, because a pixel would pin the design to 1080p.
        match self {
            SubtitleTheme::Classic => ThemeStyle {
                weight: Weight::SemiBold,
                size: 0.050,
                line_spacing: 1.22,
                tracking: 0.0,
                uppercase: false,
                word_gap: 0.0,
                fill: Rgba::new(255, 255, 255, 255),
                outline: Rgba::new(0, 0, 0, 235),
                outline_width: 0.115,
                shadow: Rgba::new(0, 0, 0, 150),
                shadow_offset: 0.055,
                shadow_spread: 0.0,
                shadow_blur: 0.075,
                backdrop: Backdrop::None,
                backdrop_fill: Rgba::NONE,
                backdrop_border: Rgba::NONE,
                backdrop_border_width: 0.0,
                padding_x: 0.0,
                padding_y: 0.0,
                radius: 0.0,
                margin: 0.075,
                max_width: 0.86,
                max_lines: 2,
                max_chars: 88,
            },
            SubtitleTheme::Boxed => ThemeStyle {
                weight: Weight::SemiBold,
                size: 0.046,
                line_spacing: 1.24,
                tracking: 0.0,
                uppercase: false,
                word_gap: 0.0,
                fill: Rgba::new(255, 255, 255, 255),
                outline: Rgba::NONE,
                outline_width: 0.0,
                shadow: Rgba::NONE,
                shadow_offset: 0.0,
                shadow_spread: 0.0,
                shadow_blur: 0.0,
                backdrop: Backdrop::Fitted,
                backdrop_fill: Rgba::new(0, 0, 0, 172),
                backdrop_border: Rgba::NONE,
                backdrop_border_width: 0.0,
                padding_x: 0.62,
                padding_y: 0.34,
                radius: 0.30,
                margin: 0.070,
                max_width: 0.82,
                max_lines: 2,
                max_chars: 84,
            },
            SubtitleTheme::Band => ThemeStyle {
                weight: Weight::Regular,
                size: 0.044,
                line_spacing: 1.26,
                tracking: 0.0,
                uppercase: false,
                word_gap: 0.0,
                fill: Rgba::new(255, 255, 255, 250),
                outline: Rgba::NONE,
                outline_width: 0.0,
                shadow: Rgba::NONE,
                shadow_offset: 0.0,
                shadow_spread: 0.0,
                shadow_blur: 0.0,
                backdrop: Backdrop::Band,
                backdrop_fill: Rgba::new(0, 0, 0, 205),
                backdrop_border: Rgba::NONE,
                backdrop_border_width: 0.0,
                padding_x: 0.0,
                padding_y: 0.62,
                radius: 0.0,
                // Flush to the edge: a band that floats is a band with a
                // stripe of photograph under it, which reads as a mistake.
                margin: 0.0,
                max_width: 0.80,
                max_lines: 2,
                max_chars: 80,
            },
            SubtitleTheme::Card => ThemeStyle {
                weight: Weight::SemiBold,
                size: 0.043,
                line_spacing: 1.28,
                tracking: 0.0,
                uppercase: false,
                word_gap: 0.0,
                fill: Rgba::new(24, 23, 21, 255),
                outline: Rgba::NONE,
                outline_width: 0.0,
                // The shadow belongs to the card, not to the type: it is what
                // lifts an off-white plate off a pale sky.
                shadow: Rgba::new(0, 0, 0, 90),
                shadow_offset: 0.10,
                shadow_spread: 0.0,
                shadow_blur: 0.22,
                backdrop: Backdrop::Fitted,
                backdrop_fill: Rgba::new(249, 247, 243, 242),
                backdrop_border: Rgba::NONE,
                backdrop_border_width: 0.0,
                padding_x: 0.72,
                padding_y: 0.42,
                radius: 0.26,
                margin: 0.075,
                max_width: 0.78,
                max_lines: 2,
                max_chars: 80,
            },
            SubtitleTheme::Punch => ThemeStyle {
                weight: Weight::Bold,
                size: 0.058,
                line_spacing: 1.18,
                tracking: 0.0,
                uppercase: false,
                word_gap: 0.0,
                fill: Rgba::new(255, 214, 10, 255),
                outline: Rgba::new(0, 0, 0, 255),
                outline_width: 0.165,
                shadow: Rgba::new(0, 0, 0, 130),
                shadow_offset: 0.06,
                shadow_spread: 0.0,
                shadow_blur: 0.06,
                backdrop: Backdrop::None,
                backdrop_fill: Rgba::NONE,
                backdrop_border: Rgba::NONE,
                backdrop_border_width: 0.0,
                padding_x: 0.0,
                padding_y: 0.0,
                radius: 0.0,
                margin: 0.090,
                max_width: 0.84,
                max_lines: 2,
                max_chars: 62,
            },
            SubtitleTheme::Minimal => ThemeStyle {
                weight: Weight::Regular,
                size: 0.037,
                line_spacing: 1.30,
                tracking: 0.0,
                uppercase: false,
                word_gap: 0.0,
                fill: Rgba::new(255, 255, 255, 238),
                outline: Rgba::NONE,
                outline_width: 0.0,
                shadow: Rgba::new(0, 0, 0, 170),
                shadow_offset: 0.055,
                shadow_spread: 0.0,
                shadow_blur: 0.16,
                backdrop: Backdrop::None,
                backdrop_fill: Rgba::NONE,
                backdrop_border: Rgba::NONE,
                backdrop_border_width: 0.0,
                padding_x: 0.0,
                padding_y: 0.0,
                radius: 0.0,
                margin: 0.055,
                max_width: 0.72,
                max_lines: 2,
                max_chars: 76,
            },
            // Measured off a 1080p frame of the channel the author asked for
            // (D-208): ascender to baseline ~52px, edge ~3px of #900010 with a
            // soft crimson fall below and right, baseline ~84px off the bottom, and
            // 25-28 characters a line over a five-minute sample.
            SubtitleTheme::Recap => ThemeStyle {
                weight: Weight::Heavy,
                size: 0.058,
                line_spacing: 1.15,
                tracking: 0.0,
                uppercase: false,
                word_gap: 0.0,
                fill: Rgba::new(255, 255, 255, 255),
                outline: Rgba::new(144, 0, 16, 255),
                outline_width: 0.055,
                shadow: Rgba::new(144, 0, 16, 200),
                shadow_offset: 0.045,
                shadow_spread: 0.0,
                shadow_blur: 0.035,
                backdrop: Backdrop::None,
                backdrop_fill: Rgba::NONE,
                backdrop_border: Rgba::NONE,
                backdrop_border_width: 0.0,
                padding_x: 0.0,
                padding_y: 0.0,
                radius: 0.0,
                margin: 0.060,
                max_width: 0.80,
                // One line is the look. A cue `cues` had to lengthen so it is
                // not a flicker shrinks a little, then takes a second line,
                // rather than losing words (MIN_SHRINK's rule).
                max_lines: 1,
                max_chars: 28,
            },
            SubtitleTheme::Bold => ThemeStyle {
                weight: Weight::Heavy,
                size: 0.066,
                line_spacing: 1.12,
                tracking: 0.0,
                uppercase: false,
                word_gap: 0.0,
                fill: Rgba::new(255, 255, 255, 255),
                outline: Rgba::new(0, 0, 0, 255),
                outline_width: 0.14,
                // Hard, not soft: a sticker's drop, not a glow.
                shadow: Rgba::new(0, 0, 0, 210),
                shadow_offset: 0.09,
                shadow_spread: 0.0,
                shadow_blur: 0.0,
                backdrop: Backdrop::None,
                backdrop_fill: Rgba::NONE,
                backdrop_border: Rgba::NONE,
                backdrop_border_width: 0.0,
                padding_x: 0.0,
                padding_y: 0.0,
                radius: 0.0,
                margin: 0.085,
                max_width: 0.82,
                max_lines: 1,
                max_chars: 22,
            },
            SubtitleTheme::Glow => ThemeStyle {
                weight: Weight::Heavy,
                size: 0.058,
                line_spacing: 1.16,
                tracking: 0.0,
                uppercase: false,
                word_gap: 0.0,
                fill: Rgba::new(255, 255, 255, 255),
                // A thin edge in the glow's own colour is what keeps white
                // letters readable over a pale sky; the halo alone is not.
                outline: Rgba::new(40, 210, 255, 255),
                outline_width: 0.07,
                shadow: Rgba::new(0, 200, 255, 255),
                shadow_offset: 0.0,
                shadow_spread: 0.0,
                shadow_blur: 0.16,
                backdrop: Backdrop::None,
                backdrop_fill: Rgba::NONE,
                backdrop_border: Rgba::NONE,
                backdrop_border_width: 0.0,
                padding_x: 0.0,
                padding_y: 0.0,
                radius: 0.0,
                margin: 0.075,
                max_width: 0.80,
                max_lines: 1,
                max_chars: 26,
            },
            SubtitleTheme::Pill => ThemeStyle {
                weight: Weight::Heavy,
                size: 0.052,
                line_spacing: 1.18,
                tracking: 0.0,
                uppercase: false,
                word_gap: 0.0,
                fill: Rgba::new(20, 20, 24, 255),
                outline: Rgba::NONE,
                outline_width: 0.0,
                shadow: Rgba::new(0, 0, 0, 110),
                shadow_offset: 0.08,
                shadow_spread: 0.0,
                shadow_blur: 0.16,
                backdrop: Backdrop::Fitted,
                backdrop_fill: Rgba::new(255, 255, 255, 245),
                backdrop_border: Rgba::NONE,
                backdrop_border_width: 0.0,
                padding_x: 0.55,
                padding_y: 0.26,
                radius: 0.5,
                margin: 0.075,
                max_width: 0.80,
                max_lines: 1,
                max_chars: 24,
            },
            // Recap Forge's `karaoke` style, number for number (D-220): type at
            // 0.068 of the frame, a black edge 0.14 of the type, a dark shadow,
            // and a line whose middle sits 0.865 of the way down — which, for
            // this type, is a margin of 0.085 below the box.
            SubtitleTheme::Karaoke => ThemeStyle {
                weight: Weight::Heavy,
                size: 0.068,
                line_spacing: 1.12,
                tracking: 0.0,
                uppercase: false,
                word_gap: 0.0,
                fill: Rgba::new(255, 255, 255, 255),
                outline: Rgba::new(0, 0, 0, 255),
                outline_width: 0.14,
                shadow: Rgba::new(0, 0, 0, 190),
                shadow_offset: 0.06,
                shadow_spread: 0.0,
                shadow_blur: 0.06,
                backdrop: Backdrop::None,
                backdrop_fill: Rgba::NONE,
                backdrop_border: Rgba::NONE,
                backdrop_border_width: 0.0,
                padding_x: 0.0,
                padding_y: 0.0,
                radius: 0.0,
                margin: 0.085,
                max_width: 0.88,
                max_lines: 1,
                max_chars: 24,
            },
            // Recap Forge's clean trio and its two kept neighbours, number for
            // number (D-222). Its `clean_word` draws an edge of 4% of the type
            // (6% under a glow), a shadow of 150 alpha 6% down blurred 9%, and
            // a glow blurred 18%; its lines sit with their baseline 0.905 of
            // the way down, 0.895 for the big pop.
            SubtitleTheme::Pop => ThemeStyle {
                weight: Weight::Heavy,
                size: 0.086,
                line_spacing: 1.1,
                tracking: 0.0,
                uppercase: false,
                word_gap: 0.0,
                fill: Rgba::new(255, 255, 255, 255),
                outline: Rgba::new(0, 0, 0, 255),
                outline_width: 0.04,
                shadow: Rgba::new(0, 0, 0, 150),
                shadow_offset: 0.06,
                shadow_spread: 0.0,
                shadow_blur: 0.09,
                backdrop: Backdrop::None,
                backdrop_fill: Rgba::NONE,
                backdrop_border: Rgba::NONE,
                backdrop_border_width: 0.0,
                padding_x: 0.0,
                padding_y: 0.0,
                radius: 0.0,
                margin: 0.085,
                max_width: 0.92,
                max_lines: 1,
                // Never used to cut it: a word-timed theme is cut by its
                // highlight's budget, 14 here, Recap Forge's own.
                max_chars: 20,
            },
            SubtitleTheme::Reveal => ThemeStyle {
                weight: Weight::Heavy,
                size: 0.060,
                line_spacing: 1.1,
                tracking: 0.0,
                uppercase: false,
                word_gap: 0.0,
                fill: Rgba::new(255, 255, 255, 255),
                outline: Rgba::new(0, 0, 0, 255),
                outline_width: 0.04,
                shadow: Rgba::new(0, 0, 0, 150),
                shadow_offset: 0.06,
                shadow_spread: 0.0,
                shadow_blur: 0.09,
                backdrop: Backdrop::None,
                backdrop_fill: Rgba::NONE,
                backdrop_border: Rgba::NONE,
                backdrop_border_width: 0.0,
                padding_x: 0.0,
                padding_y: 0.0,
                radius: 0.0,
                margin: 0.080,
                max_width: 0.92,
                max_lines: 1,
                max_chars: 40,
            },
            // Recap Forge's `box`: no edge at all, a dark shadow, and the box
            // carrying the word being said.
            SubtitleTheme::WordBox => ThemeStyle {
                weight: Weight::Heavy,
                size: 0.062,
                line_spacing: 1.12,
                tracking: 0.0,
                uppercase: false,
                word_gap: 0.0,
                fill: Rgba::new(255, 255, 255, 255),
                outline: Rgba::NONE,
                outline_width: 0.0,
                shadow: Rgba::new(0, 0, 0, 200),
                shadow_offset: 0.06,
                shadow_spread: 0.0,
                shadow_blur: 0.06,
                backdrop: Backdrop::None,
                backdrop_fill: Rgba::NONE,
                backdrop_border: Rgba::NONE,
                backdrop_border_width: 0.0,
                padding_x: 0.18,
                padding_y: 0.08,
                radius: 0.22,
                margin: 0.085,
                max_width: 0.88,
                max_lines: 1,
                max_chars: 24,
            },
            SubtitleTheme::StoryGlow => ThemeStyle {
                weight: Weight::Heavy,
                size: 0.052,
                line_spacing: 1.12,
                tracking: 0.0,
                uppercase: false,
                word_gap: 0.0,
                fill: Rgba::new(255, 255, 255, 255),
                outline: Rgba::new(10, 28, 92, 255),
                outline_width: 0.06,
                shadow: Rgba::new(40, 120, 255, 200),
                shadow_offset: 0.0,
                shadow_spread: 0.0,
                shadow_blur: 0.18,
                backdrop: Backdrop::None,
                backdrop_fill: Rgba::NONE,
                backdrop_border: Rgba::NONE,
                backdrop_border_width: 0.0,
                padding_x: 0.0,
                padding_y: 0.0,
                radius: 0.0,
                margin: 0.080,
                max_width: 0.92,
                max_lines: 1,
                max_chars: 32,
            },
            SubtitleTheme::Stranger => ThemeStyle {
                weight: Weight::SerifBlack,
                size: 0.054,
                line_spacing: 1.16,
                tracking: 0.02,
                uppercase: true,
                word_gap: 0.36,
                fill: Rgba::new(255, 241, 226, 255),
                outline: Rgba::new(178, 14, 28, 255),
                outline_width: 0.075,
                shadow: Rgba::new(0, 0, 0, 200),
                shadow_offset: 0.055,
                shadow_spread: 0.0,
                shadow_blur: 0.06,
                backdrop: Backdrop::None,
                backdrop_fill: Rgba::NONE,
                backdrop_border: Rgba::NONE,
                backdrop_border_width: 0.0,
                padding_x: 0.0,
                padding_y: 0.0,
                radius: 0.0,
                margin: 0.080,
                max_width: 0.82,
                max_lines: 2,
                max_chars: 38,
            },
            SubtitleTheme::Storybook => ThemeStyle {
                weight: Weight::Serif,
                size: 0.056,
                line_spacing: 1.18,
                tracking: 0.0,
                uppercase: false,
                word_gap: 0.34,
                fill: Rgba::new(255, 246, 232, 255),
                outline: Rgba::new(42, 24, 12, 255),
                outline_width: 0.085,
                shadow: Rgba::new(0, 0, 0, 185),
                shadow_offset: 0.055,
                shadow_spread: 0.0,
                shadow_blur: 0.07,
                backdrop: Backdrop::None,
                backdrop_fill: Rgba::NONE,
                backdrop_border: Rgba::NONE,
                backdrop_border_width: 0.0,
                padding_x: 0.0,
                padding_y: 0.0,
                radius: 0.0,
                margin: 0.080,
                max_width: 0.88,
                max_lines: 1,
                max_chars: 34,
            },
            SubtitleTheme::Cinematic => ThemeStyle {
                weight: Weight::Condensed,
                size: 0.070,
                line_spacing: 1.14,
                tracking: 0.06,
                uppercase: true,
                word_gap: 0.38,
                fill: Rgba::new(245, 245, 245, 255),
                outline: Rgba::new(0, 0, 0, 240),
                outline_width: 0.065,
                shadow: Rgba::new(0, 0, 0, 200),
                shadow_offset: 0.06,
                shadow_spread: 0.0,
                shadow_blur: 0.08,
                backdrop: Backdrop::None,
                backdrop_fill: Rgba::NONE,
                backdrop_border: Rgba::NONE,
                backdrop_border_width: 0.0,
                padding_x: 0.0,
                padding_y: 0.0,
                radius: 0.0,
                margin: 0.085,
                max_width: 0.88,
                max_lines: 1,
                max_chars: 24,
            },
            // One line of at most 42 characters, the line length broadcast
            // subtitles are written to, because the whole of it is there to
            // be read from the first word. The plate is dark enough that the
            // grey still reads at 3:1, the bar for large type, over white.
            SubtitleTheme::Lyric => ThemeStyle {
                weight: Weight::SemiBold,
                size: 0.050,
                line_spacing: 1.2,
                tracking: 0.0,
                uppercase: false,
                word_gap: 0.0,
                fill: Rgba::new(255, 255, 255, 255),
                outline: Rgba::NONE,
                outline_width: 0.0,
                shadow: Rgba::NONE,
                shadow_offset: 0.0,
                shadow_spread: 0.0,
                shadow_blur: 0.0,
                backdrop: Backdrop::Fitted,
                backdrop_fill: Rgba::new(12, 13, 16, 194),
                backdrop_border: Rgba::NONE,
                backdrop_border_width: 0.0,
                padding_x: 0.55,
                padding_y: 0.26,
                radius: 0.34,
                margin: 0.075,
                max_width: 0.84,
                max_lines: 1,
                max_chars: 42,
            },
            // For an hour of it (D-248). Two lines of about forty characters are
            // the subtitler's page, and hold the whole of most sentences. The
            // edge is less than half of classic's, enough for a letter over a
            // line of ink; the shadow has the body to hold white letters on
            // skin and pale cloth, and is soft enough that what it darkens is
            // the picture behind the phrase and not a band around each letter.
            SubtitleTheme::Episode | SubtitleTheme::Follow => ThemeStyle {
                weight: Weight::SemiBold,
                size: 0.050,
                line_spacing: 1.24,
                tracking: 0.0,
                uppercase: false,
                word_gap: 0.0,
                fill: Rgba::new(255, 252, 246, 255),
                outline: Rgba::new(0, 0, 0, 225),
                outline_width: 0.05,
                shadow: Rgba::new(0, 0, 0, 230),
                shadow_offset: 0.02,
                shadow_spread: 0.08,
                shadow_blur: 0.14,
                backdrop: Backdrop::None,
                backdrop_fill: Rgba::NONE,
                backdrop_border: Rgba::NONE,
                backdrop_border_width: 0.0,
                padding_x: 0.0,
                padding_y: 0.0,
                radius: 0.0,
                margin: 0.070,
                max_width: 0.86,
                max_lines: 2,
                max_chars: 76,
            },
            // The six that pop in and out (D-258).
            SubtitleTheme::Bounce => ThemeStyle {
                weight: Weight::Heavy,
                size: 0.074,
                line_spacing: 1.12,
                tracking: 0.0,
                uppercase: false,
                word_gap: 0.0,
                fill: Rgba::new(255, 255, 255, 255),
                outline: Rgba::new(0, 0, 0, 255),
                outline_width: 0.12,
                shadow: Rgba::new(0, 0, 0, 170),
                shadow_offset: 0.09,
                shadow_spread: 0.0,
                shadow_blur: 0.05,
                backdrop: Backdrop::None,
                backdrop_fill: Rgba::NONE,
                backdrop_border: Rgba::NONE,
                backdrop_border_width: 0.0,
                padding_x: 0.0,
                padding_y: 0.0,
                radius: 0.0,
                margin: 0.085,
                max_width: 0.88,
                max_lines: 1,
                max_chars: 24,
            },
            SubtitleTheme::WordPop => ThemeStyle {
                weight: Weight::Heavy,
                size: 0.062,
                line_spacing: 1.12,
                tracking: 0.0,
                uppercase: false,
                word_gap: 0.0,
                fill: Rgba::new(255, 255, 255, 255),
                outline: Rgba::new(0, 0, 0, 255),
                outline_width: 0.10,
                shadow: Rgba::new(0, 0, 0, 160),
                shadow_offset: 0.06,
                shadow_spread: 0.0,
                shadow_blur: 0.08,
                backdrop: Backdrop::None,
                backdrop_fill: Rgba::NONE,
                backdrop_border: Rgba::NONE,
                backdrop_border_width: 0.0,
                padding_x: 0.0,
                padding_y: 0.0,
                radius: 0.0,
                margin: 0.080,
                max_width: 0.88,
                max_lines: 1,
                max_chars: 32,
            },
            SubtitleTheme::Comic => ThemeStyle {
                weight: Weight::Comic,
                size: 0.095,
                line_spacing: 1.1,
                tracking: 0.02,
                uppercase: false,
                word_gap: 0.36,
                fill: Rgba::new(255, 222, 33, 255),
                outline: Rgba::new(16, 12, 20, 255),
                outline_width: 0.10,
                shadow: Rgba::new(16, 12, 20, 255),
                shadow_offset: 0.07,
                shadow_spread: 0.10,
                shadow_blur: 0.0,
                backdrop: Backdrop::None,
                backdrop_fill: Rgba::NONE,
                backdrop_border: Rgba::NONE,
                backdrop_border_width: 0.0,
                padding_x: 0.0,
                padding_y: 0.0,
                radius: 0.0,
                margin: 0.075,
                max_width: 0.86,
                max_lines: 1,
                max_chars: 26,
            },
            SubtitleTheme::Bubble => ThemeStyle {
                weight: Weight::Heavy,
                size: 0.054,
                line_spacing: 1.12,
                tracking: 0.0,
                uppercase: false,
                word_gap: 0.0,
                fill: Rgba::new(22, 22, 28, 255),
                outline: Rgba::NONE,
                outline_width: 0.0,
                shadow: Rgba::new(0, 0, 0, 120),
                shadow_offset: 0.10,
                shadow_spread: 0.0,
                shadow_blur: 0.14,
                backdrop: Backdrop::Fitted,
                backdrop_fill: Rgba::new(255, 255, 255, 255),
                backdrop_border: Rgba::new(22, 22, 28, 255),
                backdrop_border_width: 0.07,
                padding_x: 0.62,
                padding_y: 0.30,
                radius: 0.85,
                margin: 0.080,
                max_width: 0.80,
                max_lines: 1,
                max_chars: 28,
            },
            SubtitleTheme::Slam => ThemeStyle {
                weight: Weight::Heavy,
                size: 0.118,
                line_spacing: 1.1,
                tracking: 0.0,
                uppercase: false,
                word_gap: 0.0,
                fill: Rgba::new(226, 22, 36, 255),
                outline: Rgba::new(255, 255, 255, 255),
                outline_width: 0.06,
                shadow: Rgba::new(10, 6, 10, 255),
                shadow_offset: 0.05,
                shadow_spread: 0.10,
                shadow_blur: 0.0,
                backdrop: Backdrop::None,
                backdrop_fill: Rgba::NONE,
                backdrop_border: Rgba::NONE,
                backdrop_border_width: 0.0,
                padding_x: 0.0,
                padding_y: 0.0,
                radius: 0.0,
                margin: 0.085,
                max_width: 0.88,
                max_lines: 1,
                max_chars: 20,
            },
            SubtitleTheme::Float => ThemeStyle {
                weight: Weight::Bold,
                size: 0.054,
                line_spacing: 1.24,
                tracking: 0.0,
                uppercase: false,
                word_gap: 0.0,
                fill: Rgba::new(255, 255, 255, 255),
                outline: Rgba::new(0, 0, 0, 235),
                outline_width: 0.07,
                shadow: Rgba::new(0, 0, 0, 220),
                shadow_offset: 0.03,
                shadow_spread: 0.08,
                shadow_blur: 0.14,
                backdrop: Backdrop::None,
                backdrop_fill: Rgba::NONE,
                backdrop_border: Rgba::NONE,
                backdrop_border_width: 0.0,
                padding_x: 0.0,
                padding_y: 0.0,
                radius: 0.0,
                margin: 0.075,
                max_width: 0.86,
                max_lines: 2,
                max_chars: 76,
            },
            SubtitleTheme::Dialogue => ThemeStyle {
                weight: Weight::Humanist,
                size: 0.0455,
                line_spacing: 1.2,
                tracking: 0.0,
                uppercase: true,
                word_gap: 0.0,
                fill: Rgba::new(251, 235, 6, 255),
                outline: Rgba::new(0, 0, 0, 255),
                outline_width: 0.07,
                shadow: Rgba::new(0, 0, 0, 170),
                shadow_offset: 0.03,
                shadow_spread: 0.07,
                shadow_blur: 0.05,
                backdrop: Backdrop::None,
                backdrop_fill: Rgba::NONE,
                backdrop_border: Rgba::NONE,
                backdrop_border_width: 0.0,
                padding_x: 0.0,
                padding_y: 0.0,
                radius: 0.0,
                margin: 0.07,
                max_width: 0.88,
                max_lines: 1,
                max_chars: 30,
            },
            SubtitleTheme::System => ThemeStyle {
                weight: Weight::Tech,
                size: 0.043,
                line_spacing: 1.28,
                tracking: 0.06,
                uppercase: true,
                word_gap: 0.0,
                fill: Rgba::new(218, 246, 255, 255),
                outline: Rgba::NONE,
                outline_width: 0.0,
                shadow: Rgba::new(0, 190, 255, 165),
                shadow_offset: 0.0,
                shadow_spread: 0.0,
                shadow_blur: 0.16,
                backdrop: Backdrop::Fitted,
                backdrop_fill: Rgba::new(6, 22, 48, 218),
                backdrop_border: Rgba::new(0, 210, 255, 235),
                backdrop_border_width: 0.048,
                padding_x: 0.68,
                padding_y: 0.40,
                radius: 0.24,
                margin: 0.075,
                max_width: 0.84,
                max_lines: 2,
                max_chars: 46,
            },
        }
    }

    /// How large the look's type is on a frame, and how long its lines may be.
    ///
    /// The style's own numbers, but for a look timed by the word on a frame too
    /// narrow for them (D-248). Type is a share of the frame's *height*, which
    /// is what makes a Short's captions large — and `karaoke` at its full size
    /// had room for seven letters across one, so every cue was drawn smaller,
    /// each by its own amount. There the type is as large as leaves a line room
    /// for a few words, the same for every cue.
    ///
    /// And a phrase to be read keeps to a column, however wide the frame: past
    /// about forty-five letters the eye has to travel to read a line, and the
    /// picture is what it leaves.
    #[must_use]
    pub fn on_frame(self, output: OutputSpec) -> TypeOnFrame {
        /// A line of a few words at a time holds this many ems at least: about
        /// thirteen capitals, or seventeen small letters.
        const GLANCED_EMS: f64 = 9.0;
        /// One of a word at a time, about eight: a longer one is drawn smaller,
        /// and the rest are as large as they were chosen to be (D-258).
        const ONE_WORD_EMS: f64 = 5.5;
        /// And of a phrase, about twenty-six letters…
        const READ_EMS: f64 = 14.0;
        /// …and about forty-four at most.
        const COLUMN_EMS: f64 = 23.0;

        let style = self.style();
        let own = (style.size * f64::from(output.height())).max(8.0);
        let line = style.max_width * f64::from(output.width());
        match self.highlight() {
            None => TypeOnFrame { size: own, line },
            Some(look) if look.is_phrase() => {
                let size = own.min(line / READ_EMS);
                TypeOnFrame {
                    size,
                    line: line.min(size * COLUMN_EMS),
                }
            }
            Some(look) => TypeOnFrame {
                size: own.min(
                    line / if look.words > 1 {
                        GLANCED_EMS
                    } else {
                        ONE_WORD_EMS
                    },
                ),
                line,
            },
        }
    }

    /// Where on a frame the letters of a caption of this look are at its
    /// largest: every line it may have, each as long as it may be, from the top
    /// of a *d* to the foot of a *g*.
    ///
    /// Only marks over and under a letter, an accent or a Hindi vowel, reach
    /// further: up to a fifth of the type size, which is not worth moving every
    /// caption for.
    #[must_use]
    pub fn area(self, placement: Placement, output: OutputSpec) -> Area {
        /// How far a line of Inter reaches above its baseline and below it, and
        /// how high its tallest letter is, in type sizes.
        const ASCENT: f64 = 0.97;
        const DESCENT: f64 = 0.24;
        const TALLEST: f64 = 0.76;
        /// Bangers is set nearer the top of its line than Inter (D-258).
        const COMIC_ASCENT: f64 = 0.88;

        let style = self.style();
        let ascent = match style.weight {
            Weight::Comic => COMIC_ASCENT,
            _ => ASCENT,
        };
        let TypeOnFrame { size, line } = self.on_frame(output);
        let (width, height) = (f64::from(output.width()), f64::from(output.height()));
        let em = size / height;
        let last = f64::from(style.max_lines - 1) * style.line_spacing;
        // One end of a slanted line is above its middle, and the other below. A
        // word that hops goes over the rest of its line.
        let (slant, hop) = self
            .highlight()
            .map_or((0.0, 0.0), |look| (look.slant, look.hop));
        let tilt = slant.to_radians().tan() * line / height / 2.0;
        // And a box is wider than the words in it, and is as tall as their
        // line and not as their letters.
        let (beside, over, under) = if style.backdrop == Backdrop::Fitted {
            let (x, y) = (style.padding_x, style.padding_y);
            (x * size / width, (y + ascent - TALLEST) * em, y * em)
        } else {
            (0.0, 0.0, 0.0)
        };
        let (top, bottom) = match placement {
            Placement::Bottom => {
                let bottom = 1.0 - style.margin;
                (bottom - (last + TALLEST + DESCENT) * em, bottom)
            }
            Placement::Top => (
                style.margin + (ascent - TALLEST) * em,
                style.margin + (last + ascent + DESCENT) * em,
            ),
        };
        Area {
            left: 0.5 - line / width / 2.0 - beside,
            top: top - tilt - hop * em - over,
            right: 0.5 + line / width / 2.0 + beside,
            bottom: bottom + tilt + under,
        }
    }

    /// Whether the look keeps clear of writing in the picture (D-248). The two
    /// made for a whole episode do, and the six that pop out (D-258); every
    /// other stays where it was put, as it always has.
    #[must_use]
    pub const fn steps_aside(self) -> bool {
        matches!(
            self,
            SubtitleTheme::Episode | SubtitleTheme::Follow | SubtitleTheme::Dialogue
        ) || self.pops_out()
    }

    /// Whether a caption of this look leaves the way it came, rather than be
    /// there until the next one is (D-258).
    #[must_use]
    pub const fn pops_out(self) -> bool {
        matches!(self.highlight(), Some(look) if look.leaves.is_some())
    }

    /// Where a scene's captions go, given what is in its picture (D-248): an end
    /// of the frame, and how far in from there, as a share of the frame's height.
    /// `looks` is what is on the screen at even steps through the scene.
    ///
    /// The end that was chosen, and no further in, unless this look [steps
    /// aside] and the captions would lie over a sign or a status window. Then
    /// they go just clear of it, as a subtitler has them above a name in the
    /// lower third: that is where the eye already was, and the other half of a
    /// panel is where its faces are. Only when that would take them to the
    /// middle of the picture do they go to the other end, and only when there is
    /// nothing to read there either. A whole scene's captions move, never one of
    /// them, and the cut hides it.
    ///
    /// They do not move onto a face to get off a sign while there is anywhere
    /// else (D-255), if it is further in than they would otherwise go. Where
    /// there is not, a face with captions over it is still a face, and a sign
    /// with captions over it is neither.
    ///
    /// Writing much smaller than the captions is not stepped aside for: it was
    /// drawn to be seen, not read.
    ///
    /// [steps aside]: SubtitleTheme::steps_aside
    #[must_use]
    pub fn clear_of(
        self,
        looks: &[OnScreen],
        chosen: Placement,
        output: OutputSpec,
    ) -> (Placement, f64) {
        /// The least letters that are stepped aside for, and what is left
        /// between them and the captions, in the captions' own type size.
        const LEGIBLE: f64 = 0.4;
        const CLEAR: f64 = 0.7;
        /// As far in as captions go from their own edge, and as far as they go
        /// to be clear of a face.
        const FARTHEST: f64 = 0.45;
        const FARTHEST_FROM_A_FACE: f64 = 0.6;
        /// How much of a scene captions may be over somebody's face for, where
        /// they go: a face goes by.
        const GOES_BY: f64 = 0.15;

        if !self.steps_aside() {
            return (chosen, 0.0);
        }
        let em = self.on_frame(output).size / f64::from(output.height());
        let writing: Vec<Area> = (looks.iter().flat_map(|look| &look.writing))
            .filter(|row| row.bottom - row.top >= LEGIBLE * em)
            .copied()
            .collect();
        // How far in from the chosen edge a thing begins, and ends.
        let from_the_edge = |area: &Area| match chosen {
            Placement::Bottom => (1.0 - area.bottom, 1.0 - area.top),
            Placement::Top => (area.top, area.bottom),
        };
        let own = self.area(chosen, output);
        let (begins, ends) = from_the_edge(&own);
        let mut signs: Vec<(f64, f64)> = writing
            .iter()
            .filter(|row| row.left < own.right && own.left < row.right)
            .map(from_the_edge)
            .collect();
        signs.sort_by(|a, b| a.0.total_cmp(&b.0));
        // Outwards from the edge, past each it would touch. Captions that move
        // are not put between two lines of one sign either.
        let (tall, clear) = (ends - begins, CLEAR * em);
        let mut at = begins;
        for (from, to) in signs {
            let above = if at > begins { clear } else { 0.0 };
            if from < at + tall + above && at < to {
                at = to + clear;
            }
        }
        let lift = at - begins;
        if lift <= 0.0 {
            return (chosen, 0.0);
        }
        let further_in = match chosen {
            Placement::Bottom => -lift,
            Placement::Top => lift,
        };
        let lifted = Area {
            top: own.top + further_in,
            bottom: own.bottom + further_in,
            ..own
        };
        // The share of the scene that captions there are over a face.
        #[allow(clippy::cast_precision_loss)]
        let over_a_face = |place: &Area| {
            let over = |look: &&OnScreen| look.faces.iter().any(|face| place.touches(face));
            looks.iter().filter(over).count() as f64 / looks.len().max(1) as f64
        };
        let other = self.area(chosen.other(), output);
        // Everywhere that is clear of the writing, the best first.
        let near = at + tall <= FARTHEST;
        let across = !writing.iter().any(|row| other.touches(row));
        let further = across && !near && at + tall <= FARTHEST_FROM_A_FACE;
        let places = [
            (near, (chosen, lift), over_a_face(&lifted)),
            (across, (chosen.other(), 0.0), over_a_face(&other)),
            (further, (chosen, lift), over_a_face(&lifted)),
        ];
        let clear = (places.iter()).filter(|(is_clear, ..)| *is_clear);
        let of_faces = clear.clone().find(|(.., over)| *over <= GOES_BY);
        let least = || clear.min_by(|a, b| a.2.total_cmp(&b.2));
        (of_faces.or_else(least)).map_or((chosen, 0.0), |&(_, place, _)| place)
    }

    /// How a theme timed by the word lights the word being said, or `None`
    /// for a theme that shows a cue whole (D-220).
    #[must_use]
    pub const fn highlight(self) -> Option<Highlight> {
        match self {
            SubtitleTheme::Karaoke => Some(Highlight {
                fill: Rgba::new(255, 214, 0, 255),
                grow: 1.16,
                words: 3,
                chars: 24,
                capitals: true,
                pop_seconds: 0.12,
                pop_from: 0.78,
                spring: SPRINGS_A_TENTH,
                ..Highlight::PLAIN
            }),
            // Recap Forge's `clean_pop_scale`: 115% down to 100% in 0.12 s,
            // eased out, no bounce — a word that lands rather than springs.
            SubtitleTheme::Pop => Some(Highlight {
                fill: Rgba::new(255, 214, 10, 255),
                words: 3,
                chars: 14,
                pop_seconds: 0.12,
                pop_from: 1.15,
                ..Highlight::PLAIN
            }),
            SubtitleTheme::Reveal => Some(Highlight {
                fill: Rgba::new(255, 214, 10, 255),
                words: 12,
                chars: 40,
                pop_seconds: 0.12,
                pop_from: 1.15,
                reveal: true,
                ..Highlight::PLAIN
            }),
            SubtitleTheme::WordBox => Some(Highlight {
                words: 4,
                chars: 24,
                capitals: true,
                pop_seconds: 0.12,
                pop_from: 0.78,
                spring: SPRINGS_A_TENTH,
                boxed: Some(Rgba::new(124, 58, 237, 255)),
                ..Highlight::PLAIN
            }),
            SubtitleTheme::Lyric => Some(Highlight {
                words: 9,
                chars: 42,
                ahead: Some(Rgba::new(158, 162, 170, 255)),
                ..Highlight::PLAIN
            }),
            // Timed by the word for where its lines break and when they show,
            // and lighting none: the line is one colour, as Recap Forge's
            // "normal" clean mode draws it, and it does not pop.
            SubtitleTheme::StoryGlow => Some(Highlight {
                capitals: true,
                ..Highlight::PLAIN
            }),
            SubtitleTheme::Storybook => Some(Highlight {
                fill: Rgba::new(255, 214, 10, 255),
                grow: 1.06,
                chars: 34,
                pop_seconds: 0.10,
                pop_from: 1.08,
                ..Highlight::PLAIN
            }),
            SubtitleTheme::Cinematic => Some(Highlight {
                fill: Rgba::new(255, 62, 62, 255),
                grow: 1.08,
                words: 4,
                chars: 24,
                capitals: true,
                pop_seconds: 0.10,
                pop_from: 1.10,
                ..Highlight::PLAIN
            }),
            // The two for a whole episode (D-248). Timed by the word so that a
            // line is up when its first word is said, and lighting none.
            SubtitleTheme::Episode => Some(Highlight {
                fill: SubtitleTheme::Episode.style().fill,
                words: 18,
                chars: 76,
                lines: 2,
                ..Highlight::PLAIN
            }),
            SubtitleTheme::Follow => Some(Highlight {
                fill: Rgba::new(255, 211, 122, 255),
                words: 18,
                chars: 76,
                lines: 2,
                ..Highlight::PLAIN
            }),
            // The six that pop in and out (D-258). A pop is seen when it starts
            // from about half size and overshoots by about a sixth, over a fifth
            // of a second; the way out is half as long, and only shrinks.
            SubtitleTheme::Bounce => Some(Highlight {
                fill: Rgba::new(255, 221, 0, 255),
                grow: 1.10,
                words: 4,
                chars: 24,
                capitals: true,
                pop_seconds: 0.22,
                pop_from: 0.45,
                spring: 2.2,
                fade: 0.05,
                hop: 0.10,
                leaves: Some(Leaves {
                    seconds: 0.12,
                    to: 0.55,
                    below: 0.0,
                }),
                ..Highlight::PLAIN
            }),
            SubtitleTheme::WordPop => Some(Highlight {
                fill: Rgba::new(255, 221, 0, 255),
                words: 7,
                chars: 32,
                pop_seconds: 0.20,
                pop_from: 0.30,
                spring: 2.2,
                fade: 0.05,
                reveal: true,
                leaves: Some(Leaves {
                    seconds: 0.12,
                    to: 0.70,
                    below: 0.0,
                }),
                ..Highlight::PLAIN
            }),
            SubtitleTheme::Comic => Some(Highlight {
                fill: SubtitleTheme::Comic.style().fill,
                words: 5,
                chars: 26,
                capitals: true,
                pop_seconds: 0.22,
                pop_from: 0.40,
                spring: 2.6,
                fade: 0.05,
                slant: 2.0,
                leaves: Some(Leaves {
                    seconds: 0.10,
                    to: 0.45,
                    below: 0.0,
                }),
                ..Highlight::PLAIN
            }),
            SubtitleTheme::Bubble => Some(Highlight {
                fill: Rgba::new(214, 24, 48, 255),
                words: 5,
                chars: 28,
                pop_seconds: 0.24,
                pop_from: 0.35,
                spring: 2.0,
                fade: 0.05,
                from_below: 0.9,
                leaves: Some(Leaves {
                    seconds: 0.12,
                    to: 0.60,
                    below: 0.7,
                }),
                ..Highlight::PLAIN
            }),
            SubtitleTheme::Slam => Some(Highlight {
                fill: SubtitleTheme::Slam.style().fill,
                words: 1,
                chars: 14,
                capitals: true,
                pop_seconds: 0.13,
                pop_from: 1.9,
                fade: 0.07,
                leaves: Some(Leaves {
                    seconds: 0.07,
                    to: 0.75,
                    below: 0.0,
                }),
                ..Highlight::PLAIN
            }),
            SubtitleTheme::Float => Some(Highlight {
                fill: SubtitleTheme::Float.style().fill,
                words: 18,
                chars: 76,
                lines: 2,
                pop_seconds: 0.30,
                pop_from: 0.96,
                fade: 0.22,
                from_below: 0.55,
                leaves: Some(Leaves {
                    seconds: 0.18,
                    to: 1.0,
                    below: -0.40,
                }),
                ..Highlight::PLAIN
            }),
            // D-259: nothing lights and nothing moves. What it shows is who.
            SubtitleTheme::Dialogue => Some(Highlight {
                fill: SubtitleTheme::Dialogue.style().fill,
                aloud: Some(Rgba::new(254, 254, 254, 255)),
                words: 7,
                chars: 30,
                capitals: true,
                bare: true,
                ..Highlight::PLAIN
            }),
            _ => None,
        }
    }
}

/// A look's type on a frame, in pixels ([`SubtitleTheme::on_frame`]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TypeOnFrame {
    /// The type size.
    pub size: f64,
    /// The longest a line may be.
    pub line: f64,
}

/// How a word-timed theme draws the word being said (D-220).
///
/// The numbers are Recap Forge's, which the author tuned by eye on their own
/// films: a cue of at most three words or twenty-four characters, the spoken
/// word in a warm yellow at 116 percent, and each cue popping in from 78
/// percent of its size over 0.12 s with a slight overshoot.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Highlight {
    /// The colour of the word being said.
    pub fill: Rgba,
    /// How much bigger the word being said is drawn than its neighbours, where
    /// there is room for it ([`Highlight::room_to_grow`]).
    pub grow: f64,
    /// Most words in one cue.
    pub words: usize,
    /// Most characters in one cue, spaces included; a sentence's last word may
    /// run four over rather than be left alone on the next.
    pub chars: usize,
    /// Whether the words are drawn in capitals.
    pub capitals: bool,
    /// How long a cue takes to reach its full size.
    pub pop_seconds: f64,
    /// The size it starts at, as a share of the full size.
    pub pop_from: f64,
    /// How strongly the pop springs past full size before it settles: 0 eases
    /// straight to size (Recap Forge's clean styles, D-222), and
    /// [`SPRINGS_A_TENTH`] goes a tenth of the way too far.
    pub spring: f64,
    /// How long it takes to be solid, from nothing. 0 is solid at once.
    pub fade: f64,
    /// How far under its place it starts, in type sizes.
    pub from_below: f64,
    /// How it goes. `None` is there until the next is.
    pub leaves: Option<Leaves>,
    /// How high the word being said hops, in type sizes.
    pub hop: f64,
    /// How far a cue is slanted, in degrees: its end is higher than its start.
    pub slant: f64,
    /// Whether the words not yet said are hidden, so the line builds as it is
    /// spoken — and the pop is each new word's, not the cue's (D-222).
    pub reveal: bool,
    /// A rounded box of this colour behind the word being said (D-222).
    pub boxed: Option<Rgba>,
    /// The colour of the words not said yet, for a line that is all there from
    /// its first word and lights as it is read (D-245). `None` draws them like
    /// the rest.
    pub ahead: Option<Rgba>,
    /// Most lines a cue is drawn on. A look of one line draws a cue too wide
    /// for the frame smaller; a look of two never needs to (D-248).
    pub lines: usize,
    /// The colour of a cue somebody in the story is saying, for a look that
    /// tells it from the narration ([`crate::dialogue`]). No cue has both in it.
    pub aloud: Option<Rgba>,
    /// Whether a cue ends without a dash or a trailing-off too, and not only
    /// without its comma or full stop.
    pub bare: bool,
}

impl Highlight {
    /// Words of one colour, one line of them, at one size: what each look below
    /// says it does differently.
    const PLAIN: Highlight = Highlight {
        fill: Rgba::new(255, 255, 255, 255),
        grow: 1.0,
        words: 6,
        chars: 32,
        capitals: false,
        pop_seconds: 0.0,
        pop_from: 1.0,
        spring: 0.0,
        fade: 0.0,
        from_below: 0.0,
        leaves: None,
        hop: 0.0,
        slant: 0.0,
        reveal: false,
        boxed: None,
        ahead: None,
        lines: 1,
        aloud: None,
        bare: false,
    };

    /// Whether a cue is a whole phrase to be read, on one line or two, rather
    /// than a few words to be glanced at (D-248).
    ///
    /// Such a cue is drawn as it was written, quotation marks and full stop
    /// too, and is up before its first word is said and for a moment after its
    /// last, the way a subtitle in a film is.
    #[must_use]
    pub const fn is_phrase(&self) -> bool {
        self.lines > 1
    }

    /// What is added to every gap between two words so that the one being said
    /// may grow into it, as a share of the type size (D-248).
    ///
    /// The word used to push its neighbours aside: the line was laid out again
    /// for every word that lit, and each time all of it moved. Now every word
    /// has a place, and the one being said grows about the middle of its own by
    /// no more than this on either side — so a short word grows by all of
    /// [`Highlight::grow`] and a long one by less, and none of them moves.
    #[must_use]
    pub fn room_to_grow(&self) -> f64 {
        ((self.grow - 1.0) * 1.5).clamp(0.0, 0.15)
    }
}

/// The spring of the standard "back" ease-out, which overshoots by a tenth of
/// the way. Recap Forge's `ease("out_back", ...)`.
pub const SPRINGS_A_TENTH: f64 = 1.701_58;

/// How a cue goes once it has been said (D-258).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Leaves {
    /// How long it takes. Never more than a third of the time its last word is
    /// up, or the word would be gone before it was read.
    pub seconds: f64,
    /// The size it has shrunk to, as a share of the full size.
    pub to: f64,
    /// How far under its place it ends, in type sizes; above it when negative.
    pub below: f64,
}

/// Where a cue, or a word of one, is on its way in or out (D-258).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Pose {
    /// Its size, as a share of the full size.
    pub scale: f64,
    /// How far under its place it is, in type sizes; above it when negative.
    pub below: f64,
    /// How solid it is, from 0 to 1.
    pub solid: f64,
}

impl Pose {
    /// In its place, at its size, and solid.
    pub const AT_REST: Pose = Pose {
        scale: 1.0,
        below: 0.0,
        solid: 1.0,
    };

    /// At a size, and otherwise at rest.
    #[must_use]
    pub const fn sized(scale: f64) -> Pose {
        Pose {
            scale,
            ..Pose::AT_REST
        }
    }

    /// One on top of the other.
    #[must_use]
    pub fn and(self, other: Pose) -> Pose {
        Pose {
            scale: self.scale * other.scale,
            below: self.below + other.below,
            solid: self.solid * other.solid,
        }
    }
}

impl Default for Pose {
    fn default() -> Pose {
        Pose::AT_REST
    }
}

impl Highlight {
    /// Whether the word being said looks any different from the rest — a
    /// theme timed by the word may light none, and then one picture serves a
    /// whole cue (D-222).
    #[must_use]
    pub fn lights(&self, base: Rgba) -> bool {
        self.fill != base
            || self.grow > 1.0
            || self.reveal
            || self.boxed.is_some()
            || self.ahead.is_some()
            || self.hop > 0.0
    }

    /// The size of a cue `age` seconds after it appeared: from
    /// [`Highlight::pop_from`] to 1 along an ease-out with a little overshoot,
    /// and 1 from [`Highlight::pop_seconds`] on.
    #[must_use]
    pub fn pop(&self, age: f64) -> f64 {
        // `NaN` compares as nothing, so it falls through to full size here.
        let popping = age.is_finite() && age < self.pop_seconds && self.pop_seconds > 0.0;
        if !popping {
            return 1.0;
        }
        if self.spring <= 0.0 {
            // Recap Forge's `clean_pop_scale`: an ease-out cubic, no bounce.
            let q = 1.0 - (1.0 - age.max(0.0) / self.pop_seconds).powi(3);
            return self.pop_from + (1.0 - self.pop_from) * q;
        }
        // The "back" ease-out: past its size at 60% of the way, and settles.
        let x = (age / self.pop_seconds).max(0.0) - 1.0;
        let eased = 1.0 + (self.spring + 1.0) * x * x * x + self.spring * x * x;
        self.pop_from + (1.0 - self.pop_from) * eased
    }

    /// Where a cue, or a word that pops by itself, is `age` seconds after it
    /// came (D-258).
    #[must_use]
    pub fn arriving(&self, age: f64) -> Pose {
        let share = |of: f64| {
            if of > 0.0 && age < of {
                (age / of).max(0.0)
            } else {
                1.0
            }
        };
        let still_to_go = 1.0 - share(self.pop_seconds);
        Pose {
            scale: self.pop(age),
            below: self.from_below * still_to_go.powi(3),
            solid: share(self.fade),
        }
    }

    /// Where a cue is `left` seconds before it is gone, when its last word came
    /// `last` seconds before that (D-258).
    #[must_use]
    pub fn leaving(&self, left: f64, last: f64) -> Pose {
        let Some(leaves) = self.leaves else {
            return Pose::AT_REST;
        };
        let takes = leaves.seconds.min(last / 3.0);
        if left.is_nan() || left >= takes {
            return Pose::AT_REST;
        }
        // Slowly and then all at once, the way a thing let go of goes.
        let gone = (1.0 - left.max(0.0) / takes).powi(2);
        Pose {
            scale: 1.0 + (leaves.to - 1.0) * gone,
            below: leaves.below * gone,
            solid: 1.0 - gone,
        }
    }

    /// Where the word being said is `age` seconds after it began: up off the
    /// line and back down onto it (D-258).
    #[must_use]
    pub fn hopping(&self, age: f64) -> Pose {
        /// How long a hop takes.
        const HOP_SECONDS: f64 = 0.2;
        let share = (age / HOP_SECONDS).clamp(0.0, 1.0);
        Pose {
            below: -self.hop * (std::f64::consts::PI * share).sin(),
            ..Pose::AT_REST
        }
    }
}

/// One word of a caption and when it is said, in seconds from the start of
/// the scene (D-220).
#[derive(Debug, Clone, PartialEq)]
pub struct SpokenWord {
    /// The word as the operator wrote it, punctuation and all.
    pub text: String,
    /// When the voice starts it.
    pub start: f64,
    /// When the voice finishes it.
    pub end: f64,
}

impl fmt::Display for SubtitleTheme {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// A theme as plain numbers.
///
/// Fractions throughout — see [`SubtitleTheme::style`]. The renderer multiplies
/// them by the real frame and rounds once, at the end, so a theme is the same
/// design at every output size rather than the same pixel counts.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ThemeStyle {
    /// Which bundled font weight.
    pub weight: Weight,
    /// Type size, as a fraction of frame height.
    pub size: f64,
    /// Baseline-to-baseline distance, as a multiple of the type size.
    pub line_spacing: f64,
    /// Extra horizontal space between adjacent unshaped glyphs, as a fraction
    /// of the type size. `0.0` leaves the font's own advance and kerning.
    pub tracking: f64,
    /// Whether cue-timed text is drawn in uppercase.
    pub uppercase: bool,
    /// The least a space between two words may be, as a fraction of the type
    /// size. `0.0` leaves the font's own space.
    ///
    /// An outline grows every letter by its width on both sides, so it takes
    /// twice that out of each gap between words — and a display serif's own
    /// space is narrow to begin with. Under a heavy edge the words of a line
    /// then touch and it reads as one (D-228), which this floor prevents.
    pub word_gap: f64,
    /// The letterforms themselves.
    pub fill: Rgba,
    /// The hard edge around them. [`Rgba::NONE`] for no outline.
    pub outline: Rgba,
    /// Outline thickness, as a fraction of the type size.
    pub outline_width: f64,
    /// The soft shadow. [`Rgba::NONE`] for none.
    pub shadow: Rgba,
    /// How far the shadow falls, down and right, as a fraction of type size.
    pub shadow_offset: f64,
    /// How much wider than its letters the shadow is before it is softened, as
    /// a fraction of type size. A shadow only as wide as a thin stroke is mostly
    /// gone once it is blurred (D-248).
    pub shadow_spread: f64,
    /// How soft it is, as a fraction of type size. `0.0` is a hard shadow.
    pub shadow_blur: f64,
    /// What sits behind the words.
    pub backdrop: Backdrop,
    /// The backdrop's colour.
    pub backdrop_fill: Rgba,
    /// An inset border around a [`Backdrop::Fitted`] plate, or [`Rgba::NONE`].
    pub backdrop_border: Rgba,
    /// Border thickness around a fitted plate, as a fraction of type size.
    pub backdrop_border_width: f64,
    /// Backdrop padding left and right, as a fraction of type size.
    pub padding_x: f64,
    /// Backdrop padding above and below, as a fraction of type size.
    pub padding_y: f64,
    /// Corner radius, as a fraction of type size.
    pub radius: f64,
    /// Distance from the frame edge the caption sits against, as a fraction of
    /// frame height. Which edge is [`Placement`]'s business, not the theme's.
    pub margin: f64,
    /// Widest the text may run, as a fraction of frame width.
    pub max_width: f64,
    /// Most lines one cue may wrap to before the renderer shrinks the type.
    pub max_lines: u32,
    /// Character budget per cue, used by [`cues`] before any font exists.
    pub max_chars: usize,
}

/// One caption, and the window it is on screen.
///
/// Times are seconds from the start of the **scene**, and they are closed at
/// the start and open at the end: consecutive cues share a boundary and are
/// never both drawn, because the renderer's `enable` window is `between(t, ...)`
/// on the earlier one and the later one wins the tie by being drawn second.
#[derive(Debug, Clone, PartialEq)]
pub struct Cue {
    /// The words, whitespace already normalized.
    pub text: String,
    /// When it appears, in seconds from the start of the scene.
    pub start: f64,
    /// When it goes.
    pub end: f64,
    /// Each word and when it is said, for a theme timed by the word
    /// ([`SubtitleTheme::highlight`]); empty for every other theme, whose cues
    /// are shown whole (D-220).
    pub words: Vec<SpokenWord>,
    /// The words that begin a line after the first, counted as [`Script`]
    /// counts them, where the lines were chosen for how they read (D-248).
    /// Empty for a cue of one line, and for one the renderer's own even wrap
    /// already breaks in the best place.
    pub breaks: Vec<usize>,
    /// Whether somebody in the story is saying it, where the look shows that
    /// ([`Highlight::aloud`]); never for any other.
    pub aloud: bool,
}

impl Cue {
    /// How long it is on screen.
    #[must_use]
    pub fn duration(&self) -> f64 {
        (self.end - self.start).max(0.0)
    }

    /// The lines [`Cue::breaks`] says it is drawn on, first to last.
    #[must_use]
    pub fn lines(&self) -> Vec<String> {
        let script = Script::new(&self.text);
        let ends = self.breaks.iter().copied().chain([script.len()]);
        let mut from = 0;
        ends.map(|end| {
            let end = end.clamp(from, script.len());
            let line = script.said(from..end).to_owned();
            from = end;
            line
        })
        .collect()
    }
}

/// One scene's caption, cut and timed, and how much of the timing was heard.
#[derive(Debug, Clone, PartialEq)]
pub struct Timed {
    /// The cues, in order, tiling the narration.
    pub cues: Vec<Cue>,
    /// How many of the changes between cues sit on a pause in the narration —
    /// or, from [`word_timed`], how many words were timed by hearing them.
    ///
    /// Counted for the log, so a film whose captions feel late can be told
    /// apart from one whose narration simply never pauses (D-151's rule: the
    /// log records what happened, not what was asked for).
    pub on_pauses: usize,
}

/// Cut one scene's caption text into cues, timed by character count.
///
/// [`timed`] with no narration to listen to — what a silent scene gets, and
/// what every scene got before D-214.
#[must_use]
pub fn cues(text: &str, seconds: f64, budget: usize) -> Vec<Cue> {
    timed(text, seconds, budget, None).cues
}

/// Cut one scene's caption text into timed cues.
///
/// `seconds` is the **narration** duration, not the padded segment duration
/// (D-022): the last cue leaves the screen when the speaking stops, so the
/// frames of silence at the end of a scene are silent in both senses.
///
/// `speech` is where that narration pauses, when somebody has listened to it.
/// With it, a change between two cues is put on the pause the voice makes
/// there; without it — or where no pause is near — time is shared out by
/// character count.
///
/// The cue count is bounded twice — by [`MIN_CUE_SECONDS`], so nothing flickers,
/// and by [`MAX_CUES`], so nothing turns one scene into sixty FFmpeg inputs.
/// When either bound binds, pieces are joined rather than truncated: every
/// word an operator wrote reaches the screen.
///
/// Returns nothing for text that is blank, or for a duration that is not
/// positive — a caption with nowhere to go is not an error, it is nothing.
#[must_use]
pub fn timed(text: &str, seconds: f64, budget: usize, speech: Option<&Speech>) -> Timed {
    let script = Script::new(text);
    if script.is_empty() || !seconds.is_finite() || seconds <= 0.0 {
        return Timed {
            cues: Vec::new(),
            on_pauses: 0,
        };
    }

    let pieces = cut(&script, seconds, budget);

    // One cue has no change to place, so there is nothing to listen for — and
    // its window is computed exactly as it always was, so a scene whose
    // caption is one cue keeps the segment it already has (D-043).
    let (edges, on_pauses) = match speech {
        Some(speech) if pieces.len() > 1 => {
            // Where each word ends, as a share of what there is to say, so a
            // mark and the end of a piece are measured on one ruler.
            let said_by = said_by(&script);
            let marks = marks_of(&script, &said_by);
            let ends: Vec<usize> = pieces.iter().map(|piece| piece.end).collect();
            let shares: Vec<f64> = ends.iter().map(|end| said_by[end - 1]).collect();
            edges_on_pauses(&ends, &shares, &marks, seconds, speech)
        }
        _ => {
            let lengths: Vec<usize> = pieces
                .iter()
                .map(|piece| script.said(piece.clone()).chars().count().max(1))
                .collect();
            (edges_by_share(&lengths, seconds), 0)
        }
    };

    let cues = pieces
        .into_iter()
        .zip(edges.windows(2))
        .map(|(piece, window)| Cue {
            text: script.said(piece).to_owned(),
            start: window[0],
            end: window[1],
            words: Vec::new(),
            breaks: Vec::new(),
            aloud: false,
        })
        .collect();
    Timed { cues, on_pauses }
}

/// How long the last cue of a word-timed scene stays after its last word,
/// in seconds — Recap Forge's, so a line is not snatched away mid-syllable.
pub const LAST_WORD_HOLD: f64 = 0.15;

/// How long a whole phrase stays after its last word where the narration goes
/// on without words: long enough to finish reading it.
const PHRASE_HOLD_SECONDS: f64 = 0.5;

/// A phrase stays up through a silence at the end of its narration this long,
/// rather than go a moment before the picture does.
const PHRASE_TAIL_SECONDS: f64 = 1.0;

/// And is up from a narration's first frame when its first word comes this
/// soon, rather than arrive a moment after the picture did.
const PHRASE_HEAD_SECONDS: f64 = 0.4;

/// The least time a line of a look that shows who is talking is up, where there
/// is time beside it to be had. *He said* between two halves of a sentence is
/// said in a third of a second, and has to be a line of its own there.
const LEAST_BETWEEN_VOICES: f64 = 0.45;

/// How wide a look's words come out on the frame they will be drawn on, where
/// the widest line the look allows is 1 (D-248).
///
/// The renderer's to answer, because it has the letters: this crate holds no
/// fonts. A line is cut by what fits, and thirty-two characters is a poor
/// guess at that — *"William"* and *"Illicit"* are one length and half as wide
/// again — which a look used to make up for by drawing a cue that came out too
/// wide smaller than the one before it.
pub trait Measure {
    /// One word, as it is drawn.
    fn word(&self, word: &str) -> f64;
    /// The gap between two words.
    fn space(&self) -> f64;
}

/// Cut one scene's caption into cues timed by the word, for a theme that
/// lights the word being said (D-220) or shows a phrase as it is said (D-248).
///
/// `heard` is when each word is said, from listening to the narration: one
/// [`SpokenWord`] per whitespace-separated word, in order. Without it — the
/// voice kit is not installed, or the caption is not in Latin letters — each
/// word is placed by [`estimate_words`], which is good to about a tenth of a
/// second where hearing is good to about four hundredths (D-220).
///
/// A cue is as much as the look shows at once, on as many lines as it has, as
/// `measure` finds them to be on the frame, parted where the narration parts:
/// at its punctuation, between its phrases, and where the voice stops
/// ([`Script::cut`]). It is on from its first word until the next cue's first
/// word, so cues tile the speaking; the last one goes [`LAST_WORD_HOLD`] after
/// its last word, or when the narration ends.
///
/// **A whole phrase** ([`Highlight::is_phrase`]) is up [`LEAD_SECONDS`] before
/// its first word, as every other caption is, and stays a moment longer after
/// the last: it is read, and reading does not stop when the voice does. So is
/// a line of a look that shows who is talking ([`Highlight::aloud`]), whose cues
/// change with the speaker; `inside` is whether the text begins in the middle of
/// what somebody is saying ([`dialogue::goes_on`]), and is nothing to any other.
#[must_use]
pub fn word_timed(
    text: &str,
    inside: bool,
    seconds: f64,
    highlight: &Highlight,
    measure: &dyn Measure,
    heard: Option<&[SpokenWord]>,
    speech: Option<&Speech>,
) -> Timed {
    let inside = inside && highlight.aloud.is_some();
    let script = Script::within(text, inside);
    if script.is_empty() || !seconds.is_finite() || seconds <= 0.0 {
        return Timed {
            cues: Vec::new(),
            on_pauses: 0,
        };
    }
    let voices = (highlight.aloud).map(|_| dialogue::said_aloud(&script, inside));
    let (mut times, counted) = match heard {
        Some(heard) if heard.len() == script.tokens() => {
            (each_part(&script, heard, speech), heard.len())
        }
        _ => estimate_words(&script, seconds, speech),
    };
    // Inside the narration, and never backwards: a recognizer can put two
    // words on one instant, and a cue must not start before the one it follows.
    let mut floor = 0.0_f64;
    for time in &mut times {
        let start = if time.0.is_finite() {
            time.0.clamp(floor, seconds)
        } else {
            floor
        };
        let end = if time.1.is_finite() {
            time.1.clamp(start, seconds)
        } else {
            start
        };
        *time = (start, end);
        floor = start;
    }

    let phrase = highlight.is_phrase() || voices.is_some();
    let lead = if phrase { LEAD_SECONDS } else { 0.0 };
    let begins: Vec<f64> = times
        .iter()
        .enumerate()
        .map(|(at, time)| {
            if phrase && at == 0 && time.0 <= PHRASE_HEAD_SECONDS {
                0.0
            } else {
                (time.0 - lead).max(0.0)
            }
        })
        .collect();
    let last = times[times.len() - 1].1;
    let over = if phrase && seconds - last <= PHRASE_TAIL_SECONDS {
        seconds
    } else if phrase {
        last + PHRASE_HOLD_SECONDS
    } else {
        (last + LAST_WORD_HOLD).min(seconds)
    };
    let gone: Vec<f64> = begins[1..].iter().copied().chain([over]).collect();

    let widths = Widths::new(&script, measure.space(), |word| measure.word(word));
    let pieces = script.cut(
        &Room {
            words: highlight.words,
            chars: highlight.chars,
            over: LAST_WORD_OVER,
            lines: Some((highlight.lines, &widths)),
            least: MIN_CUE_SECONDS,
            strict: false,
            voices: voices.as_deref(),
        },
        &Said {
            begins: &begins,
            gone: &gone,
            pauses: &stops_after(&times, speech),
        },
    );
    let mut cues: Vec<Cue> = pieces
        .into_iter()
        .map(|piece| Cue {
            text: script.said(piece.clone()).to_owned(),
            start: begins[piece.start],
            end: gone[piece.end - 1].max(begins[piece.start]),
            words: piece
                .clone()
                .map(|at| SpokenWord {
                    text: script.word(at).to_owned(),
                    start: times[at].0,
                    end: times[at].1,
                })
                .collect(),
            aloud: voices.as_ref().is_some_and(|voices| voices[piece.start]),
            breaks: script
                .set(piece, highlight.lines, &widths)
                .map_or_else(Vec::new, |set| set.breaks),
        })
        .collect();
    if voices.is_some() {
        give_time(&mut cues);
    }
    Timed {
        cues,
        on_pauses: counted,
    }
}

/// Let every cue be up for [`LEAST_BETWEEN_VOICES`] where the one after it, or
/// the one before, has time to spare.
fn give_time(cues: &mut [Cue]) {
    let spare = |cue: &Cue| (cue.duration() - LEAST_BETWEEN_VOICES).max(0.0);
    for at in 0..cues.len() {
        let short = |cues: &[Cue]| (LEAST_BETWEEN_VOICES - cues[at].duration()).max(0.0);
        if at + 1 < cues.len() {
            let more = short(cues).min(spare(&cues[at + 1]));
            cues[at].end += more;
            cues[at + 1].start = cues[at].end;
        }
        if at > 0 {
            let more = short(cues).min(spare(&cues[at - 1]));
            cues[at].start -= more;
            cues[at - 1].end = cues[at].start;
        }
    }
}

/// How many characters over a look's own a cue may run to end where its
/// sentence does, rather than leave the last word alone on the next.
const LAST_WORD_OVER: usize = 4;

/// The time of every word of a script, given the time of each word that was
/// heard: the two that a dash joins were heard as one, and share its time — at
/// the voice's own pause, where it made one between them.
fn each_part(script: &Script, heard: &[SpokenWord], speech: Option<&Speech>) -> Vec<(f64, f64)> {
    let mut times = Vec::with_capacity(script.len());
    while times.len() < script.len() {
        let first = times.len();
        let token = script.token(first);
        let parts: Vec<usize> = (first..script.len())
            .take_while(|&at| script.token(at) == token)
            .map(|at| script.word(at).chars().map(spoken_weight).sum())
            .collect();
        let whole = &heard[token];
        let total = parts.iter().sum::<usize>().max(1);
        let (mut from, mut said) = (whole.start, 0);
        for part in &parts[..parts.len() - 1] {
            said += part;
            #[allow(clippy::cast_precision_loss)]
            let at = whole.start + (whole.end - whole.start) * said as f64 / total as f64;
            let off = |pause: &Pause| (pause.middle() - at).abs();
            let pause = speech.and_then(|speech| {
                speech
                    .pauses
                    .iter()
                    .filter(|pause| pause.start > from && pause.end < whole.end)
                    .filter(|pause| off(pause) <= REACH_SECONDS)
                    .min_by(|a, b| off(a).total_cmp(&off(b)))
            });
            let (stops, resumes) = pause.map_or((at, at), |pause| (pause.start, pause.end));
            times.push((from, stops));
            from = resumes;
        }
        times.push((from, whole.end));
    }
    times
}

/// How long the voice stops after each word.
///
/// A recognizer says when a word begins and is vague about when it is over —
/// its end is usually the next one's beginning, breath and all — so where
/// somebody listened, a stop is a pause in the sound, given to the word whose
/// neighbour begins as it ends.
fn stops_after(times: &[(f64, f64)], speech: Option<&Speech>) -> Vec<f64> {
    let mut stops: Vec<f64> = times
        .windows(2)
        .map(|pair| (pair[1].0 - pair[0].1).max(0.0))
        .collect();
    stops.push(0.0);
    for pause in speech.map_or(&[][..], |speech| &speech.pauses) {
        let off = |at: &usize| (times[*at].0 - pause.end).abs();
        let next = times.partition_point(|time| time.0 < pause.end);
        let resumes = [next.wrapping_sub(1), next]
            .into_iter()
            .filter(|at| (1..times.len()).contains(at))
            .min_by(|a, b| off(a).total_cmp(&off(b)))
            .filter(|at| off(at) <= REACH_SECONDS);
        if let Some(at) = resumes {
            stops[at - 1] = stops[at - 1].max(pause.seconds());
        }
    }
    stops
}

/// How much of a line has been said once each word has, as a share of its
/// characters ([`spoken_weight`]).
#[allow(clippy::cast_precision_loss)]
fn said_by(script: &Script) -> Vec<f64> {
    let total = script
        .text()
        .chars()
        .map(spoken_weight)
        .sum::<usize>()
        .max(1);
    let mut so_far = 0usize;
    (0..script.len())
        .map(|at| {
            so_far += script.word(at).chars().map(spoken_weight).sum::<usize>()
                + usize::from(at > 0 && !script.is_joined(at));
            so_far as f64 / total as f64
        })
        .collect()
}

/// When each word is said, from nothing but the words and the pauses: each
/// word's start and end as its share of the characters, placed between the
/// pauses the punctuation was read with ([`edges_on_pauses`]'s first two
/// steps, a word at a time). Also how many marks landed on a pause.
///
/// Measured on the author's narrations against what a speech recognizer heard
/// (D-220): a word's start is off by 102 ms at the median and 260 ms at the
/// ninetieth percentile. Good enough to follow; not good enough to sing along
/// to, which is why [`word_timed`] prefers to be told.
#[must_use]
pub fn estimate_words(
    script: &Script,
    seconds: f64,
    speech: Option<&Speech>,
) -> (Vec<(f64, f64)>, usize) {
    let said_by = said_by(script);
    let begun = |index: usize| if index == 0 { 0.0 } else { said_by[index - 1] };

    let Some(speech) = speech else {
        let times = (0..said_by.len())
            .map(|index| (begun(index) * seconds, said_by[index] * seconds))
            .collect();
        return (times, 0);
    };
    let marks = marks_of(script, &said_by);
    let pauses = usable_pauses(speech, seconds);
    #[allow(clippy::cast_precision_loss)]
    let reach = REACH_SECONDS
        .max(REACH_SECONDS * (speech.offset - speech.onset) / (marks.len() + 1) as f64);
    let at_marks = pauses_of_marks(&marks, &pauses, speech, reach);
    let heard = heard_places(&marks, &at_marks, &pauses, speech);
    let times = (0..said_by.len())
        .map(|index| {
            (
                between(&heard, begun(index), seconds),
                until(&heard, said_by[index], seconds),
            )
        })
        .collect();
    (times, at_marks.iter().flatten().count())
}

/// A word of a cue as it is drawn, and where it goes after the one before it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DrawnWord {
    /// The letters and marks on screen.
    pub text: String,
    /// What is between it and the word before.
    pub after: After,
}

/// What is between a drawn word and the one before it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum After {
    /// A space, or nothing at all before it on the line.
    Space,
    /// A dash, which holds them together: no space.
    Dash,
    /// The end of the line above.
    Line,
}

/// The words of a cue as they are drawn, one for one the words that are timed.
///
/// A whole phrase is drawn as it was written. A few words at a time are drawn
/// in capitals when the theme says so, without quotation marks around them,
/// and without the comma or full stop after the last — marks a viewer does not
/// need to read along. A word that is nothing but such marks is drawn as
/// written, so there is always a word where one is timed.
#[must_use]
pub fn drawn_words(cue: &Cue, highlight: &Highlight) -> Vec<DrawnWord> {
    let script = Script::new(&cue.text);
    let last = script.len().saturating_sub(1);
    (0..script.len())
        .map(|at| {
            let word = script.word(at);
            let mut shown = word;
            if !highlight.is_phrase() {
                shown = shown.trim_matches(['"', '\u{201c}', '\u{201d}']);
                if at == last && highlight.bare {
                    shown = unstopped(shown);
                } else if at == last {
                    shown = shown.trim_end_matches(['.', ',', ';', ':']);
                }
                if shown.is_empty() {
                    shown = word;
                }
            }
            DrawnWord {
                text: if highlight.capitals {
                    shown.to_uppercase()
                } else {
                    shown.to_owned()
                },
                after: if cue.breaks.contains(&at) {
                    After::Line
                } else if script.is_joined(at) {
                    After::Dash
                } else {
                    After::Space
                },
            }
        })
        .collect()
}

/// The last word of a cue without the marks that stop it, a dash and a
/// trailing-off too. What asks or shouts is kept, and the full stop of *Mr.*
fn unstopped(word: &str) -> &str {
    let own = word.trim_end_matches([',', ';', ':', '…', '।', '—', '–', '-']);
    if ends_sentence(own) {
        own.trim_end_matches('.')
    } else {
        own
    }
}

/// Cut the words into the pieces that will each be one cue (D-214, D-248).
///
/// **A sentence at a time.** A voice stops at a full stop and breathes at a
/// comma, so those are where a cue can change without anybody noticing — and
/// they are the only places [`edges_on_pauses`] can hear. **Measured on the
/// author's 280 narrations**, as the share of changes that fall inside a
/// pause, at the budgets of `classic`, `punch` and `recap`: packed up to the
/// budget and timed by share, as it was before D-214, 59%, 40% and 25%; a
/// sentence at a time and timed on the pauses, 98%, 86% and 47% — the rest
/// being changes in the middle of a phrase, where there is no pause to fall
/// inside.
///
/// Every sentence is its own cue. One longer than the budget is parted where
/// it reads best ([`Script::cut`]), and one too short to be up long enough to
/// read shares a cue with its neighbour.
///
/// **Nothing on screen for less than [`MIN_CUE_SECONDS`]** (D-116) unless the
/// whole scene is, and never more cues than the renderer will spend inputs on
/// ([`MAX_CUES`]) — which is the same rule again: sixty cues that each take a
/// sixtieth of the scene are all there can be. A piece's time is judged by its
/// share of the characters whether or not anybody listened to the narration:
/// the cut is a property of the words, and must not move because a recording
/// was re-levelled.
#[allow(clippy::cast_precision_loss)]
fn cut(script: &Script, seconds: f64, budget: usize) -> Vec<Range<usize>> {
    if seconds < MIN_CUE_SECONDS {
        return std::iter::once(0..script.len()).collect();
    }
    let total = script.text().chars().count().max(1) as f64;
    let mut through = 0usize;
    let (begins, gone): (Vec<f64>, Vec<f64>) = (0..script.len())
        .map(|at| {
            let before = through + usize::from(at > 0 && !script.is_joined(at));
            through = before + script.word(at).chars().count();
            (
                seconds * before as f64 / total,
                seconds * through as f64 / total,
            )
        })
        .unzip();
    script.cut(
        &Room {
            words: usize::MAX,
            chars: budget.max(8),
            over: LAST_WORD_OVER,
            lines: None,
            least: MIN_CUE_SECONDS.max(seconds / MAX_CUES as f64),
            strict: true,
            voices: None,
        },
        &Said {
            begins: &begins,
            gone: &gone,
            pauses: &[],
        },
    )
}

/// Whether `word` is the last of a sentence, given the word after it.
///
/// [`ends_sentence`] is the chapter importer's rule, titles and initials
/// included, so a caption and a chapter are cut at the same stops. One case is
/// added that only shows with the next word in hand: a trailing-off —
/// *"He left... and came back."* — is a pause inside a sentence, and the lower
/// case that follows is what says so.
pub(crate) fn closes_a_sentence(word: &str, next: &str) -> bool {
    // Each item of a status panel is a line of its own on screen (D-236).
    if word.ends_with(']') && next.starts_with('[') {
        return true;
    }
    if !ends_sentence(word) || hindi::never_begins(next) {
        return false;
    }
    let bare = word.trim_end_matches(['"', '\'', ')', ']', '»', '”', '’']);
    let trails_off = bare.ends_with("..") || bare.ends_with('…');
    // Hindi has no capitals to say that a new sentence began, so there a
    // trailing-off carries on — *"तुम... तुम कौन हो?"* is one cue, as its
    // English is — unless a quotation opens or closes at it (D-236).
    let quoted = bare.len() < word.len() || next.starts_with(['"', '\'', '“', '‘', '«']);
    let carries_on = next
        .chars()
        .find(|c| c.is_alphanumeric())
        .is_some_and(|c| c.is_lowercase() || (!quoted && c.is_alphabetic() && !c.is_uppercase()));
    !(trails_off && carries_on)
}

/// Where each cue starts and the last one ends, with time shared out by
/// character count.
///
/// The best proxy for speech rate available without listening (D-072), and
/// what a silent scene still uses. Each edge is computed from a running total
/// rather than accumulated, so rounding never compounds along a long scene.
fn edges_by_share(lengths: &[usize], seconds: f64) -> Vec<f64> {
    let total: usize = lengths.iter().sum();
    #[allow(clippy::cast_precision_loss)]
    let total_f = total as f64;

    let mut edges = Vec::with_capacity(lengths.len() + 1);
    let mut before = 0usize;
    edges.push(0.0);
    for length in lengths {
        before += length;
        #[allow(clippy::cast_precision_loss)]
        edges.push(seconds * (before as f64) / total_f);
    }
    edges
}

/// A cue appears this long before its first word, in seconds.
///
/// The author's other renderer's figure. Fifty milliseconds is a frame and a
/// half at 30 fps, so the line is up on the frame before its first word
/// rather than the frame after.
const LEAD_SECONDS: f64 = 0.05;

/// How far a pause may sit from where the characters put a change and still
/// be the pause that change belongs to, in seconds.
const REACH_SECONDS: f64 = 0.35;

/// What it costs to leave a change where the characters put it.
const UNHEARD_COST: f64 = 1.0;

/// How far a pause no mark claimed may be from a change in the middle of a
/// phrase and still be taken for that change's own breath, in seconds.
const STRAY_REACH_SECONDS: f64 = 0.12;

/// Where each cue starts and the last one ends, with every change the
/// narration has a place for moved to that place (D-214). Also how many
/// landed on a pause.
///
/// Three steps, each working from what the one before it established:
///
/// 1. **The punctuation.** The full stops and commas are lined up against the
///    pauses, in order ([`pauses_of_marks`]). A change that falls on a mark
///    takes that mark's pause, and starts [`LEAD_SECONDS`] before the voice
///    does.
/// 2. **Between the marks that were heard.** A change in the middle of a
///    phrase has no pause of its own, so it is placed by its share of the
///    characters — of the stretch between the two nearest marks that were
///    heard, where the clock and the text are known to agree.
/// 3. **A breath of its own**, if there is a pause no mark claimed within
///    [`STRAY_REACH_SECONDS`] of where step 2 put it ([`match_pauses`]).
///
/// **Measured against the voice service's own time for every word**, on 70
/// takes of the author's narration at the `recap` budget, as the error nine
/// changes in ten are inside: after a full stop or a comma, 0.47 s by share
/// of the characters and 0.11 s here; in the middle of a phrase, 0.43 s and
/// 0.25 s. By share, 22 of 64 changes after a mark came more than 0.3 s
/// *before* their word; here, 2 of 87.
fn edges_on_pauses(
    ends: &[usize],
    shares: &[f64],
    marks: &[Mark],
    seconds: f64,
    speech: &Speech,
) -> (Vec<f64>, usize) {
    let cues = ends.len();
    let pauses = usable_pauses(speech, seconds);

    // The punctuation first. A change that falls on a full stop or a comma
    // takes the pause that mark was read with, and which pause that is comes
    // from the marks and the pauses *in order* — see [`pauses_of_marks`].
    #[allow(clippy::cast_precision_loss)]
    let reach = REACH_SECONDS.max(REACH_SECONDS * (speech.offset - speech.onset) / cues as f64);
    let at_marks = pauses_of_marks(marks, &pauses, speech, reach);
    let mut matched: Vec<Option<usize>> = ends[..cues - 1]
        .iter()
        .map(|said| {
            marks
                .iter()
                .position(|mark| mark.words == *said)
                .and_then(|mark| at_marks[mark])
        })
        .collect();

    // Then everything else, **between the marks that were heard**. Each of
    // those is a place where the clock and the text are known to agree — the
    // voice stops at the pause's first edge having said this much, and starts
    // again at its second. A change in the middle of a phrase is placed by its
    // share of the characters *of that phrase*, between the two nearest such
    // places, instead of by its share of the whole line: the same assumption
    // about pace, held over five words rather than fifty.
    let heard = heard_places(marks, &at_marks, &pauses, speech);
    let expected: Vec<f64> = shares[..cues - 1]
        .iter()
        .map(|share| between(&heard, *share, seconds))
        .collect();

    // A change in the middle of a phrase may still have a breath of its own —
    // a pause no mark claimed, close by. Close: it is only a stray pause, and
    // nothing says it belongs to this word rather than the next.
    let free: Vec<usize> = (0..pauses.len())
        .filter(|pause| !at_marks.contains(&Some(*pause)))
        .collect();
    let plain: Vec<usize> = (0..cues - 1)
        .filter(|change| !marks.iter().any(|mark| mark.words == ends[*change]))
        .collect();
    if !plain.is_empty() && !free.is_empty() {
        let wanted: Vec<f64> = plain.iter().map(|change| expected[*change]).collect();
        let among: Vec<Pause> = free.iter().map(|pause| pauses[*pause]).collect();
        let nearby = match_pauses(&wanted, &among, STRAY_REACH_SECONDS);
        for (change, pause) in plain.iter().zip(nearby) {
            matched[*change] = pause.map(|index| free[index]);
        }
    }

    // Every cue keeps its [`MIN_CUE_SECONDS`], pause or no pause. `cut` has
    // already made sure there is room: it leaves no more cues than fit.
    let mut edges = Vec::with_capacity(cues + 1);
    let mut on_pauses = 0;
    edges.push(0.0);
    for (index, wanted) in expected.iter().enumerate() {
        let wanted = match matched[index] {
            Some(pause) => (pauses[pause].end - LEAD_SECONDS).max(pauses[pause].start),
            None => *wanted,
        };
        #[allow(clippy::cast_precision_loss)]
        let still_to_come = (cues - 1 - index) as f64;
        // The upper bound is applied last, because it is the one that leaves
        // room for the cues still to come. `cut` leaves no more cues than fit,
        // so `earliest` never truly exceeds `latest` — but the two are sums of
        // the same numbers taken in a different order, and at the exact
        // boundary rounding puts one a hair above the other. Measured: a
        // 4.92 s scene of four cues, where an even share taken as the way out
        // of that "impossible" case left a cue of 0.57 s.
        let earliest = edges[index] + MIN_CUE_SECONDS;
        let latest = seconds - still_to_come * MIN_CUE_SECONDS;
        let edge = wanted.max(earliest).min(latest);
        if let Some(pause) = matched[index]
            && edge >= pauses[pause].start
            && edge <= pauses[pause].end
        {
            on_pauses += 1;
        }
        edges.push(edge);
    }
    edges.push(seconds);
    (edges, on_pauses)
}

/// The pauses a change may be put on: inside the narration, and of some length.
fn usable_pauses(speech: &Speech, seconds: f64) -> Vec<Pause> {
    speech
        .pauses
        .iter()
        .copied()
        .filter(|pause| pause.start > 0.0 && pause.end < seconds && pause.end > pause.start)
        .collect()
}

/// Every place the clock and the text are known to agree, as `(share said,
/// voice stops, voice resumes)`: the start and the end of the speaking, and
/// each mark that was heard on a pause.
fn heard_places(
    marks: &[Mark],
    at_marks: &[Option<usize>],
    pauses: &[Pause],
    speech: &Speech,
) -> Vec<(f64, f64, f64)> {
    let mut heard: Vec<(f64, f64, f64)> = vec![(0.0, speech.onset, speech.onset)];
    for (mark, pause) in marks.iter().zip(at_marks) {
        if let Some(pause) = pause {
            heard.push((mark.share, pauses[*pause].start, pauses[*pause].end));
        }
    }
    heard.push((1.0, speech.offset, speech.offset));
    heard
}

/// When `share` of the text has been said **and the voice has gone on**:
/// placed by its share of the characters between the two nearest places in
/// `heard`, and on a heard mark, the instant the voice resumes after it.
fn between(heard: &[(f64, f64, f64)], share: f64, seconds: f64) -> f64 {
    let after = heard
        .partition_point(|place| place.0 <= share)
        .clamp(1, heard.len() - 1);
    let (from, _, resumes) = heard[after - 1];
    let (to, stops, _) = heard[after];
    if to <= from {
        return resumes;
    }
    (resumes + (share - from) / (to - from) * (stops - resumes)).clamp(0.0, seconds)
}

/// As [`between`], except that on a heard mark it is the instant the voice
/// **stops** there: when a word that ends on a full stop is finished.
fn until(heard: &[(f64, f64, f64)], share: f64, seconds: f64) -> f64 {
    let after = heard
        .partition_point(|place| place.0 < share)
        .clamp(1, heard.len() - 1);
    let (from, _, resumes) = heard[after - 1];
    let (to, stops, _) = heard[after];
    if to <= from {
        return stops;
    }
    (resumes + (share - from) / (to - from) * (stops - resumes)).clamp(0.0, seconds)
}

/// How much one character is to say, in characters.
///
/// A letter is one. **A digit is five**, because a numeral is the one thing
/// on the page that is far longer aloud than written: *"128"* is three
/// characters and *"one hundred and twenty-eight"* is twenty-seven, *"3,600"*
/// five and twenty-six, *"80"* two and six. Counted as written, every mark
/// after a number is expected too early. Measured on the author's scene 279,
/// *"…one more time. Strength, 128. Spirit, 128."*, against the voice
/// service's own sentence boundaries: counted as written, both changes took
/// the pause after their own, 0.87 s and 0.90 s late; counted this way, both
/// take their own.
///
/// Only for placing things in a narration somebody listened to. Time shared
/// out with no narration to hear is counted as it always was (D-043).
fn spoken_weight(character: char) -> usize {
    if character.is_ascii_digit() { 5 } else { 1 }
}

/// A full stop or a comma with words after it: somewhere a voice may pause.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Mark {
    /// How many words have been said when it is reached.
    words: usize,
    /// How much of the text has been said, by characters.
    share: f64,
    /// A sentence ends here, rather than a clause.
    sentence: bool,
}

/// Every place in the words where the punctuation says a voice may pause.
/// `said_by[i]` is the share of the characters said once word `i` has been.
fn marks_of(script: &Script, said_by: &[f64]) -> Vec<Mark> {
    let mut marks = Vec::new();
    let inside = script.len().saturating_sub(1);
    for (index, share) in said_by.iter().enumerate().take(inside) {
        let sentence = closes_a_sentence(script.word(index), script.word(index + 1));
        if sentence || ends_clause(script.word(index)) {
            marks.push(Mark {
                words: index + 1,
                share: *share,
                sentence,
            });
        }
    }
    marks
}

/// What it costs to leave a full stop with no pause, and a comma with none.
///
/// A voice nearly always stops at the end of a sentence and often runs
/// through a comma.
const SILENT_STOP_COST: f64 = 1.5;
const SILENT_COMMA_COST: f64 = 0.4;

/// What it costs to leave a pause with no mark: a breath the punctuation did
/// not ask for. More for a long one, which is rarely an accident.
const STRAY_PAUSE_COST: f64 = 0.5;

/// A pause this long is a sentence ending, and one this short is not.
const LONG_PAUSE_SECONDS: f64 = 0.3;
const SHORT_PAUSE_SECONDS: f64 = 0.2;

/// The furthest a pause may be from where the characters put a mark and still
/// be that mark's, in seconds. Generous, because the order does most of the
/// work here and the distance only has to rule out the absurd.
const FURTHEST_SECONDS: f64 = 1.5;

/// For each mark, the pause the voice made at it — or none.
///
/// The marks and the pauses are two lists in the same order, and they mostly
/// correspond: measured on the author's 280 narrations, 658 pauses against
/// 597 marks. So this lines one list up against the other — the classic
/// alignment, where a mark may go unpaused, a pause may go unmarked, and a
/// pairing costs what the two disagree by: how far the pause is from where the
/// characters put the mark, and whether a full stop has been given a breath
/// too short for one.
///
/// It is what [`match_pauses`] alone could not do. That places each change by
/// distance from a guess, and the guess is made of character counts — which
/// say *"128"* is three characters and *"Moms, man."* is ten, when the first is
/// six words aloud and the second is said slowly. **Measured against the voice
/// service's own sentence boundaries for 213 takes**, on the 159 changes that
/// begin a sentence: by distance alone, 147 within 0.15 s; lined up in order,
/// 158. The one left follows a comma the voice ran straight through, beside a
/// long pause this gives to the comma — 1.33 s late.
fn pauses_of_marks(
    marks: &[Mark],
    pauses: &[Pause],
    speech: &Speech,
    reach: f64,
) -> Vec<Option<usize>> {
    let (m, p) = (marks.len(), pauses.len());
    if m == 0 || p == 0 {
        return vec![None; m];
    }
    let stray = |pause: &Pause| STRAY_PAUSE_COST * (1.0 + (pause.seconds() / 0.4).min(1.0));
    let silent = |mark: &Mark| {
        if mark.sentence {
            SILENT_STOP_COST
        } else {
            SILENT_COMMA_COST
        }
    };

    // `cost[i][j]`: the cheapest way to have dealt with the first `i` marks
    // and the first `j` pauses.
    let mut cost = vec![vec![f64::INFINITY; p + 1]; m + 1];
    // 0: mark unpaused, 1: pause unmarked, 2: paired.
    let mut how = vec![vec![0u8; p + 1]; m + 1];
    cost[0][0] = 0.0;
    for j in 1..=p {
        cost[0][j] = cost[0][j - 1] + stray(&pauses[j - 1]);
        how[0][j] = 1;
    }
    for i in 1..=m {
        let mark = &marks[i - 1];
        let wanted = speech.when_spoken(mark.share);
        cost[i][0] = cost[i - 1][0] + silent(mark);
        for j in 1..=p {
            let pause = &pauses[j - 1];
            let mut best = cost[i - 1][j] + silent(mark);
            let mut by = 0u8;
            let unmarked = cost[i][j - 1] + stray(pause);
            if unmarked < best {
                best = unmarked;
                by = 1;
            }
            let off = (pause.middle() - wanted).abs();
            if off <= FURTHEST_SECONDS {
                let within = reach * (1.0 + (pause.seconds() / 0.4).min(1.0));
                let mismatch = if mark.sentence && pause.seconds() < SHORT_PAUSE_SECONDS {
                    0.6
                } else if !mark.sentence && pause.seconds() >= LONG_PAUSE_SECONDS {
                    0.3
                } else {
                    0.0
                };
                let paired = cost[i - 1][j - 1] + (off / within).powi(2).min(4.0) * 0.25 + mismatch;
                if paired < best {
                    best = paired;
                    by = 2;
                }
            }
            cost[i][j] = best;
            how[i][j] = by;
        }
    }

    let mut of = vec![None; m];
    let (mut i, mut j) = (m, p);
    while i > 0 || j > 0 {
        match (i, j, how[i][j]) {
            (0, _, _) => j -= 1,
            (_, 0, _) => i -= 1,
            (_, _, 2) => {
                of[i - 1] = Some(j - 1);
                i -= 1;
                j -= 1;
            }
            (_, _, 1) => j -= 1,
            _ => i -= 1,
        }
    }
    of
}

/// For each change, the pause it moves to — or none.
///
/// Changes and pauses are both in time order and a pause is used once, so this
/// is a shortest path through a grid: `cheapest[j]` is the best way to have
/// placed the changes so far using only pauses before `j`. One pass per
/// change, with a running minimum standing in for the inner search — a scene
/// of sixty cues over an hour of pauses is sixty passes, not sixty squared.
fn match_pauses(expected: &[f64], pauses: &[Pause], reach: f64) -> Vec<Option<usize>> {
    let changes = expected.len();
    let free = pauses.len() + 1;

    let mut cheapest = vec![0.0f64; free];
    // `took[k][j]`: how change `k` was placed on the way to `cheapest[j]` —
    // the pause it took, and the column that was arrived from.
    let mut took: Vec<Vec<(Option<usize>, usize)>> = Vec::with_capacity(changes);

    for wanted in expected {
        let mut next = vec![f64::INFINITY; free];
        let mut how = vec![(None, 0usize); free];

        // Left where the characters put it: the same pauses stay free.
        for column in 0..free {
            if cheapest[column].is_finite() {
                next[column] = cheapest[column] + UNHEARD_COST;
                how[column] = (None, column);
            }
        }

        // Moved onto pause `p`, from the cheapest state that had it free.
        let mut least = f64::INFINITY;
        let mut least_at = 0usize;
        for (p, pause) in pauses.iter().enumerate() {
            if cheapest[p] < least {
                least = cheapest[p];
                least_at = p;
            }
            let long = (pause.seconds() / 0.4).min(1.0);
            let within = reach * (1.0 + long);
            let off = (pause.middle() - wanted).abs();
            if off > within || !least.is_finite() {
                continue;
            }
            // A long pause is worth reaching for: it is a sentence ending.
            let cost = least + (off / within).powi(2) - 0.3 * (pause.seconds() / 0.3).min(1.0);
            if cost < next[p + 1] {
                next[p + 1] = cost;
                how[p + 1] = (Some(p), least_at);
            }
        }

        cheapest = next;
        took.push(how);
    }

    let mut column = (0..free)
        .min_by(|a, b| cheapest[*a].total_cmp(&cheapest[*b]))
        .unwrap_or(0);
    let mut matched = vec![None; changes];
    for change in (0..changes).rev() {
        let (pause, came_from) = took[change][column];
        matched[change] = pause;
        column = came_from;
    }
    matched
}

/// One line of a subtitle file: when it shows, in seconds from the start of
/// the **film**, and what it says.
#[derive(Debug, Clone, PartialEq)]
pub struct Line {
    /// When it appears.
    pub start: f64,
    /// When it goes.
    pub end: f64,
    /// The words.
    pub text: String,
}

/// A film's captions as a SubRip (`.srt`) file (D-214).
///
/// The format every player and every upload form reads: a counter, a window
/// to the millisecond, the words, a blank line. Written with CRLF because that
/// is what SubRip itself writes and no reader objects to it; UTF-8, without a
/// byte-order mark.
///
/// A line that would be on screen for no time at all once rounded to a
/// millisecond is left out rather than written as `00:00:01,000 -->
/// 00:00:01,000`, which some players show for ever — and so is one whose time
/// is not a number, because a window invented for it would be a lie about
/// when it is said. The counter stays consecutive.
#[must_use]
pub fn srt(lines: &[Line]) -> String {
    let mut out = String::new();
    let mut number = 0usize;
    for line in lines {
        if !line.start.is_finite() || !line.end.is_finite() {
            continue;
        }
        let (start, end) = (milliseconds(line.start), milliseconds(line.end));
        let text = line.text.trim();
        if end <= start || text.is_empty() {
            continue;
        }
        number += 1;
        out.push_str(&format!(
            "{number}\r\n{} --> {}\r\n{text}\r\n\r\n",
            clock(start),
            clock(end)
        ));
    }
    out
}

/// Seconds as whole milliseconds, never negative.
fn milliseconds(seconds: f64) -> u64 {
    if seconds <= 0.0 {
        return 0;
    }
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let rounded = (seconds * 1000.0).round() as u64;
    rounded
}

/// `HH:MM:SS,mmm` — SubRip's clock, with its comma.
fn clock(milliseconds: u64) -> String {
    format!(
        "{:02}:{:02}:{:02},{:03}",
        milliseconds / 3_600_000,
        milliseconds / 60_000 % 60,
        milliseconds / 1_000 % 60,
        milliseconds % 1_000
    )
}

/// Everything about a scene's subtitles that changes the pixels (D-043).
///
/// This is what the segment cache key hashes. It is a *rendered* description
/// rather than the structs themselves, for the same reason [`crate::project::TtsSettings`]
/// is a list of strings: a key derived from a `#[derive(Hash)]` on a struct
/// changes silently when a field is added, and a key derived from text changes
/// only when the text does.
#[derive(Debug, Clone, PartialEq)]
pub struct SubtitleSpec {
    /// The look.
    pub theme: SubtitleTheme,
    /// Which edge it sits against.
    pub placement: Placement,
    /// How far in from there, as a share of the frame's height: nothing, unless
    /// it is clear of writing in the picture ([`SubtitleTheme::clear_of`]).
    pub lift: f64,
    /// The cues, already timed.
    pub cues: Vec<Cue>,
}

impl SubtitleSpec {
    /// Whether this draws anything. A scene with no caption text resolves to a
    /// spec with no cues, and the renderer must treat that as "no subtitles"
    /// rather than as "an empty subtitle".
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.cues.is_empty()
    }

    /// The lines a cache key is built from — the theme, the placement, and
    /// every cue's text and timing to the millisecond — for a film of `output`.
    ///
    /// Millisecond precision, not full float precision: two runs that differ
    /// only in the last bits of a measured duration would otherwise miss the
    /// cache for a difference no viewer could see. A millisecond is far below
    /// one frame at any frame rate we render.
    #[must_use]
    pub fn key_fields(&self, output: OutputSpec) -> Vec<String> {
        let mut fields = Vec::with_capacity(self.cues.len() + 2);
        fields.push(format!("theme={}", self.theme.as_str()));
        fields.push(format!("place={}", self.placement.as_str()));
        if self.lift > 0.0 {
            fields.push(format!("lift={:.4}", self.lift));
        }
        // D-228. A look's name stood for its numbers until one of them was
        // wrong: `stranger` and `storybook` were drawn with their words run
        // together, and a segment kept from then would be handed back under
        // the same name. The gap is in the key for the looks that set one, so
        // the looks that do not key exactly as they always have.
        // D-244, the same way: a revealing line's newest word used to grow over
        // the gap before it, and grows away from it now.
        if self.theme.highlight().is_some_and(|h| h.reveal) {
            fields.push("pop=from-the-gap".to_owned());
        }
        // D-248, twice more: the word being said grows in its own place, and
        // the type of a look timed by the word is sized to a narrow frame.
        if self.theme.highlight().is_some_and(|h| h.grow > 1.0) {
            fields.push("grow=in-place".to_owned());
        }
        let size = self.theme.on_frame(output).size;
        if size < self.theme.style().size * f64::from(output.height()) {
            fields.push(format!("size={size:.2}"));
        }
        let gap = self.theme.style().word_gap;
        if gap > 0.0 {
            fields.push(format!("gap={gap}"));
        }
        for cue in &self.cues {
            let mut field = format!("{:.3}>{:.3}:{}", cue.start, cue.end, cue.text.as_str());
            // When each word lights up is in the picture, so it is in the key —
            // and only for a cue that has words, so no other key changes (D-220).
            if !cue.words.is_empty() {
                field.push_str("|w");
                for word in &cue.words {
                    field.push_str(&format!(",{:.3}", word.start));
                }
            }
            // And where its lines break, for one whose lines were chosen
            // (D-248): a cue left to the renderer's own wrap keys as it did.
            if !cue.breaks.is_empty() {
                field.push_str("|b");
                for at in &cue.breaks {
                    field.push_str(&format!(",{at}"));
                }
            }
            // And whose it is, which only a look that shows it ever sets (D-259).
            if cue.aloud {
                field.push_str("|aloud");
            }
            fields.push(field);
        }
        fields
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Aspect;

    /// 1080p, landscape: the frame most of these are about.
    fn frame() -> OutputSpec {
        OutputSpec::new(Aspect::Landscape16x9, 1080, 30).unwrap()
    }

    /// A line as a caption holds it: single spaces, none at the ends.
    fn tidy(text: &str) -> String {
        text.split_whitespace().collect::<Vec<_>>().join(" ")
    }

    /// Type every letter of which is as wide as every other, so many to a line.
    struct Typewriter(f64);

    impl Measure for Typewriter {
        #[allow(clippy::cast_precision_loss)]
        fn word(&self, word: &str) -> f64 {
            word.chars().count() as f64 / self.0
        }

        fn space(&self) -> f64 {
            1.0 / self.0
        }
    }

    /// A line cut for a look, on a frame a line of it fits however long.
    fn by_the_word(
        text: &str,
        seconds: f64,
        look: &Highlight,
        heard: Option<&[SpokenWord]>,
        speech: Option<&Speech>,
    ) -> Timed {
        word_timed(
            text,
            false,
            seconds,
            look,
            &Typewriter(1000.0),
            heard,
            speech,
        )
    }

    /// The pieces on their own.
    fn texts(cues: &[Cue]) -> Vec<&str> {
        cues.iter().map(|cue| cue.text.as_str()).collect()
    }

    /// D-248. Captions keep off a sign in the picture: just clear of it, at
    /// the end of the frame they were put at. They cross to the other end only
    /// from a sign that would have them in the middle of the picture, and only
    /// when nothing is written there. No other look moves at all.
    #[test]
    fn a_caption_keeps_off_the_writing_in_a_picture() {
        let row = |left: f64, right: f64, top: f64, tall: f64| Area {
            left,
            top,
            right,
            bottom: top + tall,
        };
        // The same row as far from the other edge.
        let turned = |row: &Area| Area {
            top: 1.0 - row.bottom,
            bottom: 1.0 - row.top,
            ..*row
        };
        let written = |writing: Vec<Area>| OnScreen {
            writing,
            faces: Vec::new(),
        };
        let (top, bottom) = (Placement::Top, Placement::Bottom);
        let sign = row(0.35, 0.62, 0.86, 0.04);
        let above = row(0.40, 0.60, 0.77, 0.04);
        let heading = row(0.40, 0.60, 0.12, 0.04);
        let window: Vec<Area> = [0.58, 0.66, 0.74, 0.82, 0.90]
            .map(|top| row(0.3, 0.7, top, 0.04))
            .to_vec();
        for look in [SubtitleTheme::Episode, SubtitleTheme::Follow] {
            for chosen in Placement::ALL {
                let there = |rows: &[Area]| -> Vec<Area> {
                    match chosen {
                        Placement::Bottom => rows.to_vec(),
                        Placement::Top => rows.iter().map(turned).collect(),
                    }
                };
                let goes = |rows: &[Area]| look.clear_of(&[written(there(rows))], chosen, frame());
                let stays = (chosen, 0.0);
                assert_eq!(goes(&[]), stays);
                assert_eq!(goes(&[row(0.02, 0.12, 0.86, 0.04)]), stays, "beside them");
                assert_eq!(goes(&[row(0.3, 0.7, 0.70, 0.04)]), stays, "above them");
                assert_eq!(goes(&[heading]), stays, "at the other end");
                assert_eq!(goes(&[row(0.35, 0.62, 0.86, 0.015)]), stays, "too small");

                // Past one sign, or past both lines of one.
                for (rows, highest) in [(vec![sign], 0.86), (vec![above, sign], 0.77)] {
                    let (end, lift) = goes(&rows);
                    assert_eq!(end, chosen);
                    let own = look.area(bottom, frame());
                    let between = highest - (own.bottom - lift);
                    assert!(
                        (0.02..0.05).contains(&between),
                        "{look} {chosen}: {between:.3} between the sign and the captions"
                    );
                }
                // A window over the whole of their half of the picture, and
                // one with its title far above its last line.
                assert_eq!(goes(&window), (chosen.other(), 0.0));
                let title = row(0.40, 0.60, 0.66, 0.04);
                assert_eq!(goes(&[title, sign]), (chosen.other(), 0.0), "inside it");
                let both = [&window[..], &[heading]].concat();
                assert_eq!(goes(&both), stays, "nowhere is better");
            }
        }
        for look in SubtitleTheme::ALL {
            if !look.steps_aside() {
                assert_eq!(
                    look.clear_of(&[written(vec![sign])], bottom, frame()),
                    (bottom, 0.0),
                    "{look}"
                );
                assert_eq!(
                    look.clear_of(&[written(vec![heading])], top, frame()),
                    (top, 0.0),
                    "{look}"
                );
            }
        }
    }

    /// D-255. Captions do not go onto somebody's face to get off a sign: not at
    /// the other end of the frame, and not just past the sign. One that is there
    /// for a moment does not stop them, nor one that they were over anyway.
    #[test]
    fn a_caption_does_not_leave_a_sign_for_a_face() {
        let area = |left: f64, top: f64, right: f64, bottom: f64| Area {
            left,
            top,
            right,
            bottom,
        };
        let (look, bottom) = (SubtitleTheme::Follow, Placement::Bottom);
        // Paving stones, as far up as the middle of the picture: only the top
        // is clear of them.
        let paving: Vec<Area> = [0.58, 0.66, 0.74, 0.82, 0.90]
            .map(|top| area(0.3, top, 0.7, top + 0.04))
            .to_vec();
        let sign = vec![area(0.35, 0.86, 0.62, 0.9)];
        let own = look.area(bottom, frame());
        let goes = |writing: &[Area], faces: &[Area], shown: usize| {
            let scene: Vec<OnScreen> = (0..17)
                .map(|at| OnScreen {
                    writing: writing.to_vec(),
                    faces: if at < shown { faces.to_vec() } else { vec![] },
                })
                .collect();
            look.clear_of(&scene, bottom, frame())
        };
        let (over, under) = (area(0.45, 0.02, 0.6, 0.3), area(0.45, 0.7, 0.6, 0.78));
        let top = (Placement::Top, 0.0);
        assert_eq!(goes(&paving, &[], 17), top);
        let (end, lift) = goes(&paving, &[over], 17);
        let past = own.bottom - lift;
        assert!(end == bottom && (0.5..0.58).contains(&past), "{end} {past}");
        assert_eq!(goes(&paving, &[over], 2), top, "a face that goes by");
        assert_eq!(goes(&paving, &[area(0.02, 0.02, 0.1, 0.3)], 17), top);
        // A face there too, and a sign that is as tall as the picture is.
        let middle = area(0.45, 0.35, 0.6, 0.6);
        assert_eq!(
            goes(&paving, &[over, middle], 17),
            top,
            "a sign can be read"
        );
        let board = [&paving[..], &[area(0.3, 0.4, 0.7, 0.44)]].concat();
        assert_eq!(goes(&board, &[over], 17), top);

        let (end, lift) = goes(&sign, &[], 17);
        assert!(end == bottom && lift > 0.05);
        assert_eq!(goes(&sign, &[under], 17), top, "a face just past a sign");
        assert_eq!(goes(&sign, &[under, over], 17), (bottom, lift));
        assert_eq!(goes(&sign, &[under], 2), (bottom, lift));
        assert_eq!(
            goes(&[], &[own], 17),
            (bottom, 0.0),
            "no sign to be clear of"
        );
    }

    /// How well the places a line was cut read ([`crate::phrase::cost`]).
    fn costs_of_the_cuts(text: &str, cues: &[Cue]) -> Vec<f64> {
        let script = Script::new(text);
        let mut words = 0;
        cues[..cues.len() - 1]
            .iter()
            .map(|cue| {
                words += Script::new(&cue.text).len();
                script.costs()[words - 1]
            })
            .collect()
    }

    /// D-228. An outline grows a letter by its width on both sides, so it
    /// takes twice that out of every gap between words. A look that sets a
    /// floor under the gap has to leave something of it showing — and the
    /// looks that set none are the ones pinned by hash, which must not move.
    #[test]
    fn a_word_gap_is_wider_than_the_edge_that_eats_it() {
        for theme in SubtitleTheme::ALL {
            let style = theme.style();
            assert!(
                style.word_gap.is_finite() && style.word_gap >= 0.0,
                "{theme}"
            );
            if style.word_gap > 0.0 {
                let showing = style.word_gap - 2.0 * style.outline_width;
                assert!(
                    showing >= 0.15,
                    "{theme}: a {} gap under a {} edge leaves {showing:.3} of the type size \
                     between words, and they read as one",
                    style.word_gap,
                    style.outline_width
                );
            }
        }
        let floored: Vec<&str> = SubtitleTheme::ALL
            .iter()
            .filter(|t| t.style().word_gap > 0.0)
            .map(|t| t.as_str())
            .collect();
        assert_eq!(floored, ["comic", "stranger", "storybook", "cinematic"]);
    }

    /// D-228. The word gap is part of the picture, so it is part of the key —
    /// for the looks that have one. Every other look keys as it did before
    /// the field existed, or every film already rendered would be made again.
    #[test]
    fn a_word_gap_is_in_the_cache_key_and_nothing_else_moved() {
        let keyed = |theme: SubtitleTheme| {
            SubtitleSpec {
                theme,
                placement: Placement::Bottom,
                lift: 0.0,
                cues: Vec::new(),
            }
            .key_fields(frame())
        };
        for theme in SubtitleTheme::ALL {
            let mut want = vec![format!("theme={theme}"), "place=bottom".to_owned()];
            // D-244 and D-248: drawn differently, so kept differently.
            if matches!(theme, SubtitleTheme::Reveal | SubtitleTheme::WordPop) {
                want.push("pop=from-the-gap".to_owned());
            }
            if matches!(
                theme,
                SubtitleTheme::Bounce
                    | SubtitleTheme::Karaoke
                    | SubtitleTheme::Storybook
                    | SubtitleTheme::Cinematic
            ) {
                want.push("grow=in-place".to_owned());
            }
            let gap = theme.style().word_gap;
            if gap > 0.0 {
                want.push(format!("gap={gap}"));
            }
            assert_eq!(keyed(theme), want, "{theme}: its key has changed");
        }
        assert_eq!(keyed(SubtitleTheme::Stranger)[2], "gap=0.36");
    }

    #[test]
    fn every_theme_round_trips_through_its_name() {
        for theme in SubtitleTheme::ALL {
            assert_eq!(SubtitleTheme::parse(theme.as_str()), Some(theme));
            assert_eq!(
                SubtitleTheme::parse(&format!("  {}  ", theme.as_str().to_uppercase())),
                Some(theme),
                "the name is case- and whitespace-insensitive"
            );
        }
        assert_eq!(SubtitleTheme::parse("clasic"), None, "D-055: no fallback");
        assert_eq!(SubtitleTheme::parse(""), None);
    }

    #[test]
    fn every_theme_name_is_distinct_and_listed() {
        let mut names: Vec<&str> = SubtitleTheme::ALL.iter().map(|t| t.as_str()).collect();
        let count = names.len();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), count, "two themes share a name");

        let listed = SubtitleTheme::names();
        for theme in SubtitleTheme::ALL {
            assert!(listed.contains(theme.as_str()), "{listed} omits {theme}");
        }
    }

    /// A theme is a design, and these are the properties that make it one that
    /// can be rendered at all. Caught here rather than as a strange-looking
    /// frame six hundred scenes into a film.
    #[test]
    fn every_theme_is_a_usable_design() {
        for theme in SubtitleTheme::ALL {
            let s = theme.style();
            assert!(
                s.size > 0.02 && s.size < 0.12,
                "{theme}: type size {} is not a caption",
                s.size
            );
            assert!(s.line_spacing >= 1.0, "{theme}: lines would overlap");
            assert!(s.fill.is_visible(), "{theme}: invisible text");
            assert!(
                s.max_width > 0.4 && s.max_width <= 1.0,
                "{theme}: unusable text width"
            );
            assert!(s.max_lines >= 1, "{theme}: no room for a line");
            assert!(s.max_chars >= 20, "{theme}: cues would be single words");
            assert!(
                s.margin >= 0.0 && s.margin < 0.4,
                "{theme}: margin puts the caption off the frame"
            );
            assert!(
                (s.backdrop == Backdrop::None) != s.backdrop_fill.is_visible(),
                "{theme}: a backdrop and its colour must agree"
            );
            // Legibility is not optional. Every theme has to survive a white
            // sky and a black shadow, so plain fill with nothing behind or
            // around it is a design that will be unreadable in some scene.
            assert!(
                s.backdrop != Backdrop::None || s.outline.is_visible() || s.shadow.is_visible(),
                "{theme}: no outline, shadow or backdrop — unreadable over a bright still"
            );
        }
    }

    #[test]
    fn blank_or_timeless_text_produces_nothing() {
        assert!(cues("", 10.0, 80).is_empty());
        assert!(cues("   \n\t ", 10.0, 80).is_empty());
        assert!(cues("hello", 0.0, 80).is_empty());
        assert!(cues("hello", -1.0, 80).is_empty());
        assert!(cues("hello", f64::NAN, 80).is_empty());
    }

    #[test]
    fn a_short_line_is_one_cue_spanning_the_whole_scene() {
        let c = cues("A quiet morning on the water.", 6.0, 80);
        assert_eq!(c.len(), 1);
        assert_eq!(c[0].text, "A quiet morning on the water.");
        assert!((c[0].start - 0.0).abs() < 1e-9);
        assert!((c[0].end - 6.0).abs() < 1e-9, "{:?}", c[0]);
    }

    /// The operator's line breaks are theirs, not the screen's.
    #[test]
    fn whitespace_is_normalized_before_anything_else() {
        let c = cues("  one\n\ttwo   three\r\nfour  ", 8.0, 80);
        assert_eq!(c.len(), 1);
        assert_eq!(c[0].text, "one two three four");
    }

    /// Every word reaches the screen. This is the property that matters most:
    /// a caption that silently drops the second half of a sentence is worse
    /// than no caption at all.
    #[test]
    fn no_word_is_ever_lost() {
        let text = "The tide came in before dawn. \
                    By seven the harbour was full, and the boats \
                    that had waited all winter went out one after another \
                    into a flat grey sea that gave nothing away.";
        for seconds in [2.0, 5.0, 30.0, 600.0] {
            for budget in [20, 40, 80, 200] {
                let joined = cues(text, seconds, budget)
                    .into_iter()
                    .map(|c| c.text)
                    .collect::<Vec<_>>()
                    .join(" ");
                assert_eq!(
                    joined,
                    tidy(text),
                    "words lost at {seconds}s, budget {budget}"
                );
            }
        }
    }

    /// Cues tile the scene exactly: no gap, no overlap, ending on the measured
    /// narration duration rather than near it.
    #[test]
    fn cues_tile_the_scene_without_gap_or_overlap() {
        let text = "One. Two three four five six seven. Eight nine ten eleven twelve.";
        let c = cues(text, 12.0, 24);
        assert!(c.len() > 1, "this text should split: {c:?}");
        assert!((c[0].start).abs() < 1e-9, "the first cue starts at zero");
        for pair in c.windows(2) {
            assert!(
                (pair[0].end - pair[1].start).abs() < 1e-9,
                "gap or overlap between {:?} and {:?}",
                pair[0],
                pair[1]
            );
        }
        assert!(
            (c.last().expect("at least one cue").end - 12.0).abs() < 1e-9,
            "the last cue ends on the narration, not near it"
        );
    }

    /// Nothing flickers: a short scene gets few cues, not many tiny ones.
    #[test]
    fn a_short_scene_never_produces_a_flicker() {
        let text = "One two three four five six seven eight nine ten eleven twelve thirteen.";
        let c = cues(text, 2.0, 12);
        assert!(
            c.len() <= 2,
            "2s cannot hold more than two readable cues: {c:?}"
        );
        for cue in &c {
            assert!(
                cue.duration() >= MIN_CUE_SECONDS - 1e-9,
                "{cue:?} is a flicker"
            );
        }
    }

    /// D-116. The exact input the audit found, and the one it did not.
    ///
    /// `a_short_scene_never_produces_a_flicker` above asserts the right
    /// property and could never have caught either of these: at 2.0s `allowed`
    /// is 2, and its text splits into pieces of similar length, so neither the
    /// off-by-one nor the missing floor can fire. **A test that checks the
    /// right thing on an input that cannot exhibit the bug is not coverage.**
    #[test]
    fn a_cue_is_never_a_flicker_however_the_text_falls() {
        // One second holds one cue. This produced 0.872s and 0.128s: the tail
        // join kept a piece *and* appended the joined rest.
        let c = cues("one two three four five six seven. eight", 1.0, 8);
        assert_eq!(c.len(), 1, "one cue fits in 1.0s, not two: {c:?}");

        // So does 1.5s — floor(1.5 / 0.9) is still 1. This produced a 0.192s
        // second cue, six frames at 30fps.
        let c = cues("one two three four five six seven. eight", 1.5, 8);
        assert_eq!(c.len(), 1, "{c:?}");

        // The one the audit missed, and the more general failure: a *legal*
        // number of cues can still contain a sliver, because time is shared by
        // character count. Three cues in 3.0s, the last of them 0.042s — one
        // frame.
        let lopsided = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa bbbbbbbbbbbbbbbbbbbbbbbbbbbbbb. c";
        for seconds in [3.0, 5.0] {
            for cue in cues(lopsided, seconds, 40) {
                assert!(
                    cue.duration() >= MIN_CUE_SECONDS - 1e-9,
                    "{cue:?} is a flicker in a {seconds}s scene"
                );
            }
        }
    }

    /// The property, swept rather than sampled: **no cue is ever shorter than
    /// [`MIN_CUE_SECONDS`] unless the whole scene is** (D-116).
    ///
    /// Both defects were found by an auditor trying particular numbers. This
    /// is the shape of test that finds the next one: every combination of a
    /// duration that steps across the `floor(seconds / MIN)` boundaries and a
    /// text that falls into very unequal pieces.
    #[test]
    fn no_cue_is_shorter_than_the_minimum_unless_the_scene_is() {
        let texts = [
            "one two three four five six seven. eight",
            "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa bbbbbbbbbbbbbbbbbbbbbbbbbbbbbb. c",
            "a. b. c. d. e. f. g. h.",
            "Chu Kingdom. Haonan Province. The Floating Cloud Sect.",
            "one",
            "supercalifragilisticexpialidocious and then a few more words after it. x",
        ];
        for text in texts {
            for step in 1..=120 {
                let seconds = f64::from(step) * 0.25;
                for budget in [8usize, 24, 42] {
                    let c = cues(text, seconds, budget);
                    if c.is_empty() {
                        continue;
                    }
                    // A scene shorter than one readable cue gets one cue of
                    // the whole scene. That is the floor, not a violation.
                    if seconds < MIN_CUE_SECONDS {
                        assert_eq!(c.len(), 1, "{seconds}s / {budget} / {text:?}: {c:?}");
                        continue;
                    }
                    for cue in &c {
                        assert!(
                            cue.duration() >= MIN_CUE_SECONDS - 1e-9,
                            "{:.3}s cue in a {seconds}s scene (budget {budget}): {cue:?}",
                            cue.duration()
                        );
                    }
                    // And the cues still cover the narration exactly.
                    assert!(c[0].start.abs() < 1e-9, "{c:?}");
                    assert!(
                        (c.last().expect("one cue").end - seconds).abs() < 1e-9,
                        "{c:?}"
                    );
                }
            }
        }
    }

    /// D-095's hour-long single scene, which is the only input that reaches
    /// MAX_CUES. It must still caption every word, with a bounded number of
    /// FFmpeg inputs.
    #[test]
    fn an_absurdly_long_line_stays_within_the_input_budget() {
        let text = "word ".repeat(12_000);
        let c = cues(&text, 3_600.0, 80);
        assert!(c.len() <= MAX_CUES, "{} cues is too many inputs", c.len());
        assert!(!c.is_empty());
        let words: usize = c.iter().map(|x| x.text.split(' ').count()).sum();
        assert_eq!(words, 12_000, "every word still reaches the screen");
    }

    /// A break after a full stop reads as a thought; a break three words later
    /// reads as a fault. Cheap to prefer, so it is preferred.
    #[test]
    fn a_break_is_preferred_where_a_sentence_ends() {
        let c = cues(
            "The boat came in. The harbour was already full of them.",
            10.0,
            34,
        );
        assert!(c.len() >= 2, "{c:?}");
        assert_eq!(c[0].text, "The boat came in.");
    }

    /// A cue that ends on "and" hands the viewer half a phrase across a cut.
    /// Taken from real narration in the author's own project.
    #[test]
    fn a_cue_never_ends_on_a_dangling_function_word() {
        let text = "Those born with poor aptitude could pour twenty-four hours a day \
                    into training and still fall short of what someone else achieved \
                    in a single hour.";
        for budget in [28, 42, 62, 76, 84, 88] {
            let c = cues(text, 9.0, budget);
            assert!(c.len() > 1, "this should split: {c:?}");
            // On the narrowest, a cue may end on an adjective before it may on
            // a small word.
            let most = if budget < 42 { 2.6 } else { 1.0 };
            for (cue, cost) in c.iter().zip(costs_of_the_cuts(text, &c)) {
                assert!(cost <= most, "budget {budget}: parted after {:?}", cue.text);
            }
        }
    }

    /// Where there is nothing but small words to break between, one of them is
    /// left hanging — and no cue is empty and no word is lost.
    #[test]
    fn a_line_of_small_words_is_still_cut_and_whole() {
        let text = "It was a long day and a longer night, and the of the to the \
                    in the on the at the for the with the from the by the as the";
        for budget in [12, 16, 24, 40, 80] {
            let c = cues(text, 60.0, budget);
            for cue in &c {
                assert!(!cue.text.trim().is_empty(), "empty cue at budget {budget}");
                assert!(
                    cue.text.chars().count() <= budget + LAST_WORD_OVER,
                    "{cue:?} at {budget}"
                );
            }
            let joined = texts(&c).join(" ");
            assert_eq!(joined, tidy(text), "words lost at budget {budget}");
        }
    }

    /// One word longer than the whole budget has nowhere to break, and must
    /// still survive.
    #[test]
    fn an_unbreakable_word_survives() {
        let c = cues(
            "Llanfairpwllgwyngyllgogerychwyrndrobwllllantysiliogogogoch",
            5.0,
            10,
        );
        assert_eq!(c.len(), 1);
        assert!(c[0].text.starts_with("Llanfair"));
    }

    // ------------------------------------------------------------- D-214

    /// The author's scene 001, as measured: 3.96 s, speech from 0.24 to 3.60,
    /// a half-second breath after the first sentence and a short one inside
    /// the second.
    fn scene_001() -> Speech {
        Speech {
            onset: 0.24,
            offset: 3.60,
            pauses: vec![
                Pause {
                    start: 1.21,
                    end: 1.71,
                },
                Pause {
                    start: 2.74,
                    end: 2.82,
                },
            ],
        }
    }

    const LINE_001: &str = "Base City D Six. The infirmary of Number Five High School.";

    /// The whole feature in one scene. By share of the characters the second
    /// sentence appeared at 1.11 s — while "Six" was still being said, a tenth
    /// of a second before the voice stopped. On the pause it appears at 1.66,
    /// a twentieth of a second before the voice starts again.
    #[test]
    fn a_change_lands_on_the_pause_the_voice_makes_there() {
        let by_share = cues(LINE_001, 3.96, 88);
        assert_eq!(by_share.len(), 2, "{by_share:?}");
        assert!((by_share[1].start - 1.109).abs() < 0.005, "{by_share:?}");

        let heard = timed(LINE_001, 3.96, 88, Some(&scene_001()));
        assert_eq!(heard.cues.len(), 2);
        assert_eq!(heard.cues[0].text, "Base City D Six.");
        assert_eq!(
            heard.cues[1].text,
            "The infirmary of Number Five High School."
        );
        assert!(
            (heard.cues[1].start - (1.71 - LEAD_SECONDS)).abs() < 1e-9,
            "{:?}",
            heard.cues
        );
        assert_eq!(heard.on_pauses, 1);
        // Still a tiling of the narration, start to end.
        assert!(heard.cues[0].start.abs() < 1e-9);
        assert!((heard.cues[0].end - heard.cues[1].start).abs() < 1e-9);
        assert!((heard.cues[1].end - 3.96).abs() < 1e-9);
    }

    /// Listening changes when, never what: the words are cut the same way
    /// whether or not anybody heard the narration, so a recording re-levelled
    /// does not re-word its own caption.
    #[test]
    fn listening_moves_the_changes_and_never_the_words() {
        for budget in [22, 28, 62, 88] {
            let quiet: Vec<String> = cues(LINE_001, 3.96, budget)
                .into_iter()
                .map(|c| c.text)
                .collect();
            let heard: Vec<String> = timed(LINE_001, 3.96, budget, Some(&scene_001()))
                .cues
                .into_iter()
                .map(|c| c.text)
                .collect();
            assert_eq!(quiet, heard, "budget {budget}");
        }
    }

    /// A caption of one cue has no change to place, so it is the cue it always
    /// was — to the last bit, because it reaches a segment's cache key and a
    /// film already rendered must not render again for nothing (D-043).
    #[test]
    fn one_cue_is_timed_exactly_as_it_was_before_anybody_listened() {
        let line = "A quiet morning on the water.";
        for seconds in [0.4, 2.5, 4.3685, 6.0, 12.000_020_833] {
            let before = cues(line, seconds, 80);
            let after = timed(line, seconds, 80, Some(&scene_001())).cues;
            assert_eq!(before.len(), 1);
            assert_eq!(before, after, "{seconds}");
            assert_eq!(before[0].start.to_bits(), 0f64.to_bits());
        }
    }

    /// A narration with nothing in it to hear — a voice that never stops — is
    /// timed by share, as every scene was: nothing is found, so nothing moves.
    ///
    /// To within a twentieth of a second, not to the bit. The two paths count
    /// the space between two cues differently — by share it belongs to
    /// nobody, heard it is one more character said — and on a line of sixty
    /// characters that is a frame.
    #[test]
    fn a_narration_with_no_pause_in_it_is_timed_by_share() {
        let never_stops = Speech {
            onset: 0.0,
            offset: 3.96,
            pauses: Vec::new(),
        };
        let heard = timed(LINE_001, 3.96, 28, Some(&never_stops));
        let by_share = cues(LINE_001, 3.96, 28);
        assert_eq!(heard.on_pauses, 0);
        assert_eq!(heard.cues.len(), by_share.len());
        for (a, b) in heard.cues.iter().zip(&by_share) {
            assert!((a.start - b.start).abs() < 0.05, "{a:?} against {b:?}");
            assert_eq!(a.text, b.text);
        }
    }

    /// A scene with just enough time for its cues: each gets its
    /// [`MIN_CUE_SECONDS`] and no more, wherever the words would have the
    /// changes. Early ones wait for the cue before; late ones leave room for
    /// the cues still to come, which is the bound that goes last — taking an
    /// even share as the way out once left a cue of 0.57 s.
    #[test]
    fn a_change_pushed_by_the_floor_still_leaves_every_cue_its_time() {
        let seconds = 4.0 * MIN_CUE_SECONDS;
        let speech = Speech {
            onset: 0.0,
            offset: seconds,
            pauses: Vec::new(),
        };
        for shares in [
            [0.01, 0.02, 0.03, 1.0],
            [0.97, 0.98, 0.99, 1.0],
            [0.02, 0.97, 0.98, 1.0],
        ] {
            let (edges, _) = edges_on_pauses(&[1, 2, 3, 4], &shares, &[], seconds, &speech);
            assert_eq!((edges[0], edges[4]), (0.0, seconds));
            for cue in edges.windows(2) {
                let up = cue[1] - cue[0];
                assert!(up >= MIN_CUE_SECONDS - 1e-9, "{shares:?}: {edges:?}");
            }
        }
    }

    /// The same sweep as D-116's, with somebody listening: no cue is ever
    /// shorter than the floor, the cues tile the narration, and no word is
    /// lost — whatever the pauses are and wherever they fall.
    #[test]
    fn no_cue_is_a_flicker_wherever_the_pauses_fall() {
        let texts = [
            "one two three four five six seven. eight",
            "a. b. c. d. e. f. g. h.",
            "Chu Kingdom. Haonan Province. The Floating Cloud Sect.",
            "People fought back. Tanks, fighter jets, mortars. None of it even scratched them.",
            "A boy opens his eyes, and a big chubby face fills his whole view.",
            "supercalifragilisticexpialidocious and then a few more words after it. x",
        ];
        // A small generator, seeded, so a failure names the case that made it.
        let mut state = 0x9E37_79B9_7F4A_7C15u64;
        let mut next = move || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            #[allow(clippy::cast_precision_loss)]
            let unit = (state >> 11) as f64 / (1u64 << 53) as f64;
            unit
        };
        for text in texts {
            for step in 1..=60 {
                let seconds = f64::from(step) * 0.25;
                for budget in [8usize, 24, 42, 88] {
                    // Up to five pauses of 0.08–0.6 s, anywhere, in order.
                    let mut at = seconds * 0.05;
                    let mut pauses = Vec::new();
                    for _ in 0..5 {
                        let start = at + next() * seconds * 0.3;
                        let end = start + 0.08 + next() * 0.52;
                        if end >= seconds * 0.97 {
                            break;
                        }
                        pauses.push(Pause { start, end });
                        at = end + 0.05;
                    }
                    let speech = Speech {
                        onset: seconds * 0.04,
                        offset: seconds * 0.98,
                        pauses,
                    };
                    let heard = timed(text, seconds, budget, Some(&speech)).cues;
                    let case = format!("{seconds}s / {budget} / {text:?} / {speech:?}");
                    assert!(!heard.is_empty(), "{case}");
                    assert!(heard[0].start.abs() < 1e-9, "{case}");
                    assert!(
                        (heard.last().expect("a cue").end - seconds).abs() < 1e-9,
                        "{case}"
                    );
                    for pair in heard.windows(2) {
                        assert!((pair[0].end - pair[1].start).abs() < 1e-9, "{case}");
                    }
                    if seconds >= MIN_CUE_SECONDS {
                        for cue in &heard {
                            assert!(
                                cue.duration() >= MIN_CUE_SECONDS - 1e-9,
                                "{:.3}s cue: {cue:?} in {case}",
                                cue.duration()
                            );
                        }
                    } else {
                        assert_eq!(heard.len(), 1, "{case}");
                    }
                    let joined = heard
                        .iter()
                        .map(|c| c.text.as_str())
                        .collect::<Vec<_>>()
                        .join(" ");
                    assert_eq!(joined, tidy(text), "{case}");
                }
            }
        }
    }

    /// Changes and pauses are matched in order and a pause is used once: two
    /// changes cannot both take the one pause that lies between them.
    #[test]
    fn a_pause_is_given_to_one_change_and_the_other_stays_where_it_was() {
        let only = [Pause {
            start: 2.0,
            end: 2.3,
        }];
        let matched = match_pauses(&[1.9, 2.4], &only, 0.35);
        assert_eq!(matched.iter().flatten().count(), 1, "{matched:?}");
        // Nearer to the first, so the first has it.
        assert_eq!(matched, vec![Some(0), None]);
    }

    /// A long pause is the end of a sentence and is worth reaching for; a
    /// short one the same distance away may be anything, and is left alone.
    #[test]
    fn a_long_pause_is_reached_for_from_further_than_a_short_one() {
        let long = [Pause {
            start: 2.5,
            end: 3.0,
        }];
        let short = [Pause {
            start: 2.7,
            end: 2.8,
        }];
        // Both middles are 0.55 s from where the characters put the change.
        assert_eq!(match_pauses(&[2.2], &long, 0.35), vec![Some(0)]);
        assert_eq!(match_pauses(&[2.2], &short, 0.35), vec![None]);
        // And nothing at all is not a reason to move.
        assert_eq!(match_pauses(&[2.2], &[], 0.35), vec![None]);
    }

    /// The author's scene 212, as measured, and the failure it showed: six
    /// pauses in eight seconds, and *"Moms, man."* said slowly. By distance
    /// from where the characters put it, the change to that sentence took the
    /// pause **after** it — 4.75 s, when the voice service's own boundary for
    /// the sentence is 3.31 s. The full stop before it is the second full
    /// stop, and the second long pause is the one it was read with.
    #[test]
    fn a_change_takes_the_pause_its_own_full_stop_was_read_with() {
        let speech = Speech {
            onset: 0.25,
            offset: 7.68,
            pauses: [
                (1.02, 1.59),
                (2.91, 3.46),
                (3.85, 4.00),
                (4.31, 4.80),
                (5.49, 5.70),
                (6.34, 6.64),
            ]
            .into_iter()
            .map(|(start, end)| Pause { start, end })
            .collect(),
        };
        let text = "Such a small note. But it hits Kai right in the chest. Moms, man. \
                    He smiles, sits down, and enjoys every bite.";
        let heard = timed(text, 8.09, 88, Some(&speech));
        let at: Vec<(f64, &str)> = heard
            .cues
            .iter()
            .map(|cue| (cue.start, cue.text.as_str()))
            .collect();
        assert_eq!(at.len(), 3, "{at:?}");
        assert!((at[1].0 - 1.54).abs() < 1e-9, "{at:?}");
        assert!(at[2].1.starts_with("Moms, man."), "{at:?}");
        assert!(
            (at[2].0 - 3.41).abs() < 1e-9,
            "the third cue starts at {:.2}: {at:?}",
            at[2].0
        );
        assert_eq!(heard.on_pauses, 2);
    }

    /// The author's scene 279, as measured. A numeral is far longer aloud
    /// than on the page, and counted as written both of these changes took
    /// the pause *after* their own: 3.11 s and 5.49 s, against the voice
    /// service's 2.24 s and 4.59 s.
    #[test]
    fn a_number_is_counted_as_long_as_it_takes_to_say() {
        let speech = Speech {
            onset: 0.26,
            offset: 6.51,
            pauses: [
                (0.80, 0.89),
                (1.82, 2.39),
                (2.74, 3.16),
                (4.13, 4.74),
                (5.16, 5.54),
            ]
            .into_iter()
            .map(|(start, end)| Pause { start, end })
            .collect(),
        };
        let text = "He opens his panel one more time. Strength, 128. Spirit, 128.";
        let heard = timed(text, 6.99, 88, Some(&speech));
        let at: Vec<(f64, &str)> = heard
            .cues
            .iter()
            .map(|cue| (cue.start, cue.text.as_str()))
            .collect();
        assert_eq!(at.len(), 3, "{at:?}");
        assert!((at[1].0 - 2.34).abs() < 1e-9, "{at:?}");
        assert!((at[2].0 - 4.69).abs() < 1e-9, "{at:?}");
    }

    /// A mark may go unpaused and a pause unmarked, and neither shifts the
    /// rest: a voice that runs through a comma still has its full stops where
    /// they are.
    #[test]
    fn marks_and_pauses_are_lined_up_in_order() {
        let script =
            Script::new("One two, three four. Five six seven, eight nine. Ten eleven twelve.");
        let marks = marks_of(&script, &said_by(&script));
        let kinds: Vec<bool> = marks.iter().map(|mark| mark.sentence).collect();
        assert_eq!(kinds, vec![false, true, false, true]);

        let pause = |start: f64, end: f64| Pause { start, end };
        // Ten seconds of speech at an even pace, with a breath after each
        // full stop and none at either comma.
        let speech = |pauses: Vec<Pause>| Speech {
            onset: 0.0,
            offset: 10.0,
            pauses,
        };
        let stops_only = speech(vec![pause(2.9, 3.4), pause(7.0, 7.5)]);
        assert_eq!(
            pauses_of_marks(&marks, &stops_only.pauses, &stops_only, 0.35),
            vec![None, Some(0), None, Some(1)]
        );
        // A stray breath in the first sentence, before any mark is due, is
        // nobody's — and the two full stops still have their own.
        let with_a_breath = speech(vec![pause(0.5, 0.6), pause(2.9, 3.4), pause(7.0, 7.5)]);
        let of = pauses_of_marks(&marks, &with_a_breath.pauses, &with_a_breath, 0.35);
        assert_eq!(of[1], Some(1), "{of:?}");
        assert_eq!(of[3], Some(2), "{of:?}");
        // Nothing to line up against is no answer, for every mark.
        assert_eq!(
            pauses_of_marks(&marks, &[], &speech(Vec::new()), 0.35),
            vec![None; 4]
        );
    }

    /// A change in the middle of a phrase is placed between the two marks
    /// either side of it that were heard — not by its share of the whole
    /// line. Here the first sentence is said slowly and the second quickly,
    /// so the whole line's pace is wrong for both: by its share of the line
    /// the second sentence would be cut at 2.95 s, and three eighths of the
    /// way through its own two and a half seconds is 3.47 s.
    #[test]
    fn a_change_in_mid_phrase_is_placed_between_the_marks_either_side_of_it() {
        // Two seconds for seventeen characters, a breath, then two and a half
        // seconds for forty-eight.
        let speech = Speech {
            onset: 0.0,
            offset: 5.0,
            pauses: vec![Pause {
                start: 2.0,
                end: 2.5,
            }],
        };
        let text = "The boat came in. Nobody on the quay had seen it since the winter.";
        let heard = timed(text, 5.0, 28, Some(&speech));
        let at: Vec<(f64, &str)> = heard
            .cues
            .iter()
            .map(|cue| (cue.start, cue.text.as_str()))
            .collect();
        assert_eq!(
            at.iter().map(|(_, text)| *text).collect::<Vec<_>>(),
            vec![
                "The boat came in.",
                "Nobody on the quay",
                "had seen it since the winter."
            ]
        );
        // The second sentence starts on its pause…
        assert!((at[1].0 - 2.45).abs() < 1e-9, "{at:?}");
        // …and is cut where its own pace puts the word, not the line's.
        assert!(
            (at[2].0 - 3.47).abs() < 0.02,
            "the mid-phrase change is at {:.2}: {at:?}",
            at[2].0
        );
        let by_the_line = speech.when_spoken(36.0 / 66.0);
        assert!((by_the_line - 2.95).abs() < 0.01, "{by_the_line}");
    }

    /// A sentence at a time, and a long one at its comma. The cut this
    /// replaced gave *"A boy opens his eyes, and"* — one word past the comma
    /// the speaker had just paused on.
    #[test]
    fn a_sentence_too_long_for_a_cue_is_cut_at_its_comma() {
        let texts = |text: &str, budget: usize| -> Vec<String> {
            cues(text, 60.0, budget)
                .into_iter()
                .map(|c| c.text)
                .collect()
        };
        assert_eq!(
            texts(
                "A boy opens his eyes, and a big chubby face fills his whole view.",
                28
            ),
            vec![
                "A boy opens his eyes,",
                "and a big chubby face",
                "fills his whole view."
            ]
        );

        // **The case that tells a comma from a coincidence.** In the line
        // above the comma happens to sit where an even cut would fall anyway,
        // so it passes with the preference switched off — found by doing
        // exactly that. Here the even cut is before "and", a fifth of the way
        // past the comma, and only the preference picks the comma.
        let uneven = "When he wakes, the room is quiet and the light is already fading.";
        assert_eq!(uneven.chars().count(), 65);
        assert_eq!(
            texts(uneven, 52),
            vec![
                "When he wakes,",
                "the room is quiet and the light is already fading."
            ]
        );

        // And a comma is not worth a stub: two letters and a comma are not a
        // cue, so this one is cut evenly instead.
        let stub = "No, the room is quiet and the light is already fading out over there.";
        assert_eq!(stub.chars().count(), 69);
        let cut = texts(stub, 62);
        assert_eq!(cut.len(), 2, "{cut:?}");
        assert_ne!(cut[0], "No,", "{cut:?}");
        assert!(cut[0].chars().count() >= 20, "{cut:?}");
    }

    /// The fewest pieces that fit, evenly — not halved and halved again. A
    /// sixty-character sentence against a budget of twenty-eight is three
    /// cues of twenty, where halving makes four of fifteen.
    #[test]
    fn a_sentence_with_no_comma_is_cut_into_the_fewest_even_pieces() {
        let sentence = "one two three four five six seven eight nine ten eleven twelve";
        assert_eq!(sentence.chars().count(), 62);
        let c = cues(sentence, 60.0, 28);
        assert_eq!(c.len(), 3, "{c:?}");
        for cue in &c {
            let length = cue.text.chars().count();
            assert!((17..=24).contains(&length), "{length}: {c:?}");
        }
    }

    /// Measured on the author's scene 016: joining a short piece *forwards*
    /// put the last word of one sentence on screen with the first four of the
    /// next — *"mortars. None of it even"*. And a sentence two characters over
    /// the budget is a cue, not a cue and a stub of two words (D-248).
    #[test]
    fn a_fragment_joins_its_own_sentence_not_the_next_one() {
        let c = cues(
            "People fought back. Tanks, fighter jets, mortars. None of it even scratched them.",
            4.92,
            28,
        );
        assert_eq!(
            texts(&c),
            [
                "People fought back.",
                "Tanks, fighter jets, mortars.",
                "None of it even scratched them."
            ]
        );
    }

    /// A title, an initial and a trailing-off are not the end of a sentence,
    /// so none of them is where a cue changes.
    #[test]
    fn a_title_an_initial_and_a_trailing_off_end_nothing() {
        let c = cues(
            "Mr. Kai met Dr. Lee at 3.5 km. Then J. K. left... and came back.",
            12.0,
            88,
        );
        let texts: Vec<&str> = c.iter().map(|c| c.text.as_str()).collect();
        assert_eq!(
            texts,
            vec![
                "Mr. Kai met Dr. Lee at 3.5 km.",
                "Then J. K. left... and came back."
            ]
        );
        // A trailing-off that *is* followed by a new sentence does end one.
        let c = cues("He waited... Nothing came of it at all.", 12.0, 88);
        assert_eq!(c.len(), 2, "{c:?}");
    }

    /// D-236: Hindi has no capitals, and hangs its small words on the word
    /// before. Both used to put a subtitle change where no reader pauses.
    #[test]
    fn a_hindi_cue_holds_its_trailing_off_and_its_small_words() {
        let said = |text: &str, seconds: f64, budget: usize| -> Vec<String> {
            cues(text, seconds, budget)
                .into_iter()
                .map(|c| c.text)
                .collect()
        };
        assert_eq!(
            said("तुम... तुम कौन हो? मैं यहाँ पहली बार आया हूँ।", 6.0, 42),
            ["तुम... तुम कौन हो?", "मैं यहाँ पहली बार आया हूँ।"]
        );
        let doubt = "मुझे लगा कि शायद... शायद तुम कभी वापस नहीं आओगे।";
        assert_eq!(said(doubt, 5.0, 60), [doubt]);
        // A quotation that trails off is over, and the next sentence is new.
        assert_eq!(
            said("\"शायद कल...\" उसने धीरे से जवाब दिया।", 5.0, 42),
            ["\"शायद कल...\"", "उसने धीरे से जवाब दिया।"]
        );
        // Names, numbers and pronouns stay with what they wait for (D-248).
        for cues in [
            [
                "डॉ. वर्मा ने पुरानी अलमारी खोली",
                "और उसके भीतर से तीन सौ साल पुराना नक्शा निकाला।",
            ],
            [
                "घोड़े की टापों की आवाज़ सुनकर",
                "सारे पहरेदार अपनी अपनी जगह पर खड़े हो गए।",
            ],
            [
                "अगर तुम कल सुबह तक वापस नहीं आए",
                "तो मैं खुद तुम्हें ढूँढने जंगल में आऊँगी।",
            ],
            ["लगभग आधे घंटे बाद", "उन्हें पुराने पुल के नीचे एक टूटी नाव मिली।"],
        ] {
            assert_eq!(said(&cues.join(" "), 7.0, 44), cues);
        }
        let long = "उस पुराने मकान की ऊपरी मंज़िल की खिड़की से आती हुई पीली रोशनी में उसके \
                    बचपन के सबसे अच्छे दोस्त का चेहरा बहुत देर तक दिखाई देता रहा";
        for budget in [24, 32, 42, 60] {
            for cue in said(long, 14.0, budget) {
                let first = cue.split(' ').next().unwrap();
                assert!(!hindi::leans(first), "budget {budget}: opens on {first}");
            }
        }
        // And the same in the word-by-word styles.
        let look = SubtitleTheme::Cinematic.highlight().unwrap();
        for cue in by_the_word(long, 14.0, &look, None, None).cues {
            let first = cue.text.split(' ').next().unwrap();
            assert!(!hindi::leans(first), "{:?} opens on {first}", cue.text);
        }
    }

    /// A subtitle file, to the byte: a counter, a window with SubRip's comma,
    /// the words, a blank line, and CRLF throughout.
    #[test]
    fn a_subtitle_file_is_subrip_to_the_byte() {
        let lines = [
            Line {
                start: 0.0,
                end: 1.66,
                text: "Base City D Six.".to_owned(),
            },
            Line {
                start: 1.66,
                end: 3_723.5,
                text: "The infirmary of Number Five High School.".to_owned(),
            },
        ];
        assert_eq!(
            srt(&lines),
            "1\r\n00:00:00,000 --> 00:00:01,660\r\nBase City D Six.\r\n\r\n\
             2\r\n00:00:01,660 --> 01:02:03,500\r\n\
             The infirmary of Number Five High School.\r\n\r\n"
        );
        assert_eq!(srt(&[]), "");
    }

    /// A line that would show for no time is left out, and the counter does
    /// not skip: `2` follows `1` whatever was dropped between them.
    #[test]
    fn a_line_with_no_time_or_no_words_is_left_out_of_the_file() {
        let line = |start: f64, end: f64, text: &str| Line {
            start,
            end,
            text: text.to_owned(),
        };
        let file = srt(&[
            line(0.0, 1.0, "One."),
            line(1.0, 1.000_4, "Gone in under a millisecond."),
            line(1.0, 2.0, "   "),
            line(2.0, 1.5, "Backwards."),
            line(f64::NAN, 3.0, "Starts nowhere."),
            line(2.0, f64::INFINITY, "Never ends."),
            line(2.0, 3.0, "Two."),
        ]);
        assert_eq!(
            file,
            "1\r\n00:00:00,000 --> 00:00:01,000\r\nOne.\r\n\r\n\
             2\r\n00:00:02,000 --> 00:00:03,000\r\nTwo.\r\n\r\n"
        );
    }

    /// The cache key must move when the look moves and stand still otherwise
    /// (D-043).
    #[test]
    fn the_key_fields_follow_everything_that_changes_the_pixels() {
        let base = SubtitleSpec {
            theme: SubtitleTheme::Classic,
            placement: Placement::Bottom,
            lift: 0.0,
            cues: cues("The tide came in before dawn.", 6.0, 80),
        };
        let same = SubtitleSpec {
            cues: cues("The tide came in before dawn.", 6.0, 80),
            ..base.clone()
        };
        assert_eq!(base.key_fields(frame()), same.key_fields(frame()));

        for changed in [
            SubtitleSpec {
                theme: SubtitleTheme::Punch,
                ..base.clone()
            },
            SubtitleSpec {
                placement: Placement::Top,
                ..base.clone()
            },
            SubtitleSpec {
                lift: 0.012,
                ..base.clone()
            },
            SubtitleSpec {
                cues: cues("The tide came in before noon.", 6.0, 80),
                ..base.clone()
            },
            SubtitleSpec {
                cues: cues("The tide came in before dawn.", 7.0, 80),
                ..base.clone()
            },
        ] {
            assert_ne!(
                base.key_fields(frame()),
                changed.key_fields(frame()),
                "a change that moves the pixels must move the key"
            );
        }
    }

    #[test]
    fn an_empty_spec_knows_it_draws_nothing() {
        let spec = SubtitleSpec {
            theme: SubtitleTheme::Classic,
            placement: Placement::Bottom,
            lift: 0.0,
            cues: Vec::new(),
        };
        assert!(spec.is_empty());
    }

    #[test]
    fn a_placement_round_trips_and_refuses_nonsense() {
        for placement in Placement::ALL {
            assert_eq!(Placement::parse(placement.as_str()), Some(placement));
        }
        assert_eq!(Placement::parse("middle"), None);
    }

    #[test]
    fn a_colour_prints_as_the_hex_a_key_can_hash() {
        assert_eq!(Rgba::new(255, 214, 10, 255).to_string(), "#ffd60aff");
        assert!(!Rgba::NONE.is_visible());
    }

    // --- word-timed captions (D-220) ------------------------------------------

    /// D-248. A look's type is its own on a wide frame. On one too narrow for
    /// it, a line still has room for a few words — `karaoke`'s had room for
    /// seven letters — and that is one size for every cue, not each its own.
    #[test]
    fn a_narrow_frame_leaves_a_line_room_for_words() {
        for theme in SubtitleTheme::ALL {
            let (style, look) = (theme.style(), theme.highlight());
            for aspect in [
                Aspect::Landscape16x9,
                Aspect::Square1x1,
                Aspect::Portrait9x16,
            ] {
                let output = OutputSpec::new(aspect, 1080, 30).unwrap();
                let own = style.size * f64::from(output.height());
                let set = theme.on_frame(output);
                let widest = style.max_width * f64::from(output.width());
                assert!(set.size <= own && set.line <= widest, "{theme} {aspect}");
                if aspect != Aspect::Portrait9x16 {
                    assert!((set.size - own).abs() < 1e-9, "{theme} {aspect}");
                }
                match look {
                    None => assert_eq!((set.size, set.line), (own, widest), "{theme} {aspect}"),
                    Some(look) => {
                        let ems = set.line / set.size;
                        // Room for a few words — or for the one there is, in
                        // the look that has one at a time (D-258).
                        let least = match look.words {
                            1 => 5.5,
                            _ if look.is_phrase() => 14.0,
                            _ => 9.0,
                        };
                        assert!(ems >= least - 1e-9, "{theme} {aspect}: {ems}");
                        // Not so small as to be hard to read on a phone.
                        assert!(set.size >= 0.03 * f64::from(output.height()), "{theme}");
                    }
                }
            }
        }
    }

    /// D-245. Every theme whose words differ as they are said must say so, or
    /// a cue is drawn once and never lights.
    #[test]
    fn a_look_with_words_to_come_lights_them() {
        let look = SubtitleTheme::Lyric.highlight().unwrap();
        assert!(look.lights(SubtitleTheme::Lyric.style().fill));
    }

    fn karaoke() -> Highlight {
        SubtitleTheme::Karaoke
            .highlight()
            .expect("karaoke lights its words")
    }

    /// A few words at a time, and each time words that go together (D-248).
    /// Beside each, where the cut before this one parted it.
    #[test]
    fn a_few_words_at_a_time_are_words_that_go_together() {
        for (text, shown) in [
            // … the goats three | times a day, …
            (
                "She fed the goats three times a day, and nobody ever thanked her for it.",
                "She fed the goats | three times a day, | and nobody ever thanked | her for it.",
            ),
            // … the last | lantern in | the harbour burning | …
            (
                "Captain Orrin Vale kept the last lantern in the harbour burning all night.",
                "Captain Orrin Vale | kept the last lantern | in the harbour | burning all night.",
            ),
            // … seen | it before, | once, in | a house | …
            (
                "He had seen it before, once, in a house at the end of the lane.",
                "He had seen it | before, once, | in a house | at the end | of the lane.",
            ),
            // … on the wall | struck eleven—and then | …
            (
                "Nobody moved. The clock on the wall struck eleven—and then it stopped.",
                "Nobody moved. | The clock | on the wall | struck eleven— | and then it stopped.",
            ),
        ] {
            let cut = by_the_word(text, 5.0, &karaoke(), None, None);
            assert_eq!(texts(&cut.cues).join(" | "), shown);
        }
    }

    /// The cues tile the speaking: each from its first word to the next one's
    /// first, and the last a moment past its last word.
    #[test]
    fn heard_words_make_cues_that_tile_the_speaking() {
        let text = "He dozed off for a second. And now he's here?";
        // What base.en heard in Atlas reading it (D-220).
        let starts = [0.0, 0.08, 0.48, 0.64, 0.88, 0.96, 1.76, 1.84, 2.10, 2.44];
        let heard: Vec<SpokenWord> = text
            .split(' ')
            .zip(starts.iter().zip(starts.iter().skip(1).chain([&2.90])))
            .map(|(word, (start, end))| SpokenWord {
                text: word.to_owned(),
                start: *start,
                end: *end,
            })
            .collect();
        let timed = by_the_word(text, 3.5, &karaoke(), Some(&heard), None);
        let windows: Vec<(f64, f64, &str)> = timed
            .cues
            .iter()
            .map(|c| (c.start, c.end, c.text.as_str()))
            .collect();
        assert_eq!(
            windows,
            [
                (0.0, 0.64, "He dozed off"),
                (0.64, 1.76, "for a second."),
                (1.76, 2.90 + LAST_WORD_HOLD, "And now he's here?"),
            ]
        );
        assert_eq!(timed.on_pauses, 10, "every word was heard");
        assert_eq!(timed.cues[1].words[2].start, 0.96);
        // Never past the narration.
        let short = by_the_word(text, 2.5, &karaoke(), Some(&heard), None);
        assert_eq!(short.cues.last().unwrap().end, 2.5);
    }

    /// Times a recognizer got backwards, or that run past the narration, are
    /// put in order rather than trusted; a count that does not match the words
    /// is not used at all.
    #[test]
    fn bad_word_times_are_mended_or_ignored() {
        let text = "one two three four";
        let word = |text: &str, start: f64| SpokenWord {
            text: text.to_owned(),
            start,
            end: start + 0.2,
        };
        let crossed = [
            word("one", 0.5),
            word("two", 0.3),
            word("three", f64::NAN),
            word("four", 9.0),
        ];
        let timed = by_the_word(text, 2.0, &karaoke(), Some(&crossed), None);
        let starts: Vec<f64> = timed
            .cues
            .iter()
            .flat_map(|c| c.words.iter().map(|w| w.start))
            .collect();
        assert_eq!(starts, [0.5, 0.5, 0.5, 2.0]);
        let short = [word("one", 0.5)];
        let estimated = by_the_word(text, 2.0, &karaoke(), Some(&short), None);
        assert_eq!(estimated.on_pauses, 0, "nothing was heard");
        assert_eq!(
            estimated.cues[0].words[0].start, 0.0,
            "by share, from the start"
        );
    }

    /// Without a recognizer the words are placed between the pauses: the first
    /// word of a second sentence starts when the voice resumes after the
    /// breath, and the word before it ends when the voice stopped.
    #[test]
    fn estimated_words_meet_the_pause_the_voice_made() {
        let (times, on_pauses) = estimate_words(&Script::new(LINE_001), 3.96, Some(&scene_001()));
        assert_eq!(on_pauses, 1);
        assert_eq!(times[0].0, 0.24, "the first word starts with the voice");
        assert!(
            (times[3].1 - 1.21).abs() < 1e-9,
            "\"Six.\" ends as the voice stops: {:?}",
            times[3]
        );
        assert!(
            (times[4].0 - 1.71).abs() < 1e-9,
            "\"The\" starts as it resumes: {:?}",
            times[4]
        );
        assert!((times.last().unwrap().1 - 3.60).abs() < 1e-9);
        assert!(times.windows(2).all(|w| w[0].0 <= w[1].0), "{times:?}");
    }

    #[test]
    fn a_cue_pops_in_from_smaller_with_a_slight_overshoot() {
        let pop = karaoke();
        assert!((pop.pop(0.0) - 0.78).abs() < 1e-9);
        let frames: Vec<f64> = (0..5)
            .map(|frame| pop.pop(f64::from(frame) / 30.0))
            .collect();
        // Recap Forge's own `0.78 + 0.22 * ease("out_back", age / 0.12)` at
        // 30 fps, run in its own environment: 0.78, 0.9714, 1.0218, 1.0076, 1.
        for (got, want) in frames.iter().zip([0.78, 0.9714, 1.0218, 1.0076, 1.0]) {
            assert!((got - want).abs() < 0.001, "{frames:?}");
        }
        assert_eq!(pop.pop(0.5), 1.0);
        assert_eq!(pop.pop(f64::NAN), 1.0);
    }

    /// D-258. A pop nobody sees is no pop: the looks before these went from 115%
    /// to 100% in four frames, and were reported as having none. The six come
    /// from well off their size or from under their place, end at rest, and go
    /// without springing.
    #[test]
    fn the_looks_that_pop_out_are_seen_to_come_and_to_go() {
        let looks: Vec<SubtitleTheme> = (SubtitleTheme::ALL.into_iter())
            .filter(|theme| theme.pops_out())
            .collect();
        assert_eq!(
            looks,
            [
                SubtitleTheme::Float,
                SubtitleTheme::Bounce,
                SubtitleTheme::WordPop,
                SubtitleTheme::Comic,
                SubtitleTheme::Bubble,
                SubtitleTheme::Slam,
            ]
        );
        for theme in looks {
            let look = theme.highlight().unwrap();
            let leaves = look.leaves.unwrap();
            // The middle of the first frame at 30 a second.
            let first = look.arriving(1.0 / 60.0);
            assert!(first.solid > 0.0 && first.solid < 0.5, "{theme}: {first:?}");
            assert!(
                (first.scale - 1.0).abs() > 0.35 || first.below > 0.35,
                "{theme} is there at once: {first:?}"
            );
            assert_eq!(look.arriving(look.pop_seconds), Pose::AT_REST, "{theme}");

            let going: Vec<Pose> = (0..=20)
                .map(|at| look.leaving(leaves.seconds * f64::from(20 - at) / 20.0, 10.0))
                .collect();
            assert_eq!(going[0], Pose::AT_REST, "{theme} goes before its time");
            assert!(going[20].solid < 1e-9, "{theme} is still there");
            assert!(
                (going.windows(2)).all(|w| w[1].solid < w[0].solid && w[1].scale <= w[0].scale),
                "{theme} springs on its way out: {going:?}"
            );
            assert!(
                leaves.seconds < look.pop_seconds,
                "{theme} takes longer to go than to come"
            );
        }
        // The rest are there until the next one is.
        let still = karaoke();
        assert_eq!(still.leaving(0.0, 10.0), Pose::AT_REST);
    }

    /// D-258. How far past its size a pop springs, at the frames of a film: far
    /// enough to be seen, and not so far that a line leaves the frame.
    #[test]
    fn a_spring_goes_past_its_size_and_settles() {
        for (theme, least, most) in [
            (SubtitleTheme::Bounce, 1.05, 1.12),
            (SubtitleTheme::WordPop, 1.06, 1.14),
            (SubtitleTheme::Comic, 1.07, 1.16),
            (SubtitleTheme::Bubble, 1.05, 1.12),
        ] {
            let look = theme.highlight().unwrap();
            let sizes: Vec<f64> = (0..12)
                .map(|frame| look.arriving((f64::from(frame) + 0.5) / 30.0).scale)
                .collect();
            let largest = sizes.iter().copied().fold(0.0, f64::max);
            assert!((least..most).contains(&largest), "{theme}: {sizes:?}");
            assert_eq!(sizes[11], 1.0, "{theme}");
        }
    }

    /// D-258. The way out is taken from the time a caption is up, so a last word
    /// that is up for an instant keeps two thirds of it.
    #[test]
    fn a_caption_does_not_leave_before_its_last_word_is_read() {
        let look = SubtitleTheme::Bounce.highlight().unwrap();
        assert_eq!(look.leaving(0.051, 0.15), Pose::AT_REST);
        assert!(look.leaving(0.049, 0.15).solid < 1.0);
        assert!(look.leaving(0.119, 5.0).solid < 1.0);
        for nothing in [look.leaving(0.0, 0.0), look.leaving(f64::NAN, f64::NAN)] {
            assert_eq!(nothing, Pose::AT_REST);
        }
    }

    /// D-258. The word being said hops off the line and is back on it.
    #[test]
    fn a_hop_goes_up_and_comes_back() {
        let look = SubtitleTheme::Bounce.highlight().unwrap();
        assert!((look.hopping(0.1).below + look.hop).abs() < 1e-9);
        for age in [0.0, 0.2, 9.0] {
            assert!(look.hopping(age).below.abs() < 1e-9, "{age}");
        }
        assert_eq!(karaoke().hopping(0.1).below.abs(), 0.0);
    }

    #[test]
    fn drawn_words_are_capitals_without_closing_marks_and_one_for_one() {
        let drawn = |text: &str| -> Vec<String> {
            let cue = Cue {
                text: text.to_owned(),
                start: 0.0,
                end: 1.0,
                words: Vec::new(),
                breaks: Vec::new(),
                aloud: false,
            };
            drawn_words(&cue, &karaoke())
                .into_iter()
                .map(|word| word.text)
                .collect()
        };
        assert_eq!(
            drawn("\u{201c}Run, he said.\u{201d}"),
            ["RUN,", "HE", "SAID"]
        );
        assert_eq!(drawn("\" ..."), ["\"", "..."]);
    }

    /// A look that leaves quotation marks out showed *"there?Only"* where two
    /// sentences were typed with no space between them.
    #[test]
    fn two_sentences_typed_together_are_shown_apart() {
        let text = "\"Is anyone there?\"\"Only me.\"";
        let apart = "\"Is anyone there?\" \"Only me.\"";
        let heard =
            [(0.1, 0.2), (0.3, 0.7), (0.8, 1.6), (1.7, 1.9)].map(|(start, end)| SpokenWord {
                text: String::new(),
                start,
                end,
            });
        for theme in SubtitleTheme::ALL {
            let cues = match theme.highlight() {
                Some(look) => {
                    let timed = by_the_word(text, 2.2, &look, Some(&heard), None);
                    assert_eq!(timed.on_pauses, 4, "{theme}: every word was heard");
                    let drawn = timed.cues.iter().flat_map(|cue| drawn_words(cue, &look));
                    let held: Vec<DrawnWord> =
                        drawn.filter(|word| word.after == After::Dash).collect();
                    assert!(held.is_empty(), "{theme}: {held:?}");
                    timed.cues
                }
                None => cues(text, 2.2, 80),
            };
            assert_eq!(texts(&cues).join(" "), apart, "{theme}");
        }
    }

    /// Word times reach the key only through a cue that has them, so every
    /// other theme's key — and every segment already rendered — is unchanged.
    #[test]
    fn word_times_are_in_the_key_of_a_word_timed_cue_only() {
        let plain = SubtitleSpec {
            theme: SubtitleTheme::Classic,
            placement: Placement::Bottom,
            lift: 0.0,
            cues: cues("The tide came in.", 3.0, 80),
        };
        assert_eq!(
            plain.key_fields(frame()).last().map(String::as_str),
            Some("0.000>3.000:The tide came in.")
        );
        let timed = by_the_word("The tide came in.", 3.0, &karaoke(), None, None);
        let spec = SubtitleSpec {
            theme: SubtitleTheme::Karaoke,
            placement: Placement::Bottom,
            lift: 0.0,
            cues: timed.cues.clone(),
        };
        let words = spec.key_fields(frame()).pop().expect("a cue");
        assert!(words.contains("|w,0.000,"), "{words}");
        let mut later = timed.cues;
        later[0].words[1].start += 0.01;
        let moved = SubtitleSpec {
            cues: later,
            ..spec.clone()
        };
        assert_ne!(spec.key_fields(frame()), moved.key_fields(frame()));
    }

    /// D-259. A line of the dialogue look is somebody speaking or it is the
    /// telling, and never both; it is short, it is up long enough to see whose it
    /// is, and there is no gap between one and the next.
    #[test]
    fn a_line_of_dialogue_is_one_voice() {
        let look = SubtitleTheme::Dialogue
            .highlight()
            .expect("a look by the word");
        for (text, seconds, wanted) in [
            (
                "\"Is the harbour full?\" she asked. By seven, every boat was in.",
                4.2,
                vec![
                    ("\"Is the harbour full?\"", true),
                    ("she asked.", false),
                    ("By seven, every boat was in.", false),
                ],
            ),
            (
                "He said, \"No.\" The dogs lay down again by the stove.",
                3.6,
                vec![
                    ("He said,", false),
                    ("\"No.\"", true),
                    ("The dogs lay down again", false),
                    ("by the stove.", false),
                ],
            ),
            (
                "They called it \"the long night\" for years.",
                3.0,
                vec![
                    ("They called it", false),
                    ("\"the long night\" for years.", false),
                ],
            ),
        ] {
            let cues = by_the_word(text, seconds, &look, None, None).cues;
            let said: Vec<(&str, bool)> = cues
                .iter()
                .map(|cue| (cue.text.as_str(), cue.aloud))
                .collect();
            assert_eq!(said, wanted);
            for two in cues.windows(2) {
                assert!((two[1].start - two[0].end).abs() < 1e-9, "no gap: {cues:?}");
            }
            for cue in &cues {
                assert!(cue.duration() > LEAST_BETWEEN_VOICES - 1e-9, "{cue:?}");
                assert!(cue.text.chars().count() <= look.chars + LAST_WORD_OVER);
            }
        }
    }

    /// D-259. Somebody who began to speak in the scene before is still speaking,
    /// up to their closing mark; and no other look is any different for it.
    #[test]
    fn a_speech_goes_on_where_the_scene_before_left_it() {
        let text = "They had sold the boat.\" She folded the letter.";
        // A scene in the middle of a speech has no mark in it at all.
        let look = SubtitleTheme::Dialogue
            .highlight()
            .expect("a look by the word");
        for inside in [true, false] {
            let line = "We have taken a house by the mill.";
            let ruler = Typewriter(1000.0);
            let cues = word_timed(line, inside, 3.0, &look, &ruler, None, None).cues;
            assert!(!cues.is_empty() && cues.iter().all(|cue| cue.aloud == inside));
        }
        let cut = |theme: SubtitleTheme, inside| {
            let look = theme.highlight().expect("a look by the word");
            let ruler = Typewriter(1000.0);
            word_timed(text, inside, 3.6, &look, &ruler, None, None).cues
        };
        let whose = |cues: &[Cue]| cues.iter().map(|cue| cue.aloud).collect::<Vec<_>>();
        assert_eq!(whose(&cut(SubtitleTheme::Dialogue, true)), [true, false]);
        for theme in SubtitleTheme::ALL {
            let Some(look) = theme.highlight() else {
                continue;
            };
            assert_eq!(look.aloud.is_some(), theme == SubtitleTheme::Dialogue);
            if theme != SubtitleTheme::Dialogue {
                assert_eq!(cut(theme, true), cut(theme, false), "{theme:?}");
                assert!(whose(&cut(theme, true)).iter().all(|aloud| !aloud));
            }
        }
    }

    /// D-259. A line stops without a mark that says so, keeps the ones inside it,
    /// and asks and shouts as it was written.
    #[test]
    fn a_line_of_dialogue_is_drawn_in_capitals_without_its_last_stop() {
        let look = SubtitleTheme::Dialogue
            .highlight()
            .expect("a look by the word");
        for (text, wanted) in [
            ("By seven, it was in.", "BY SEVEN, IT WAS IN"),
            ("\"Is it full?\"", "IS IT FULL?"),
            ("He looked at Mr.", "HE LOOKED AT MR."),
            ("She waited...", "SHE WAITED"),
            ("Nobody came\u{2014}", "NOBODY CAME"),
            ("...", "..."),
        ] {
            let cue = Cue {
                text: text.to_owned(),
                start: 0.0,
                end: 1.0,
                words: Vec::new(),
                breaks: Vec::new(),
                aloud: false,
            };
            let words = drawn_words(&cue, &look);
            let line: Vec<&str> = words.iter().map(|word| word.text.as_str()).collect();
            assert_eq!(line.join(" "), wanted);
        }
    }
}
