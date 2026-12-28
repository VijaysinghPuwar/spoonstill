//! The subtitle chooser, as both control surfaces see it (D-106).
//!
//! D-010 keeps the window out of `spoonstill-media`, and the preview it needs
//! is drawn there — so this module is the seam, exactly as `tooling` is the
//! seam for external programs and `tts` for providers. The CLI reaches it too:
//! `still subtitles` prints the same list this returns.
//!
//! The preview is drawn by the renderer that draws the film. A chooser whose
//! swatches are hand-made — CSS that resembles the theme, a screenshot taken
//! once — is a chooser that can be wrong, and being wrong about legibility is
//! the only way it can fail an operator.

use spoonstill_core::captions::{Cue, Placement, SubtitleSpec, SubtitleTheme};
use spoonstill_core::{Aspect, OutputSpec};

use crate::import::settings::DEFAULT_THEME;

/// One theme, as something to put in a list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThemeChoice {
    /// The name in `project.yaml` and on the command line.
    pub id: &'static str,
    /// One line saying what it is for.
    pub description: &'static str,
    /// Whether this is the one a project gets without asking.
    pub default: bool,
    /// Whether the word being said is marked as it is said.
    pub word_timed: bool,
    /// How its captions come and go, for a look in which they do more than
    /// change (D-258). Empty for the rest.
    pub comes_and_goes: &'static str,
}

/// Every theme, in the order a chooser should offer them.
#[must_use]
pub fn themes() -> Vec<ThemeChoice> {
    SubtitleTheme::ALL
        .into_iter()
        .map(|theme| ThemeChoice {
            id: theme.as_str(),
            description: theme.description(),
            default: theme == DEFAULT_THEME,
            word_timed: theme
                .highlight()
                .is_some_and(|look| look.lights(theme.style().fill)),
            comes_and_goes: match theme {
                SubtitleTheme::Float => "Fades in and out",
                theme if theme.pops_out() => "Pops in and out",
                _ => "",
            },
        })
        .collect()
}

/// The sentence a preview shows when the caller has nothing better.
///
/// Long enough to wrap to two lines in every theme, which is the case worth
/// looking at: one short line tells an operator nothing about how a theme
/// handles the caption they will actually have.
pub const SAMPLE: &str = "The tide came in before dawn, and by seven the harbour was full.";

/// And for a look that shows who is talking, one in which somebody does.
pub const SAMPLE_SAID: &str =
    "\"Is the harbour full?\" she asked. By seven, every boat was in. \"Then we wait.\"";

/// A drawn preview frame.
#[derive(Debug, Clone)]
pub struct Preview {
    /// Frame width in pixels.
    pub width: u32,
    /// Frame height in pixels.
    pub height: u32,
    /// Straight RGBA, `width * height * 4` bytes. Opaque throughout.
    pub rgba: Vec<u8>,
}

/// Draw one theme over a stand-in photograph: the frame a film with this
/// caption shows while its first subtitle is up (D-248).
///
/// The line is cut into subtitles as the film cuts it, timed by how long it
/// takes to say, and what is drawn is one moment of the first — with a word
/// lit, for a look that lights one, as the film lights it.
///
/// `short_edge` is the preview's own size, not the project's — the themes are
/// defined in fractions of the frame (see `ThemeStyle`), so a small preview is
/// a faithful scale model of the real thing rather than a different design.
///
/// `aspect` is **not** in that category and has to be the real one (D-143).
/// Scale is what the fractions make free; shape is not. The same sentence that
/// wraps to two lines at 16:9 wraps to four in a Short, and a preview drawn
/// landscape while the film is vertical would be wrong about the only thing a
/// subtitle chooser exists to show — whether the caption is readable and how
/// much of the picture it covers. An empty string means the default.
///
/// # Errors
///
/// The geometry, if `short_edge` is one `OutputSpec` will not accept — odd, or
/// beyond the bounds of D-032 — or `aspect` if it is not a ratio we render.
pub fn preview(
    text: &str,
    theme: &str,
    placement: &str,
    short_edge: u32,
    aspect: &str,
) -> Result<Preview, String> {
    let (output, spec) = sample(text, theme, placement, short_edge, aspect)?;
    let canvas = match &spec {
        // The film never shows a long line whole: it is cut into cues, and
        // the first of them is what a preview of it is (D-236).
        Some(spec) => {
            let at = spec
                .cues
                .first()
                .map_or(0.0, |first| moment_of(first, output.fps()));
            spoonstill_media::caption::preview(spec, at, output)
        }
        None => spoonstill_media::caption::preview_frame(output),
    };
    Ok(Preview {
        width: canvas.width(),
        height: canvas.height(),
        rgba: canvas.into_bytes(),
    })
}

/// A preview that plays: the stand-in photograph, and every picture the film
/// lays over it (D-258).
#[derive(Debug, Clone)]
pub struct Motion {
    /// The photograph, with nothing on it.
    pub bare: Preview,
    /// Frames a second.
    pub fps: u32,
    /// How many frames it goes on for, before it starts again.
    pub frames: u64,
    /// What goes up when, in order: each is up until the next one.
    pub shown: Vec<Shown>,
}

/// One picture of a [`Motion`]. One that is 0 wide is nothing at all.
#[derive(Debug, Clone)]
pub struct Shown {
    /// The frame it goes up on.
    pub from: u64,
    /// Its left edge on the frame, which can be off it while it pops.
    pub x: i64,
    /// Its top edge on the frame.
    pub y: i64,
    /// The picture: straight RGBA, clear where the photograph shows through.
    pub picture: Preview,
}

/// The longest a preview goes on for. Three or four captions: enough to see
/// one come, go, and be followed by the next.
const PLAYED_SECONDS: f64 = 5.0;

/// How long the photograph is left alone before the preview starts again.
const REST_SECONDS: f64 = 0.6;

/// The same preview, playing: a look that pops in and out is chosen for how it
/// moves, and one frame of it does not say (D-258).
///
/// Every picture is the film's own, for as many whole captions as there is time
/// for. With no theme there is nothing to play, and it is the photograph alone.
///
/// # Errors
///
/// As [`preview`].
pub fn motion(
    text: &str,
    theme: &str,
    placement: &str,
    short_edge: u32,
    aspect: &str,
) -> Result<Motion, String> {
    let (output, spec) = sample(text, theme, placement, short_edge, aspect)?;
    let bare = spoonstill_media::caption::preview_frame(output);
    let mut played = 0.0;
    let shown = spec.map_or_else(Vec::new, |mut spec| {
        let whole = (spec.cues.iter())
            .take_while(|cue| cue.end <= PLAYED_SECONDS)
            .count();
        spec.cues.truncate(whole.max(1));
        played = spec.cues.last().map_or(0.0, |last| last.end);
        spoonstill_media::caption::pictures(&spec, u64::MAX, output)
    });
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let frames = ((played + REST_SECONDS) * f64::from(output.fps())).ceil() as u64;
    Ok(Motion {
        bare: Preview {
            width: bare.width(),
            height: bare.height(),
            rgba: bare.into_bytes(),
        },
        fps: output.fps(),
        frames,
        shown: shown
            .into_iter()
            .map(|(from, image)| {
                let (x, y) = image.as_ref().map_or((0, 0), |image| (image.x, image.y));
                let picture = image.map_or(
                    Preview {
                        width: 0,
                        height: 0,
                        rgba: Vec::new(),
                    },
                    |image| Preview {
                        width: image.canvas.width(),
                        height: image.canvas.height(),
                        rgba: image.canvas.into_bytes(),
                    },
                );
                Shown {
                    from,
                    x,
                    y,
                    picture,
                }
            })
            .collect(),
    })
}

/// What a preview is of: its frame, and `text` cut and timed as the film would
/// for the look called `theme` — or no look, for none.
fn sample(
    text: &str,
    theme: &str,
    placement: &str,
    short_edge: u32,
    aspect: &str,
) -> Result<(OutputSpec, Option<SubtitleSpec>), String> {
    // An empty theme is "no subtitles" — one of the choices in the window's
    // list, and a chooser that answers it with a picture of a caption is
    // telling the operator the opposite of what the setting does.
    let chosen = if theme.trim().is_empty() {
        None
    } else {
        Some(
            SubtitleTheme::parse(theme)
                .ok_or_else(|| format!("{theme:?} is not one of {}", SubtitleTheme::names()))?,
        )
    };
    let placement =
        Placement::parse(placement).ok_or_else(|| format!("{placement:?} is not bottom or top"))?;

    let aspect = if aspect.trim().is_empty() {
        Aspect::Landscape16x9
    } else {
        Aspect::parse(aspect).ok_or_else(|| format!("{aspect:?} is not one of 16:9, 9:16, 1:1"))?
    };
    let output = OutputSpec::new(aspect, short_edge, 30).map_err(|e| e.to_string())?;
    let shows_who = chosen
        .and_then(SubtitleTheme::highlight)
        .is_some_and(|look| look.aloud.is_some());
    let text = match text.trim() {
        "" if shows_who => SAMPLE_SAID,
        "" => SAMPLE,
        _ => text,
    };

    let spec = chosen.map(|theme| {
        let seconds = spoonstill_core::chapter::estimate(text);
        SubtitleSpec {
            theme,
            placement,
            lift: 0.0,
            cues: spoonstill_media::caption::cut(text, seconds, theme, output, None, None).cues,
        }
    });
    Ok((output, spec))
}

/// The moment of a cue that shows what a look does: the middle word of it
/// being said, once it has landed, or the middle of a cue timed as a whole.
fn moment_of(cue: &Cue, fps: u32) -> f64 {
    let middle = cue.words.len() / 2;
    if middle >= cue.words.len() {
        return (cue.start + cue.end) / 2.0;
    }
    let next = cue
        .words
        .get(middle + 1)
        .map_or(cue.end, |word| word.start)
        .min(cue.end);
    // A frame before the next word: a word that pops has landed by then.
    (next - 1.5 / f64::from(fps)).max(cue.words[middle].start)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Whatever the window lists is what the renderer can draw, and exactly one
    /// of them is the default. A list that drifts from `SubtitleTheme::ALL` is
    /// a chooser offering something that cannot be rendered.
    #[test]
    fn the_chooser_offers_every_theme_and_one_default() {
        let listed = themes();
        assert_eq!(listed.len(), SubtitleTheme::ALL.len());
        assert_eq!(listed.iter().filter(|t| t.default).count(), 1);
        for theme in SubtitleTheme::ALL {
            assert!(
                listed.iter().any(|t| t.id == theme.as_str()),
                "{theme} is renderable but not offered"
            );
        }
    }

    #[test]
    fn every_offered_theme_previews() {
        let mut seen: Vec<(&str, Vec<u8>)> = Vec::new();
        for choice in themes() {
            let preview = preview(SAMPLE, choice.id, "bottom", 270, "")
                .unwrap_or_else(|e| panic!("{}: {e}", choice.id));
            assert_eq!((preview.width, preview.height), (480, 270));
            assert_eq!(preview.rgba.len(), 480 * 270 * 4);
            assert!(
                preview.rgba.chunks_exact(4).all(|p| p[3] == 255),
                "{}: the preview must be an opaque frame",
                choice.id
            );
            for (other_id, other_rgba) in &seen {
                assert_ne!(
                    &preview.rgba, other_rgba,
                    "{} and {} preview identically",
                    choice.id, other_id
                );
            }
            seen.push((choice.id, preview.rgba));
        }
    }

    /// D-258. What a preview plays is what the film shows: whole captions, each
    /// with its way in and out, and nothing left up at the end.
    #[test]
    fn a_preview_plays_the_films_own_pictures() {
        let line = "He wasn't weak at all. He hid the power from everyone, and now the whole \
                    academy was about to find out! Nobody in the hall had seen it coming.";
        for choice in themes() {
            let id = choice.id;
            let played =
                motion(line, id, "bottom", 180, "").unwrap_or_else(|e| panic!("{id}: {e}"));
            assert_eq!((played.bare.width, played.bare.height), (320, 180), "{id}");
            assert_eq!(played.bare.rgba.len(), 320 * 180 * 4, "{id}");
            assert!(
                (played.frames as f64) < 6.0 * 30.0,
                "{id}: {}",
                played.frames
            );
            assert!(played.shown.is_sorted_by_key(|one| one.from), "{id}");
            for one in &played.shown {
                let Preview {
                    width,
                    height,
                    rgba,
                } = &one.picture;
                assert_eq!(rgba.len(), (width * height * 4) as usize, "{id}");
            }
            let last = played.shown.last().expect("something is shown");
            assert_eq!(last.picture.width, 0, "{id} ends with a caption up");
            // The photograph alone for a moment, before it starts again.
            assert!(last.from + 15 < played.frames, "{id}");
            // One that comes and goes is on its way in on the first picture there
            // is of it. The rest are there at once.
            let first = (played.shown.iter()).find(|one| one.picture.width > 0);
            let solid = first
                .expect("a caption")
                .picture
                .rgba
                .iter()
                .skip(3)
                .step_by(4);
            let comes = *solid.max().expect("ink") < 160;
            assert_eq!(comes, !choice.comes_and_goes.is_empty(), "{id}");
        }
        let bare = motion(line, "", "bottom", 180, "").expect("the photograph");
        assert!(bare.shown.is_empty());
    }

    /// D-143. Scale is free; shape is not. A preview drawn landscape while the
    /// film is a Short would be wrong about how much of the picture the
    /// caption covers, which is the one thing this chooser is for.
    #[test]
    fn the_preview_is_drawn_in_the_shape_the_film_will_be() {
        for (aspect, want) in [
            ("", (480, 270)),
            ("16:9", (480, 270)),
            ("shorts", (270, 480)),
            ("9:16", (270, 480)),
            ("1:1", (270, 270)),
        ] {
            let drawn = preview(SAMPLE, "boxed", "bottom", 270, aspect)
                .unwrap_or_else(|e| panic!("{aspect:?}: {e}"));
            assert_eq!((drawn.width, drawn.height), want, "{aspect:?}");
        }
        assert!(preview(SAMPLE, "boxed", "bottom", 270, "4:3").is_err());
    }

    /// D-055 in the window: a name that is not a theme is refused with the
    /// list, not substituted with the default.
    #[test]
    fn an_unknown_theme_is_refused_with_the_list() {
        let error = preview(SAMPLE, "clasic", "bottom", 270, "").expect_err("not a theme");
        assert!(error.contains("clasic"), "{error}");
        assert!(
            error.contains("classic"),
            "the message must list them: {error}"
        );

        let error = preview(SAMPLE, "classic", "middle", 270, "").expect_err("not a placement");
        assert!(error.contains("middle"), "{error}");
    }

    /// "No subtitles" is one of the choices, so it has to be one of the
    /// pictures — the bare frame, with nothing burned into it.
    #[test]
    fn no_theme_previews_the_bare_frame() {
        let bare = preview(SAMPLE, "", "bottom", 270, "").expect("previews");
        let boxed = preview(SAMPLE, "boxed", "bottom", 270, "").expect("previews");
        assert_eq!((bare.width, bare.height), (480, 270));
        assert!(
            bare.rgba.chunks_exact(4).all(|p| p[3] == 255),
            "still a frame"
        );
        assert_ne!(bare.rgba, boxed.rgba, "the bare frame has no caption on it");

        // And it is the same photograph the themes are drawn over, so moving
        // between them changes the caption and never the picture.
        assert_eq!(
            &bare.rgba[..480 * 60 * 4],
            &boxed.rgba[..480 * 60 * 4],
            "the stand-in photograph must not change"
        );
    }

    /// D-236: the window previews the project's own first line, and a line of
    /// narration is longer than a subtitle. It is drawn as the film draws it.
    #[test]
    fn a_long_line_is_previewed_as_its_first_subtitle() {
        let first = "उसने काँपते हुए हाथों से दरवाज़ा खोला।";
        let line = format!("{first} सामने वही आदमी खड़ा था जिसे उसने बरसों पहले शहर में छोड़ दिया था।");
        let shown = preview(&line, "recap", "bottom", 270, "").expect("previews");
        let alone = preview(first, "recap", "bottom", 270, "").expect("previews");
        assert_eq!(shown.rgba, alone.rgba);
    }

    /// An empty box on screen is a request for the sample, not for a blank
    /// preview that makes the theme look broken.
    #[test]
    fn empty_text_falls_back_to_the_sample() {
        let blank = preview("   ", "boxed", "bottom", 270, "").expect("previews");
        let sample = preview(SAMPLE, "boxed", "bottom", 270, "").expect("previews");
        assert_eq!(blank.rgba, sample.rgba);
    }
}
