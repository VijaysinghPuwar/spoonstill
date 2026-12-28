//! Rough timings for the caption rasterizer. `--ignored`, like the live TTS
//! suite: it measures rather than asserts.
use std::time::Instant;

use spoonstill_core::captions::{Placement, SubtitleSpec, SubtitleTheme};
use spoonstill_core::{Aspect, OutputSpec};
use spoonstill_media::caption::{cut, pictures, render_cue};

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
/// Every picture the renderer draws for it, so it is the work of a real scene
/// and not of one word: `reveal` draws a picture for each frame a word pops,
/// `karaoke` one for each word, and a look that pops out one for each frame of
/// that too.
#[test]
#[ignore]
fn how_long_does_a_word_timed_scene_take() {
    const FPS: u32 = 30;
    const SECONDS: f64 = 6.5;
    println!("\n  size    theme      ms/scene  pictures  ms/picture");
    for (name, edge) in [("720p", 720u32), ("1080p", 1080), ("4K", 2160)] {
        let out = OutputSpec::new(Aspect::Landscape16x9, edge, FPS).unwrap();
        for theme in SubtitleTheme::ALL {
            if theme.highlight().is_none() {
                continue;
            }
            let spec = SubtitleSpec {
                theme,
                placement: Placement::Bottom,
                lift: 0.0,
                cues: cut(LINE, SECONDS, theme, out, None, None).cues,
            };
            let draw_scene = || {
                let drawn = pictures(&spec, u64::MAX, out);
                drawn.iter().filter(|(_, image)| image.is_some()).count()
            };
            // warm the font cache
            let drawn = draw_scene();
            let n = 3;
            let t = Instant::now();
            for _ in 0..n {
                draw_scene();
            }
            let ms = t.elapsed().as_secs_f64() * 1000.0 / f64::from(n);
            #[allow(clippy::cast_precision_loss)]
            let each = ms / drawn.max(1) as f64;
            println!(
                "  {name:6}  {:9} {ms:9.1}  {drawn:8}  {each:10.2}",
                format!("{theme:?}")
            );
        }
    }
}
