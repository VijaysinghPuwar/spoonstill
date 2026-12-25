//! Rough timings for the caption rasterizer. `--ignored`, like the live TTS
//! suite: it measures rather than asserts.
use std::collections::HashSet;
use std::time::Instant;

use spoonstill_core::captions::{Placement, SubtitleTheme, drawn_words};
use spoonstill_core::{Aspect, OutputSpec};
use spoonstill_media::caption::{cut, render_cue, render_words};

const LINE: &str = "And talent mattered even more than strength. Those born with \
                    high aptitude cultivated smoothly and rose fast.";

#[test]
#[ignore]
fn how_long_does_a_cue_take() {
    println!("\n  size    theme     ms/cue   band px      RGBA");
    for (name, edge) in [("720p", 720u32), ("1080p", 1080), ("4K", 2160)] {
        let out = OutputSpec::new(Aspect::Landscape16x9, edge, 30).unwrap();
        for theme in SubtitleTheme::ALL {
            // warm the font cache
            let _ = render_cue(LINE, theme, Placement::Bottom, out);
            let n = 10;
            let t = Instant::now();
            let mut bytes = 0;
            for _ in 0..n {
                let img = render_cue(LINE, theme, Placement::Bottom, out);
                bytes = img.canvas.bytes().len();
            }
            let ms = t.elapsed().as_secs_f64() * 1000.0 / f64::from(n);
            let img = render_cue(LINE, theme, Placement::Bottom, out);
            println!(
                "  {name:6}  {:9} {ms:6.1}   {}x{:<5}  {:5} KB",
                format!("{theme:?}"),
                img.canvas.width(),
                img.canvas.height(),
                bytes / 1024
            );
        }
    }
}

/// What one narrated scene costs in a look that follows the voice: every
/// different picture its cues need, drawn once, as the scene renderer does.
///
/// Counted frame by frame through the same public pieces the renderer uses,
/// so it is the work of a real scene and not of one word: `reveal` draws a
/// picture for each frame a word pops, `karaoke` one for each word.
#[test]
#[ignore]
fn how_long_does_a_word_timed_scene_take() {
    const FPS: u32 = 30;
    const SECONDS: f64 = 6.5;
    println!("\n  size    theme      ms/scene  pictures  ms/picture");
    for (name, edge) in [("720p", 720u32), ("1080p", 1080), ("4K", 2160)] {
        let out = OutputSpec::new(Aspect::Landscape16x9, edge, FPS).unwrap();
        for theme in SubtitleTheme::ALL {
            let Some(highlight) = theme.highlight() else {
                continue;
            };
            let lights = highlight.lights(theme.style().fill);
            let cues = cut(LINE, SECONDS, theme, out, None, None).cues;
            let draw_scene = || {
                let mut drawn: HashSet<(usize, Option<usize>, u64)> = HashSet::new();
                for frame in 0..(SECONDS * f64::from(FPS)) as u32 {
                    let now = f64::from(frame) / f64::from(FPS);
                    let Some((index, cue)) = cues
                        .iter()
                        .enumerate()
                        .find(|(_, cue)| now >= cue.start && now < cue.end)
                    else {
                        continue;
                    };
                    let lit =
                        lights.then(|| cue.words.iter().rposition(|w| w.start <= now).unwrap_or(0));
                    let since = match (highlight.reveal, lit) {
                        (true, Some(newest)) => cue.words[newest].start.max(cue.start),
                        _ => cue.start,
                    };
                    let scale = highlight.pop(now - since);
                    if drawn.insert((index, lit, scale.to_bits())) {
                        let _ = render_words(
                            &drawn_words(cue, &highlight),
                            lit,
                            scale,
                            theme,
                            Placement::Bottom,
                            out,
                        );
                    }
                }
                drawn.len()
            };
            // warm the font cache
            let pictures = draw_scene();
            let n = 3;
            let t = Instant::now();
            for _ in 0..n {
                draw_scene();
            }
            let ms = t.elapsed().as_secs_f64() * 1000.0 / f64::from(n);
            #[allow(clippy::cast_precision_loss)]
            let each = ms / pictures.max(1) as f64;
            println!(
                "  {name:6}  {:9} {ms:9.1}  {pictures:8}  {each:10.2}",
                format!("{theme:?}")
            );
        }
    }
}
