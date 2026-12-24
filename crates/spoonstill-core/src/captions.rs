//! Subtitles: what to show, when, and in what style (D-106). Pure. No I/O.
//!
//! This module owns three separable things, and keeping them separate is the
//! point:
//!
//! - **[`SubtitleTheme`]** — the twenty looks an operator can choose between,
//!   each resolving to a [`ThemeStyle`] of plain numbers and colours. Every
//!   length is a *fraction* of the output frame, never a pixel, so one theme
//!   means the same thing at 720p and at 4K and in all three of D-070's
//!   aspects.
//! - **[`timed`]** and **[`cues`]** — one scene's caption text, cut into timed
//!   pieces — and **[`srt`]**, the same pieces as a subtitle file.
//! - **[`SubtitleSpec`]** — what the cache key hashes, so that changing a theme
//!   re-renders and changing nothing does not (D-043).
//!
//! What is deliberately **not** here is anything that needs a font. Line
//! wrapping by real glyph metrics, and the rasterizing itself, live in
//! `spoonstill_media::caption`, because a font file is concrete and D-010 keeps
//! this crate free of concrete things. The division shows up in [`ThemeStyle`]:
//! `max_chars` is a *character budget* used to cut cues without measuring
//! anything, and the renderer re-wraps the result properly once it has metrics.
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

use crate::chapter::{ends_clause, ends_sentence, parts_after};
use crate::geometry::OutputSpec;
use crate::hindi;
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
}

impl fmt::Display for Placement {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// The twenty caption looks.
///
/// They span the actual editorial decisions rather than arbitrary colours:
/// outlined or boxed, dark or light, quiet or loud, line-timed or word-timed.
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
}

impl SubtitleTheme {
    /// Every theme, in the order a chooser should offer them.
    ///
    /// [`SubtitleTheme::Classic`] is first because it is the default.
    pub const ALL: [SubtitleTheme; 20] = [
        SubtitleTheme::Classic,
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
                bounce: true,
                reveal: false,
                boxed: None,
                ahead: None,
            }),
            // Recap Forge's `clean_pop_scale`: 115% down to 100% in 0.12 s,
            // eased out, no bounce — a word that lands rather than springs.
            SubtitleTheme::Pop => Some(Highlight {
                fill: Rgba::new(255, 214, 10, 255),
                grow: 1.0,
                words: 3,
                chars: 14,
                capitals: false,
                pop_seconds: 0.12,
                pop_from: 1.15,
                bounce: false,
                reveal: false,
                boxed: None,
                ahead: None,
            }),
            SubtitleTheme::Reveal => Some(Highlight {
                fill: Rgba::new(255, 214, 10, 255),
                grow: 1.0,
                words: 12,
                chars: 40,
                capitals: false,
                pop_seconds: 0.12,
                pop_from: 1.15,
                bounce: false,
                reveal: true,
                boxed: None,
                ahead: None,
            }),
            SubtitleTheme::WordBox => Some(Highlight {
                fill: Rgba::new(255, 255, 255, 255),
                grow: 1.0,
                words: 4,
                chars: 24,
                capitals: true,
                pop_seconds: 0.12,
                pop_from: 0.78,
                bounce: true,
                reveal: false,
                boxed: Some(Rgba::new(124, 58, 237, 255)),
                ahead: None,
            }),
            SubtitleTheme::Lyric => Some(Highlight {
                fill: Rgba::new(255, 255, 255, 255),
                grow: 1.0,
                words: 9,
                chars: 42,
                capitals: false,
                pop_seconds: 0.0,
                pop_from: 1.0,
                bounce: false,
                reveal: false,
                boxed: None,
                ahead: Some(Rgba::new(158, 162, 170, 255)),
            }),
            // Timed by the word for where its lines break and when they show,
            // and lighting none: the line is one colour, as Recap Forge's
            // "normal" clean mode draws it, and it does not pop.
            SubtitleTheme::StoryGlow => Some(Highlight {
                fill: Rgba::new(255, 255, 255, 255),
                grow: 1.0,
                words: 6,
                chars: 32,
                capitals: true,
                pop_seconds: 0.0,
                pop_from: 1.0,
                bounce: false,
                reveal: false,
                boxed: None,
                ahead: None,
            }),
            SubtitleTheme::Storybook => Some(Highlight {
                fill: Rgba::new(255, 214, 10, 255),
                grow: 1.06,
                words: 6,
                chars: 34,
                capitals: false,
                pop_seconds: 0.10,
                pop_from: 1.08,
                bounce: false,
                reveal: false,
                boxed: None,
                ahead: None,
            }),
            SubtitleTheme::Cinematic => Some(Highlight {
                fill: Rgba::new(255, 62, 62, 255),
                grow: 1.08,
                words: 4,
                chars: 24,
                capitals: true,
                pop_seconds: 0.10,
                pop_from: 1.10,
                bounce: false,
                reveal: false,
                boxed: None,
                ahead: None,
            }),
            _ => None,
        }
    }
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
    /// How much bigger the word being said is drawn than its neighbours.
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
    /// Whether the pop overshoots and settles (karaoke) or eases straight
    /// down to size (Recap Forge's clean styles) (D-222).
    pub bounce: bool,
    /// Whether the words not yet said are hidden, so the line builds as it is
    /// spoken — and the pop is each new word's, not the cue's (D-222).
    pub reveal: bool,
    /// A rounded box of this colour behind the word being said (D-222).
    pub boxed: Option<Rgba>,
    /// The colour of the words not said yet, for a line that is all there from
    /// its first word and lights as it is read (D-245). `None` draws them like
    /// the rest.
    pub ahead: Option<Rgba>,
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
    }

    /// The same look with its lines cut to what the frame is wide enough for
    /// (D-245).
    ///
    /// The two looks that show a line whole hold about forty characters, which
    /// is one line of a 16:9 frame. A Short is a third as wide for its height,
    /// and the line was shrunk to fit it: about four tenths of the size, on
    /// the screen that is watched on a phone. It is cut into more lines
    /// instead, and shrunk by a fifth at most. The looks that show two or
    /// three words at a time already fit and are left alone.
    #[must_use]
    pub fn on_frame(self, style: &ThemeStyle, output: OutputSpec) -> Self {
        /// A character's average width against the type size, for the bundled
        /// faces at these weights.
        const WIDE: f64 = 0.56;
        if !self.reveal && self.ahead.is_none() {
            return self;
        }
        let line = f64::from(output.width()) * style.max_width;
        let letter = f64::from(output.height()) * style.size * WIDE;
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let fits = (line / letter * 1.25) as usize;
        Highlight {
            chars: self.chars.min(fits.max(12)),
            ..self
        }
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
        if !self.bounce {
            // Recap Forge's `clean_pop_scale`: an ease-out cubic, no bounce.
            let q = 1.0 - (1.0 - age.max(0.0) / self.pop_seconds).powi(3);
            return self.pop_from + (1.0 - self.pop_from) * q;
        }
        // The standard "back" ease-out: overshoots to about 1.10 at 60% of
        // the way and settles. Recap Forge's `ease("out_back", ...)`.
        const C1: f64 = 1.701_58;
        const C3: f64 = C1 + 1.0;
        let x = (age / self.pop_seconds).max(0.0) - 1.0;
        let eased = 1.0 + C3 * x * x * x + C1 * x * x;
        self.pop_from + (1.0 - self.pop_from) * eased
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
}

impl Cue {
    /// How long it is on screen.
    #[must_use]
    pub fn duration(&self) -> f64 {
        (self.end - self.start).max(0.0)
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
    let words = normalize(text);
    if words.is_empty() || !seconds.is_finite() || seconds <= 0.0 {
        return Timed {
            cues: Vec::new(),
            on_pauses: 0,
        };
    }

    let pieces = cut(&words, seconds, budget);
    let lengths: Vec<usize> = pieces.iter().map(|p| p.chars().count().max(1)).collect();

    // One cue has no change to place, so there is nothing to listen for — and
    // its window is computed exactly as it always was, so a scene whose
    // caption is one cue keeps the segment it already has (D-043).
    let (edges, on_pauses) = match speech {
        Some(speech) if pieces.len() > 1 => {
            // Where each word ends, as a share of what there is to say, so a
            // mark and the end of a piece are measured on one ruler.
            let total = words.chars().map(spoken_weight).sum::<usize>().max(1);
            let mut so_far = 0usize;
            let said_by: Vec<f64> = words
                .split(' ')
                .enumerate()
                .map(|(index, word)| {
                    so_far +=
                        word.chars().map(spoken_weight).sum::<usize>() + usize::from(index > 0);
                    #[allow(clippy::cast_precision_loss)]
                    let share = so_far as f64 / total as f64;
                    share
                })
                .collect();
            let marks = marks_of(&words, &said_by);
            let mut count = 0usize;
            let ends: Vec<usize> = pieces
                .iter()
                .map(|piece| {
                    count += piece.split(' ').count();
                    count
                })
                .collect();
            let shares: Vec<f64> = ends.iter().map(|end| said_by[end - 1]).collect();
            edges_on_pauses(&ends, &shares, &marks, seconds, speech)
        }
        _ => (edges_by_share(&lengths, seconds), 0),
    };

    let cues = pieces
        .into_iter()
        .zip(edges.windows(2))
        .map(|(text, window)| Cue {
            text,
            start: window[0],
            end: window[1],
            words: Vec::new(),
        })
        .collect();
    Timed { cues, on_pauses }
}

/// How long the last cue of a word-timed scene stays after its last word,
/// in seconds — Recap Forge's, so a line is not snatched away mid-syllable.
pub const LAST_WORD_HOLD: f64 = 0.15;

/// Cut one scene's caption into cues timed by the word, for a theme that
/// lights the word being said (D-220).
///
/// `heard` is when each word is said, from listening to the narration: one
/// [`SpokenWord`] per whitespace-separated word, in order. Without it — the
/// voice kit is not installed, or the caption is not in Latin letters — each
/// word is placed by [`estimate_words`], which is good to about a tenth of a
/// second where hearing is good to about four hundredths (D-220).
///
/// A cue is at most [`Highlight::words`] words, cut at punctuation the way
/// Recap Forge cuts them ([`word_groups`]). It is on from its first word until
/// the next cue's first word, so cues tile the speaking; the last one goes
/// [`LAST_WORD_HOLD`] after its last word, or when the narration ends.
#[must_use]
pub fn word_timed(
    text: &str,
    seconds: f64,
    highlight: &Highlight,
    heard: Option<&[SpokenWord]>,
    speech: Option<&Speech>,
) -> Timed {
    let words = normalize(text);
    if words.is_empty() || !seconds.is_finite() || seconds <= 0.0 {
        return Timed {
            cues: Vec::new(),
            on_pauses: 0,
        };
    }
    let tokens: Vec<&str> = words.split(' ').collect();
    let (mut times, counted) = match heard {
        Some(heard) if heard.len() == tokens.len() => (
            heard.iter().map(|word| (word.start, word.end)).collect(),
            heard.len(),
        ),
        _ => estimate_words(&words, seconds, speech),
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

    let groups = word_groups(&tokens, highlight.words, highlight.chars);
    let mut cues = Vec::with_capacity(groups.len());
    for (index, group) in groups.iter().enumerate() {
        let start = times[group.start].0;
        let end = match groups.get(index + 1) {
            Some(next) => times[next.start].0,
            None => (times[group.end - 1].1 + LAST_WORD_HOLD).min(seconds),
        };
        cues.push(Cue {
            text: tokens[group.clone()].join(" "),
            start,
            end: end.max(start),
            words: group
                .clone()
                .map(|at| SpokenWord {
                    text: tokens[at].to_owned(),
                    start: times[at].0,
                    end: times[at].1,
                })
                .collect(),
        });
    }
    Timed {
        cues,
        on_pauses: counted,
    }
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
    words: &str,
    seconds: f64,
    speech: Option<&Speech>,
) -> (Vec<(f64, f64)>, usize) {
    let total = words.chars().map(spoken_weight).sum::<usize>().max(1);
    let mut so_far = 0usize;
    #[allow(clippy::cast_precision_loss)]
    let said_by: Vec<f64> = words
        .split(' ')
        .enumerate()
        .map(|(index, word)| {
            so_far += word.chars().map(spoken_weight).sum::<usize>() + usize::from(index > 0);
            so_far as f64 / total as f64
        })
        .collect();
    let begun = |index: usize| if index == 0 { 0.0 } else { said_by[index - 1] };

    let Some(speech) = speech else {
        let times = (0..said_by.len())
            .map(|index| (begun(index) * seconds, said_by[index] * seconds))
            .collect();
        return (times, 0);
    };
    let marks = marks_of(words, &said_by);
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

/// Words a cue should not end on: the next word belongs with them.
const WEAK_ENDS: [&str; 28] = [
    "a", "an", "the", "of", "to", "in", "at", "on", "and", "or", "but", "with", "for", "his",
    "her", "their", "my", "your", "its", "from", "into", "as", "by", "that", "than", "was", "is",
    "be",
];

/// Cut words into word-timed cues: Recap Forge's `group_tokens`, rule for
/// rule (D-220).
///
/// At most `most` words or `chars` characters a cue — except that a word
/// ending a sentence may join a full cue as one more word, four characters
/// over, rather than stand alone. A comma or a full stop ends a cue of two
/// words or more; a full stop ends even a cue of one. A cue that would end on
/// "the" or "of" leaves that word to the next. A last cue of one word joins
/// the one before it when it fits and that one does not end a sentence.
#[must_use]
pub fn word_groups(tokens: &[&str], most: usize, chars: usize) -> Vec<std::ops::Range<usize>> {
    let most = most.max(1);
    let width = |range: std::ops::Range<usize>| -> usize {
        tokens[range.clone()]
            .iter()
            .map(|word| word.chars().count())
            .sum::<usize>()
            + range.len().saturating_sub(1)
    };
    let bare = |word: &str| -> String {
        word.chars()
            .filter(|c| c.is_alphanumeric() || *c == '_' || *c == '\'' || *c == '-')
            .collect::<String>()
            .to_lowercase()
    };
    // Recap Forge's own tests, not [`ends_sentence`]'s: theirs ends a
    // sentence on "A." where ours, built for "J. R. Tolkien", does not — and
    // on the author's 280 captions that one rule was the only difference.
    let last_mark = |word: &str| -> Option<char> {
        let bare = word.strip_suffix(['"', '\'']).unwrap_or(word);
        bare.chars().last()
    };
    let stops = |word: &str| matches!(last_mark(word), Some('.' | '!' | '?' | '…' | '।' | '॥'));
    let pauses = |word: &str| stops(word) || matches!(last_mark(word), Some(',' | ';' | ':'));
    let mut groups = Vec::new();
    let mut from = 0usize;
    for (index, word) in tokens.iter().enumerate() {
        let held = index - from;
        if held > 0 {
            let with = width(from..index + 1);
            let one_more = stops(word) && held < most + 1 && with <= chars + 4;
            if (held >= most || with > chars) && !one_more {
                let carry = held > 2 && WEAK_ENDS.contains(&bare(tokens[index - 1]).as_str());
                // Hindi's small words lean both ways — *"मकान की खिड़की"* — so
                // the cue ends at the last place that parts neither pair, two
                // words in at the soonest (D-236).
                let whole = (from + 2..=index)
                    .rev()
                    .find(|&at| !hindi::leads(tokens[at - 1]) && !hindi::leans(tokens[at]));
                let cut = if carry {
                    index - 1
                } else {
                    whole.unwrap_or(index)
                };
                groups.push(from..cut);
                from = cut;
            }
        }
        if pauses(word) && (index + 1 - from >= 2 || stops(word)) {
            groups.push(from..index + 1);
            from = index + 1;
        }
    }
    if from < tokens.len() {
        groups.push(from..tokens.len());
    }
    if let [.., before, last] = groups.as_slice()
        && last.len() == 1
        && width(before.start..last.end) <= chars + 4
        && !stops(tokens[before.end - 1])
    {
        let joined = before.start..last.end;
        groups.truncate(groups.len() - 2);
        groups.push(joined);
    }
    groups
}

/// The words of a word-timed cue as they are drawn: in capitals when the
/// theme says so, without quotation marks around them, and without the
/// comma or full stop after the last — marks a viewer does not need to read
/// along. A word that is nothing but such marks is drawn as written, so the
/// words drawn are always the words timed, one for one.
#[must_use]
pub fn drawn_words(words: &[&str], highlight: &Highlight) -> Vec<String> {
    let last = words.len().saturating_sub(1);
    words
        .iter()
        .enumerate()
        .map(|(index, word)| {
            let mut shown = word.trim_matches(['"', '\u{201c}', '\u{201d}']);
            if index == last {
                shown = shown.trim_end_matches(['.', ',', ';', ':']);
            }
            let shown = if shown.is_empty() { *word } else { shown };
            if highlight.capitals {
                shown.to_uppercase()
            } else {
                shown.to_owned()
            }
        })
        .collect()
}

/// Collapse every run of whitespace to one space and trim the ends.
///
/// A script is a text file an operator typed, so it arrives with hard wraps,
/// tabs, and the occasional non-breaking space. None of that is layout — the
/// renderer wraps to the frame, and a line break the operator happened to type
/// at column 72 would otherwise become a line break on screen.
fn normalize(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Cut the words into the pieces that will each be one cue (D-214).
///
/// **A sentence at a time.** A voice stops at a full stop and breathes at a
/// comma, so those are where a cue can change without anybody noticing — and
/// they are the only places [`edges_on_pauses`] can hear. The cut this
/// replaced packed words up to the budget and broke wherever the next word did
/// not fit, which is a rule about the screen and says nothing about the voice.
/// **Measured on the author's 280 narrations**, as the share of changes that
/// fall inside a pause, at the budgets of `classic`, `punch` and `recap`: that
/// cut, timed by share as it was, 59%, 40% and 25%; this one, timed on the
/// pauses, 98%, 86% and 47% — the rest being changes in the middle of a
/// phrase, where there is no pause to fall inside.
///
/// Three rules, in this order:
///
/// 1. Every sentence is its own cue.
/// 2. A sentence longer than the budget becomes the fewest pieces that fit,
///    cut at its commas where it has them and evenly where it does not
///    ([`fit`]).
/// 3. A piece too short to read is joined to its neighbour — the bounds
///    documented on [`timed`].
fn cut(words: &str, seconds: f64, budget: usize) -> Vec<String> {
    let budget = budget.max(8);
    let all: Vec<&str> = words.split(' ').collect();

    // `closes[i]`: whether piece `i` is the end of its sentence. Kept beside
    // the pieces so the joining below knows which neighbour a fragment
    // belongs to.
    let mut pieces = Vec::new();
    let mut closes: Vec<bool> = Vec::new();
    let mut from = 0;
    for index in 0..all.len() {
        let last = index + 1 == all.len();
        if last || closes_a_sentence(all[index], all[index + 1]) {
            fit(&all[from..=index], budget, &mut pieces);
            closes.resize(pieces.len(), false);
            if let Some(end) = closes.last_mut() {
                *end = true;
            }
            from = index + 1;
        }
    }

    // How many cues this scene can hold: enough time for each to be read, and
    // never more than the renderer will spend inputs on.
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let by_time = (seconds / MIN_CUE_SECONDS).floor().max(1.0) as usize;
    let allowed = by_time.clamp(1, MAX_CUES);

    // Nothing on screen for less than [`MIN_CUE_SECONDS`] (D-116), and never
    // more cues than `allowed`.
    //
    // Capping the *count* alone is not enough, and that is the part the
    // original design missed: a legal number of cues can still contain a
    // sliver. Measured before the floor existed: three cues in a 3.0s scene —
    // a legal count — ending in one of **0.042s**, a single frame at 30fps.
    //
    // Each pass joins the shortest piece to a neighbour, which strictly
    // reduces the count, so this terminates. A piece's time is judged by its
    // share of the characters whether or not anybody listened to the
    // narration: the cut is a property of the words, and must not move
    // because a recording was re-levelled.
    while pieces.len() > 1 {
        let lengths: Vec<usize> = pieces.iter().map(|p| p.chars().count().max(1)).collect();
        let total: usize = lengths.iter().sum();
        let shortest = (0..pieces.len())
            .min_by_key(|&i| lengths[i])
            .expect("more than one piece");
        #[allow(clippy::cast_precision_loss)]
        let share = seconds * (lengths[shortest] as f64) / (total as f64);
        if pieces.len() <= allowed && share >= MIN_CUE_SECONDS - 1e-9 {
            break;
        }

        // **Its own sentence first.** A fragment joins the rest of the
        // sentence it was cut from; only a whole sentence joins another one,
        // and then the one that follows it, except at the end. Joining
        // forwards regardless is what produced *"mortars. None of it even"* on
        // the author's scene 016 — the last word of one sentence on screen
        // with the first four of the next.
        let opens = shortest == 0 || closes[shortest - 1];
        let into = if !closes[shortest] {
            shortest
        } else if !opens || shortest + 1 == pieces.len() {
            shortest - 1
        } else {
            shortest
        };
        let next = pieces.remove(into + 1);
        pieces[into] = format!("{} {next}", pieces[into]);
        closes.remove(into);
    }
    pieces
}

/// Whether `word` is the last of a sentence, given the word after it.
///
/// [`ends_sentence`] is the chapter importer's rule, titles and initials
/// included, so a caption and a chapter are cut at the same stops. One case is
/// added that only shows with the next word in hand: a trailing-off —
/// *"He left... and came back."* — is a pause inside a sentence, and the lower
/// case that follows is what says so.
fn closes_a_sentence(word: &str, next: &str) -> bool {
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

/// What one more cue costs. Far above anything else, so the fewest pieces
/// that fit always wins and the other costs only choose between such cuts.
const PIECE_COST: f64 = 1000.0;

/// What a break costs where the sentence has no comma to break at.
///
/// Against [`fit`]'s evenness cost this is what decides how far off centre a
/// comma may sit and still be taken: at 1.0, a two-piece cut follows a comma
/// anywhere from about 15% to 85% of the way along, which is the range the
/// author's other renderer allows.
const PLAIN_BREAK_COST: f64 = 1.0;

/// What a break costs, on top of that, when it leaves a function word hanging.
const WEAK_BREAK_COST: f64 = 2.0;

/// Cut one sentence into the fewest pieces of at most `budget` characters.
///
/// Among the cuts with that many pieces, the cheapest: a break at a comma,
/// semicolon, colon or dash is free, because the voice pauses there; any other
/// break costs [`PLAIN_BREAK_COST`], and more if it would end a cue on *"and"*
/// or *"the"* ([`WEAK_ENDINGS`]); and every piece pays for how far it is from
/// an even share, so a sentence with no punctuation is cut into equal parts
/// rather than into a full line and a stub.
///
/// One pass over the words, looking back only as far as a piece can reach —
/// so D-095's hour of narration in a single row costs what its length does,
/// not its square.
fn fit(words: &[&str], budget: usize, out: &mut Vec<String>) {
    let lengths: Vec<usize> = words.iter().map(|w| w.chars().count()).collect();
    let total = lengths.iter().sum::<usize>() + words.len().saturating_sub(1);
    if total <= budget || words.len() < 2 {
        out.push(words.join(" "));
        return;
    }

    // The fewest pieces a greedy packing needs, which is the fewest there are.
    let mut fewest = 1usize;
    let mut line = 0usize;
    for length in &lengths {
        let wider = if line == 0 {
            *length
        } else {
            line + 1 + length
        };
        if line > 0 && wider > budget {
            fewest += 1;
            line = *length;
        } else {
            line = wider;
        }
    }
    #[allow(clippy::cast_precision_loss)]
    let even = total as f64 / fewest as f64;

    // `best[i]` is the cheapest way to cut `words[..i]`, and `from[i]` where
    // the last piece of that cut begins.
    let count = words.len();
    let mut best = vec![f64::INFINITY; count + 1];
    let mut from = vec![0usize; count + 1];
    best[0] = 0.0;
    for end in 1..=count {
        // The last word ends the sentence, and a clause ends at its own mark:
        // neither is a break anybody has to pay for.
        let break_cost = if end == count || parts_after(words[end - 1]) {
            0.0
        } else if is_weak_ending(words[end - 1]) || hindi::leans(words[end]) {
            PLAIN_BREAK_COST + WEAK_BREAK_COST
        } else {
            PLAIN_BREAK_COST
        };

        let mut length = 0usize;
        for start in (0..end).rev() {
            length += lengths[start] + usize::from(start + 1 < end);
            // A single word wider than the budget has nowhere to break, and
            // must still survive; anything longer than that does not fit.
            if length > budget && end - start > 1 {
                break;
            }
            #[allow(clippy::cast_precision_loss)]
            let unevenness = ((length as f64 - even) / even).powi(2);
            let cost = best[start] + PIECE_COST + unevenness + break_cost;
            if cost < best[end] {
                best[end] = cost;
                from[end] = start;
            }
        }
    }

    let mut ends = Vec::new();
    let mut end = count;
    while end > 0 {
        ends.push(end);
        end = from[end];
    }
    let mut start = 0;
    for end in ends.into_iter().rev() {
        out.push(words[start..end].join(" "));
        start = end;
    }
}

/// Words that must not be the last thing on screen before a cut.
///
/// The subtitler's rule: a cue ending on a conjunction, preposition or article
/// leaves the viewer holding an unfinished phrase across a cut. Seen on real
/// narration — *"Those born with poor aptitude could pour twenty-four hours a
/// day into training and"* / *"still fall short…"* — where the break lands
/// wherever the character budget ran out rather than where the sentence
/// breathes.
///
/// Deliberately short and closed-class. It is a list of function words, not a
/// grammar: anything longer starts making judgements about content, and
/// anything cleverer needs a parser we are not going to carry.
const WEAK_ENDINGS: [&str; 34] = [
    "a", "an", "the", "and", "or", "but", "nor", "so", "yet", "of", "to", "in", "on", "at", "for",
    "with", "from", "by", "as", "into", "onto", "over", "under", "than", "that", "which", "who",
    "if", "when", "while", "because", "though", "although", "before",
];

/// Whether a cue ending on this word would leave a phrase hanging.
fn is_weak_ending(word: &str) -> bool {
    if hindi::leads(word) {
        return true;
    }
    // A word carrying punctuation is ending something, not dangling.
    if word.ends_with([',', ';', ':', '.', '!', '?']) {
        return false;
    }
    let bare = word.trim_matches(|c: char| !c.is_alphanumeric());
    WEAK_ENDINGS.contains(&bare.to_ascii_lowercase().as_str())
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
fn marks_of(words: &str, said_by: &[f64]) -> Vec<Mark> {
    let all: Vec<&str> = words.split(' ').collect();
    let mut marks = Vec::new();
    for index in 0..all.len().saturating_sub(1) {
        let sentence = closes_a_sentence(all[index], all[index + 1]);
        if sentence || ends_clause(all[index]) {
            marks.push(Mark {
                words: index + 1,
                share: said_by[index],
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
    /// every cue's text and timing to the millisecond.
    ///
    /// Millisecond precision, not full float precision: two runs that differ
    /// only in the last bits of a measured duration would otherwise miss the
    /// cache for a difference no viewer could see. A millisecond is far below
    /// one frame at any frame rate we render.
    #[must_use]
    pub fn key_fields(&self) -> Vec<String> {
        let mut fields = Vec::with_capacity(self.cues.len() + 2);
        fields.push(format!("theme={}", self.theme.as_str()));
        fields.push(format!("place={}", self.placement.as_str()));
        // D-228. A look's name stood for its numbers until one of them was
        // wrong: `stranger` and `storybook` were drawn with their words run
        // together, and a segment kept from then would be handed back under
        // the same name. The gap is in the key for the looks that set one, so
        // the sixteen that do not key exactly as they always have.
        // D-244, the same way: a revealing line's newest word used to grow over
        // the gap before it, and grows away from it now.
        if self.theme.highlight().is_some_and(|h| h.reveal) {
            fields.push("pop=from-the-gap".to_owned());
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
            fields.push(field);
        }
        fields
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
        assert_eq!(floored, ["stranger", "storybook", "cinematic"]);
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
                cues: Vec::new(),
            }
            .key_fields()
        };
        for theme in SubtitleTheme::ALL {
            let fields = keyed(theme);
            let gap = theme.style().word_gap;
            if gap > 0.0 {
                assert_eq!(
                    fields,
                    [
                        format!("theme={theme}"),
                        "place=bottom".to_owned(),
                        format!("gap={gap}")
                    ]
                );
            } else if theme == SubtitleTheme::Reveal {
                // D-244: drawn differently, so kept differently.
                assert_eq!(fields, ["theme=reveal", "place=bottom", "pop=from-the-gap"]);
            } else {
                assert_eq!(
                    fields,
                    [format!("theme={theme}"), "place=bottom".to_owned()],
                    "{theme} sets no gap, and its key has changed"
                );
            }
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
                    normalize(text),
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
        let c = cues(text, 9.0, 84);
        assert!(c.len() > 1, "this should split: {c:?}");
        for cue in &c[..c.len() - 1] {
            let last = cue.text.rsplit(' ').next().expect("a word");
            let bare = last
                .trim_matches(|ch: char| !ch.is_alphanumeric())
                .to_ascii_lowercase();
            assert!(
                !WEAK_ENDINGS.contains(&bare.as_str()) || last.ends_with(','),
                "cue ends on {last:?}: {cue:?}"
            );
        }
    }

    /// The carry must never empty a cue or lose a word — checked across every
    /// budget, because the piece that gives a word away can be short already.
    #[test]
    fn carrying_a_weak_word_never_empties_a_cue() {
        let text = "It was a long day and a longer night, and the of the to the \
                    in the on the at the for the with the from the by the as the";
        for budget in [12, 16, 24, 40, 80] {
            let c = cues(text, 60.0, budget);
            for cue in &c {
                assert!(!cue.text.trim().is_empty(), "empty cue at budget {budget}");
            }
            let joined = c
                .iter()
                .map(|x| x.text.as_str())
                .collect::<Vec<_>>()
                .join(" ");
            assert_eq!(joined, normalize(text), "words lost at budget {budget}");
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

    /// Measured on the author's scene 016, and the reason the clamp is written
    /// the way it is: four cues in 4.92 s, the third change pushed late by the
    /// floor — and the "impossible" branch that handled it left a cue of
    /// 0.57 s on screen.
    #[test]
    fn a_change_pushed_by_the_floor_still_leaves_every_cue_its_time() {
        let speech = Speech {
            onset: 0.23,
            offset: 4.57,
            pauses: vec![
                Pause {
                    start: 0.87,
                    end: 1.39,
                },
                Pause {
                    start: 1.75,
                    end: 1.92,
                },
                Pause {
                    start: 2.94,
                    end: 3.44,
                },
            ],
        };
        let text = "People fought back. Tanks, fighter jets, mortars. None of it even \
                    scratched them.";
        let heard = timed(text, 4.92, 28, Some(&speech));
        assert_eq!(heard.cues.len(), 4, "{:?}", heard.cues);
        for cue in &heard.cues {
            assert!(
                cue.duration() >= MIN_CUE_SECONDS - 1e-9,
                "{:.3}s: {cue:?}",
                cue.duration()
            );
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
                    assert_eq!(joined, normalize(text), "{case}");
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
        let said_by = |words: &str| -> Vec<f64> {
            let total = words.chars().count();
            let mut so_far = 0;
            words
                .split(' ')
                .enumerate()
                .map(|(index, word)| {
                    so_far += word.chars().count() + usize::from(index > 0);
                    so_far as f64 / total as f64
                })
                .collect()
        };
        let words = "One two, three four. Five six seven, eight nine. Ten eleven twelve.";
        let marks = marks_of(words, &said_by(words));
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
    /// the second sentence would be cut at 3.23 s, and half-way through its
    /// own two and a half seconds is 3.67 s.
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
                "Nobody on the quay had",
                "seen it since the winter."
            ]
        );
        // The second sentence starts on its pause…
        assert!((at[1].0 - 2.45).abs() < 1e-9, "{at:?}");
        // …and is cut where its own pace puts the word, not the line's.
        assert!(
            (at[2].0 - 3.67).abs() < 0.02,
            "the mid-phrase change is at {:.2}: {at:?}",
            at[2].0
        );
        let by_the_line = speech.when_spoken(40.0 / 66.0);
        assert!((by_the_line - 3.23).abs() < 0.01, "{by_the_line}");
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
        let stub = "No, the room is quiet and the light is already fading out there.";
        assert_eq!(stub.chars().count(), 64);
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
    /// next — *"mortars. None of it even"*.
    #[test]
    fn a_fragment_joins_its_own_sentence_not_the_next_one() {
        let c = cues(
            "People fought back. Tanks, fighter jets, mortars. None of it even scratched them.",
            4.92,
            28,
        );
        let texts: Vec<&str> = c.iter().map(|c| c.text.as_str()).collect();
        assert_eq!(
            texts,
            vec![
                "People fought back.",
                "Tanks, fighter jets, mortars.",
                "None of it even",
                "scratched them."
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

    /// A subtitle file, to the byte: a counter, a window with SubRip's comma,
    /// the words, a blank line, and CRLF throughout.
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
        let long = "उस पुराने मकान की ऊपरी मंज़िल की खिड़की से आती हुई पीली रोशनी में उसके \
                    बचपन के सबसे अच्छे दोस्त का चेहरा बहुत देर तक दिखाई देता रहा";
        for budget in [24, 32, 42, 60] {
            for cue in said(long, 14.0, budget) {
                let first = cue.split(' ').next().unwrap();
                assert!(!hindi::leans(first), "budget {budget}: opens on {first}");
            }
        }
        // And the same in the word-by-word styles.
        let tokens: Vec<&str> = long.split_whitespace().collect();
        for group in word_groups(&tokens, 4, 26) {
            assert!(!hindi::leans(tokens[group.start]), "{:?}", &tokens[group]);
        }
    }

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
            cues: cues("The tide came in before dawn.", 6.0, 80),
        };
        let same = SubtitleSpec {
            cues: cues("The tide came in before dawn.", 6.0, 80),
            ..base.clone()
        };
        assert_eq!(base.key_fields(), same.key_fields());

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
                cues: cues("The tide came in before noon.", 6.0, 80),
                ..base.clone()
            },
            SubtitleSpec {
                cues: cues("The tide came in before dawn.", 7.0, 80),
                ..base.clone()
            },
        ] {
            assert_ne!(
                base.key_fields(),
                changed.key_fields(),
                "a change that moves the pixels must move the key"
            );
        }
    }

    #[test]
    fn an_empty_spec_knows_it_draws_nothing() {
        let spec = SubtitleSpec {
            theme: SubtitleTheme::Classic,
            placement: Placement::Bottom,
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

    /// D-245. Forty characters fill a 16:9 line; a Short gets as many as it
    /// can show at a readable size, and the short looks are not touched.
    #[test]
    fn a_whole_line_is_cut_to_the_frame_it_is_on() {
        use crate::Aspect;
        let on = |theme: SubtitleTheme, aspect| {
            let output = OutputSpec::new(aspect, 1080, 30).unwrap();
            let look = theme.highlight().unwrap();
            (look.chars, look.on_frame(&theme.style(), output).chars)
        };
        for theme in SubtitleTheme::ALL {
            let Some(look) = theme.highlight() else {
                continue;
            };
            let (whole, wide) = on(theme, Aspect::Landscape16x9);
            assert_eq!(whole, wide, "{theme} changed at 16:9");
            let (_, tall) = on(theme, Aspect::Portrait9x16);
            if look.reveal || look.ahead.is_some() {
                assert!((15..=24).contains(&tall), "{theme}: {tall}");
            } else {
                assert_eq!(whole, tall, "{theme} changed at 9:16");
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

    fn group_sizes(text: &str) -> Vec<usize> {
        let tokens: Vec<&str> = text.split(' ').collect();
        word_groups(&tokens, 3, 24)
            .iter()
            .map(ExactSizeIterator::len)
            .collect()
    }

    /// Recap Forge's `group_tokens` on the author's captions, sizes taken from
    /// running it (all 280 of the Samir captions agree; these are the cases
    /// that exercise each rule).
    #[test]
    fn words_are_grouped_exactly_as_recap_forge_groups_them() {
        // A full stop ends a cue even of one word; a comma ends one of two.
        // A sentence's last word joins a full cue rather than stand alone.
        assert_eq!(
            group_sizes("He dozed off for a second. And now he's here?"),
            [3, 3, 4]
        );
        assert_eq!(group_sizes("A sharp pain hits his head."), [3, 3]);
        // A cue does not end on "and": it goes on with the next.
        assert_eq!(
            group_sizes(
                "Awakened people are split into six classes, F, E, D, C, B and A. Each class has ten layers, so sixty layers total."
            ),
            [3, 3, 2, 2, 4, 3, 2, 4]
        );
        // A lone last word joins the cue before it.
        assert_eq!(group_sizes("Then everything went dark"), [4]);
        assert!(word_groups(&[], 3, 24).is_empty());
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
        let timed = word_timed(text, 3.5, &karaoke(), Some(&heard), None);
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
        let short = word_timed(text, 2.5, &karaoke(), Some(&heard), None);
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
        let timed = word_timed(text, 2.0, &karaoke(), Some(&crossed), None);
        let starts: Vec<f64> = timed
            .cues
            .iter()
            .flat_map(|c| c.words.iter().map(|w| w.start))
            .collect();
        assert_eq!(starts, [0.5, 0.5, 0.5, 2.0]);
        let short = [word("one", 0.5)];
        let estimated = word_timed(text, 2.0, &karaoke(), Some(&short), None);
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
        let (times, on_pauses) = estimate_words(LINE_001, 3.96, Some(&scene_001()));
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

    #[test]
    fn drawn_words_are_capitals_without_closing_marks_and_one_for_one() {
        let drawn = drawn_words(&["\u{201c}Run,", "he", "said.\u{201d}"], &karaoke());
        assert_eq!(drawn, ["RUN,", "HE", "SAID"]);
        assert_eq!(drawn_words(&["\"", "..."], &karaoke()), ["\"", "..."]);
    }

    /// Word times reach the key only through a cue that has them, so every
    /// other theme's key — and every segment already rendered — is unchanged.
    #[test]
    fn word_times_are_in_the_key_of_a_word_timed_cue_only() {
        let plain = SubtitleSpec {
            theme: SubtitleTheme::Classic,
            placement: Placement::Bottom,
            cues: cues("The tide came in.", 3.0, 80),
        };
        assert_eq!(plain.key_fields()[2], "0.000>3.000:The tide came in.");
        let timed = word_timed("The tide came in.", 3.0, &karaoke(), None, None);
        let spec = SubtitleSpec {
            theme: SubtitleTheme::Karaoke,
            placement: Placement::Bottom,
            cues: timed.cues.clone(),
        };
        assert!(
            spec.key_fields()[2].contains("|w,0.000,"),
            "{:?}",
            spec.key_fields()
        );
        let mut later = timed.cues;
        later[0].words[1].start += 0.01;
        let moved = SubtitleSpec {
            cues: later,
            ..spec.clone()
        };
        assert_ne!(spec.key_fields(), moved.key_fields());
    }
}
