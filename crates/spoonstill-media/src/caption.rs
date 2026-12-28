//! Drawing a caption: text, outline, shadow and backdrop into RGBA pixels (D-106).
//!
//! # Why this exists at all
//!
//! FFmpeg can burn subtitles two ways, and this machine's FFmpeg can do
//! neither. Homebrew core split the formula: `brew install ffmpeg` — what
//! `README.md`, `still doctor --install` and D-105's Install button all reach
//! for — now yields a slim build with no `libass` and no `libfreetype`, so
//! there is no `subtitles` filter and no `drawtext` filter. Measured here on
//! 2026-08-29 against ffmpeg 8.0.1: `No such filter: 'drawtext'`.
//!
//! So we draw the pixels and hand FFmpeg an `overlay`, which is a core filter
//! present in every build there is. The cost is this module. The benefit is
//! that subtitles work on the FFmpeg the operator already has, which is the
//! difference between a feature and a feature request.
//!
//! # What comes out
//!
//! One [`CaptionImage`] per cue: a straight (non-premultiplied) RGBA band the
//! full width of the frame, plus the `y` it is overlaid at. Full width because
//! it makes the filter-graph half trivial — every overlay is at `x=0` — and
//! because [`spoonstill_core::captions::Backdrop::Band`] needs it anyway.
//!
//! # Order of operations, which is the whole design
//!
//! ```text
//! wrap to the frame  ->  shrink if it still will not fit
//!   -> shadow   (cast by the backdrop if there is one, by the text if not)
//!     -> backdrop
//!       -> outline   (the glyph mask, dilated)
//!         -> fill
//! ```
//!
//! The shadow rule is the one worth knowing: a theme with a plate wants the
//! plate to lift off the photograph, and a theme without one wants the letters
//! to. Casting both would be a drop shadow on a drop shadow.

use std::ops::Range;

use spoonstill_core::OutputSpec;
use spoonstill_core::captions::{
    self, After, Backdrop, Cue, DrawnWord, Measure, Placement, Pose, Rgba, SpokenWord,
    SubtitleSpec, SubtitleTheme, ThemeStyle, Timed, Weight,
};
use spoonstill_core::phrase::{Script, Widths};
use spoonstill_core::speech::Speech;

/// The three bundled weights, embedded rather than looked up on the machine.
///
/// A system font would make a theme mean something different on macOS than on
/// Windows, and would make the rendered film depend on what the operator has
/// installed — which is the opposite of every other thing in this program,
/// where the output is a function of the inputs and nothing else (D-077).
///
/// Inter, SIL Open Font License 1.1. The licence travels with the files, in
/// `assets/fonts/LICENSE-Inter.txt`.
const REGULAR: &[u8] = include_bytes!("../assets/fonts/Inter-Regular.ttf");
const SEMIBOLD: &[u8] = include_bytes!("../assets/fonts/Inter-SemiBold.ttf");
const BOLD: &[u8] = include_bytes!("../assets/fonts/Inter-Bold.ttf");

/// Devanagari, which Inter does not draw at all (D-157).
///
/// A Hindi caption used to come out as one of Inter's `.notdef` glyphs per
/// character — and Inter's `.notdef` is a box with the words **NO GLYPH** in
/// it, so a line of Hindi rendered as a row of little warning labels. The
/// operator's own report is the clearest statement of the defect there is.
///
/// Noto Sans Devanagari, SIL Open Font License 1.1, in the same three weights
/// as Inter so a theme means one thing whatever it is asked to draw. The
/// licence travels with the files, in
/// `assets/fonts/LICENSE-NotoSansDevanagari.txt`, and is named in
/// `THIRD-PARTY-NOTICES.md` like Inter's (D-124).
const DEVA_REGULAR: &[u8] = include_bytes!("../assets/fonts/NotoSansDevanagari-Regular.ttf");
const DEVA_SEMIBOLD: &[u8] = include_bytes!("../assets/fonts/NotoSansDevanagari-SemiBold.ttf");
const DEVA_BOLD: &[u8] = include_bytes!("../assets/fonts/NotoSansDevanagari-Bold.ttf");

/// Montserrat ExtraBold, the `recap` theme's face (D-208), SIL Open Font
/// License 1.1. The licence travels with the file, in
/// `assets/fonts/LICENSE-Montserrat.txt`, and is named in
/// `THIRD-PARTY-NOTICES.md` (D-124).
///
/// It is *in front of* Inter Bold, not instead of it: Montserrat has no Greek,
/// so a Greek word in a `recap` caption falls through to Inter rather than to a
/// `.notdef` box, and [`undrawable`] stays true for every theme at once.
const HEAVY: &[u8] = include_bytes!("../assets/fonts/Montserrat-ExtraBold.ttf");

/// Genre display faces — Fraunces (SemiBold Soft and Black Soft), Bebas Neue,
/// Orbitron, Bangers and Noto Sans Black — all SIL Open Font License 1.1,
/// each placed in front of Inter and Noto Sans Devanagari so every character
/// Inter or Noto can draw stays covered.
const FRAUNCES_SEMIBOLD: &[u8] = include_bytes!("../assets/fonts/Fraunces-SemiBoldSoft.ttf");
const FRAUNCES_BLACK: &[u8] = include_bytes!("../assets/fonts/Fraunces-BlackSoft.ttf");
const BEBAS_NEUE: &[u8] = include_bytes!("../assets/fonts/BebasNeue.ttf");
const ORBITRON: &[u8] = include_bytes!("../assets/fonts/Orbitron.ttf");
const BANGERS: &[u8] = include_bytes!("../assets/fonts/Bangers.ttf");
const NOTO_BLACK: &[u8] = include_bytes!("../assets/fonts/NotoSans-Black.ttf");

/// Smallest the type may be shrunk to when a cue will not fit in
/// [`ThemeStyle::max_lines`], as a fraction of the theme's own size.
///
/// Below this the caption stops being the theme the operator chose. A cue that
/// still will not fit at this size is allowed its extra line instead — an
/// overflowing caption is a design that slipped, a truncated one is a sentence
/// the viewer never got.
const MIN_SHRINK: f64 = 0.62;

/// A rectangle of straight (non-premultiplied) RGBA.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Canvas {
    width: u32,
    height: u32,
    /// `width * height * 4` bytes, row-major, R G B A.
    pixels: Vec<u8>,
}

impl Canvas {
    /// A fully transparent canvas.
    #[must_use]
    pub fn new(width: u32, height: u32) -> Self {
        Canvas {
            width,
            height,
            pixels: vec![0; (width as usize) * (height as usize) * 4],
        }
    }

    /// Width in pixels.
    #[must_use]
    pub const fn width(&self) -> u32 {
        self.width
    }

    /// Height in pixels.
    #[must_use]
    pub const fn height(&self) -> u32 {
        self.height
    }

    /// The raw RGBA bytes, as FFmpeg's `rawvideo` demuxer wants them.
    #[must_use]
    pub fn bytes(&self) -> &[u8] {
        &self.pixels
    }

    /// Consume the canvas for its bytes.
    #[must_use]
    pub fn into_bytes(self) -> Vec<u8> {
        self.pixels
    }

    /// The pixel at `(x, y)`, or transparent black outside.
    #[must_use]
    pub fn pixel(&self, x: u32, y: u32) -> Rgba {
        if x >= self.width || y >= self.height {
            return Rgba::NONE;
        }
        let i = ((y as usize) * (self.width as usize) + (x as usize)) * 4;
        Rgba::new(
            self.pixels[i],
            self.pixels[i + 1],
            self.pixels[i + 2],
            self.pixels[i + 3],
        )
    }

    /// Composite `colour` over the pixel at `(x, y)`, scaled by `coverage`.
    fn blend(&mut self, x: u32, y: u32, colour: Rgba, coverage: u8) {
        if x < self.width && y < self.height {
            let at = (y as usize) * (self.width as usize) + (x as usize);
            blend(
                &mut self.pixels.as_chunks_mut::<4>().0[at],
                colour,
                coverage,
            );
        }
    }
}

/// One cue, drawn, and where it belongs on the frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CaptionImage {
    /// The pixels. Always the full frame width.
    pub canvas: Canvas,
    /// Where the top of the band sits on the frame. `x` is always zero.
    pub y: u32,
}

/// An 8-bit coverage mask — one channel, the shape of something.
#[derive(Debug, Clone)]
struct Mask {
    width: usize,
    height: usize,
    a: Vec<u8>,
}

/// Box blur passes in a drop shadow, and therefore the shadow's reach.
///
/// Three passes of radius `r` spread `3r`, so this is both how the shadow is
/// built and how much room the canvas has to reserve for it. One constant
/// rather than a `3` in the blur and a `2` in the margin, because that
/// disagreement is exactly what D-117 was.
const SHADOW_BLUR_PASSES: usize = 3;

impl Mask {
    fn new(width: usize, height: usize) -> Self {
        Mask {
            width,
            height,
            a: vec![0; width * height],
        }
    }

    /// Take the maximum of what is there and what is being drawn.
    ///
    /// Maximum rather than addition: two glyphs whose antialiased edges touch
    /// must not sum to a bright seam between them.
    fn raise(&mut self, x: usize, y: usize, value: u8) {
        if x < self.width && y < self.height {
            let slot = &mut self.a[y * self.width + x];
            *slot = (*slot).max(value);
        }
    }

    /// Grow the shape by `radius` pixels in every direction.
    ///
    /// A disc, not a square. A square dilation is separable and twice as fast,
    /// and it puts a visible corner on the outside of every `o` — which is
    /// exactly the sort of thing that reads as "cheap" without the viewer being
    /// able to say why.
    fn dilate(&self, radius: usize) -> Mask {
        if radius == 0 {
            return self.clone();
        }

        // A disc is the union of its rows, and each row is an interval (D-130):
        // growing by the disc is the maximum, over each row offset, of growing
        // sideways by that row's half-width.
        //
        // The intervals nest, narrowest at the disc's top and bottom, so one
        // row of ink is widened a pixel at a time and raised into the rows it
        // reaches as each width comes up (D-247). Every step is the larger of
        // two rows of bytes, which is one instruction for sixteen pixels where
        // the sliding window this replaced took a dozen for one: `reveal`
        // spent half of its time here.
        let half = |dy: usize| {
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            let half = ((radius * radius - dy * dy) as f64).sqrt().floor() as usize;
            half
        };
        let width = self.width;
        let mut out = Mask::new(width, self.height);
        let mut wide = vec![0u8; width];
        for y in 0..self.height {
            let row = &self.a[y * width..][..width];
            if row.iter().all(|a| *a == 0) {
                continue;
            }
            wide.copy_from_slice(row);
            let mut reached = 0;
            for dy in (0..=radius).rev() {
                for by in reached + 1..=half(dy) {
                    if by < width {
                        raise_all(&mut wide[by..], &row[..width - by]);
                        raise_all(&mut wide[..width - by], &row[by..]);
                    }
                }
                reached = half(dy);
                let above = y.checked_sub(dy);
                let below = (dy > 0 && y + dy < self.height).then_some(y + dy);
                for target in above.into_iter().chain(below) {
                    raise_all(&mut out.a[target * width..][..width], &wide);
                }
            }
        }
        out
    }

    /// Widen the shape by `spread`, offset it down and to the right, then
    /// soften it.
    ///
    /// [`SHADOW_BLUR_PASSES`] box blurs, which is the standard cheap
    /// approximation of a Gaussian and is indistinguishable from one at the
    /// radii a drop shadow uses.
    fn shadow(&self, spread: usize, offset: usize, blur: usize) -> Mask {
        let widened = (spread > 0).then(|| self.dilate(spread));
        let caster = widened.as_ref().unwrap_or(self);
        let mut out = Mask::new(self.width, self.height);
        let kept = self.width.saturating_sub(offset);
        for y in offset..self.height {
            let from = &caster.a[(y - offset) * self.width..][..kept];
            out.a[y * self.width..][self.width - kept..][..kept].copy_from_slice(from);
        }
        for _ in 0..SHADOW_BLUR_PASSES {
            if blur > 0 {
                out = out.box_blur(blur);
            }
        }
        out
    }

    /// One separable box blur of the given radius, on a running sum (D-130).
    ///
    /// Separable already — a horizontal pass then a vertical one — but each
    /// pass re-added all `2r+1` samples for every pixel, so a pass was
    /// `O(area * r)` and the three of a shadow were `O(area * r)` again. A box
    /// blur does not need that: consecutive windows differ by one sample at
    /// each end, so the sum carries across and a pass becomes `O(area)`.
    ///
    /// Measured on the theme it matters most to, `card` at 4K, whose shadow
    /// radius is the largest any theme asks for: 245 ms a cue before, and the
    /// dilation fix alone did nothing for it because the blur was the cost.
    ///
    /// **The edges keep their old behaviour deliberately.** Samples off the
    /// end count as zero and the divisor stays `2r+1`, so a shadow fades into
    /// the border exactly as it did. That is not obviously the *best* rule, but
    /// changing it would change every rendered frame, and this is a
    /// performance decision — a test asserts the output is byte-identical.
    fn box_blur(&self, radius: usize) -> Mask {
        let (width, height) = (self.width, self.height);
        let span = (radius * 2 + 1) as u32;

        let mut mid = Mask::new(width, height);
        // An empty row blurs to an empty row, and a caption has plenty: the
        // room its shadow needs above and below the letters (D-247).
        let mut inked = vec![false; height];
        let rows = self.a.chunks_exact(width.max(1));
        let blurred = mid.a.chunks_exact_mut(width.max(1));
        for ((row, blurred), inked) in rows.zip(blurred).zip(&mut inked) {
            *inked = row.iter().any(|a| *a > 0);
            if !*inked {
                continue;
            }
            // The window for x = 0 reaches from -r to +r; everything left of
            // the mask is zero, so it starts as the first r+1 samples.
            let mut sum: u32 = row.iter().take(radius + 1).map(|a| u32::from(*a)).sum();
            for (x, to) in blurred.iter_mut().enumerate() {
                *to = u8::try_from(sum / span).unwrap_or(255);
                // Slide: the sample entering on the right, the one leaving on
                // the left. Both are zero when they fall outside.
                sum += row.get(x + radius + 1).map_or(0, |a| u32::from(*a));
                if x >= radius {
                    sum -= u32::from(row[x - radius]);
                }
            }
        }

        // Down the columns, a whole row of sums at a time, so that this pass
        // reads and writes along rows as the memory is laid out.
        let mut out = Mask::new(width, height);
        let mut sums = vec![0u32; width];
        let slide = |sums: &mut [u32], y: usize, by: fn(u32, u32) -> u32| {
            if y < height && inked[y] {
                for (sum, a) in sums.iter_mut().zip(&mid.a[y * width..][..width]) {
                    *sum = by(*sum, u32::from(*a));
                }
            }
        };
        for y in 0..radius {
            slide(&mut sums, y, |sum, a| sum + a);
        }
        // `(sum + ½) / span` in floating point, the fraction cut off, is the
        // whole-number division: a sum is a whole number, so its true quotient
        // is never nearer than half a `span`th to the next one up, thousands
        // of times what the rounding can move it.
        let share = 1.0 / span as f32;
        for y in 0..height {
            slide(&mut sums, y + radius, |sum, a| sum + a);
            for (to, sum) in out.a[y * width..][..width].iter_mut().zip(&sums) {
                #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                {
                    *to = ((*sum as f32 + 0.5) * share) as u8;
                }
            }
            if y >= radius {
                slide(&mut sums, y - radius, |sum, a| sum - a);
            }
        }
        out
    }

    /// Paint the whole mask onto a canvas in one colour.
    fn paint(&self, canvas: &mut Canvas, colour: Rgba) {
        if !colour.is_visible() || self.width == 0 {
            return;
        }
        let onto = canvas.pixels.chunks_exact_mut(self.width * 4);
        for (row, line) in self.a.chunks_exact(self.width).zip(onto) {
            for (coverage, pixel) in row.iter().zip(line.as_chunks_mut::<4>().0) {
                if *coverage > 0 {
                    blend(pixel, colour, *coverage);
                }
            }
        }
    }
}

/// The larger of two rows, byte by byte, kept in the first.
fn raise_all(row: &mut [u8], other: &[u8]) {
    for (to, from) in row.iter_mut().zip(other) {
        *to = (*to).max(*from);
    }
}

/// Composite `colour` over one pixel, scaled by `coverage`.
///
/// Source-over on straight alpha. Written out rather than reached for from a
/// crate because it is a dozen lines and because getting premultiplication
/// wrong here would show up as a dark halo around every letter — the kind of
/// defect that survives review by looking like antialiasing.
fn blend(pixel: &mut [u8; 4], colour: Rgba, coverage: u8) {
    let sa = u32::from(colour.a) * u32::from(coverage) / 255;
    if sa == 0 {
        return;
    }
    let da = u32::from(pixel[3]);
    // Onto nothing, or covering everything, the colour is simply what is there
    // — and nearly every pixel of a caption is one or the other (D-247). It is
    // what the arithmetic below comes to, without its three divisions.
    if da == 0 || sa == 255 {
        #[allow(clippy::cast_possible_truncation)]
        {
            *pixel = [colour.r, colour.g, colour.b, sa as u8];
        }
        return;
    }
    // out_a = sa + da*(1-sa)
    let out_a = sa + da * (255 - sa) / 255;
    for (to, from) in pixel.iter_mut().zip([colour.r, colour.g, colour.b]) {
        // Rounded rather than truncated, so a long chain of blends does not
        // drift dark.
        let num = u32::from(from) * sa * 255 + u32::from(*to) * da * (255 - sa);
        *to = u8::try_from((num / 255 + out_a / 2) / out_a).unwrap_or(255);
    }
    pixel[3] = u8::try_from(out_a).unwrap_or(255);
}

/// One bundled face, seen by both the rasterizer and the shaper.
///
/// The same bytes, read twice for two different questions: fontdue answers
/// *what does glyph N look like at this size*, harfrust answers *which glyphs,
/// in what order, at what offsets* — which for Devanagari is not the same
/// question as "one glyph per character" (D-157).
struct Face {
    /// Draws a glyph. Asked by **index**, so shaped output can be drawn.
    outlines: fontdue::Font,
    /// The same bytes as `outlines`, read by the shaper's font library.
    font: harfrust::FontRef<'static>,
    /// The shaper's parsed tables. A `Shaper` borrows this and the `FontRef`
    /// together, so it is built per call rather than stored — the caches that
    /// cost anything to build live in here, and shaped runs are cached above
    /// this anyway.
    tables: harfrust::ShaperData,
    /// Whether a run in this face is shaped before it is drawn.
    ///
    /// Latin is laid out one character at a time, exactly as it was before any
    /// of this existed, so every caption in every film already rendered comes
    /// out byte for byte the same. Devanagari cannot be: `स` + `्` + `त` is one
    /// conjunct glyph, and `ि` is drawn to the *left* of the consonant it
    /// follows in the text. Turning shaping on for Inter too would be one code
    /// path instead of two and would move every caption ever burned in, which
    /// is not a trade to make for tidiness (D-118's reasoning, D-153's).
    shaped: bool,
    /// The font's own coordinate system, which shaped advances are in.
    units_per_em: f32,
}

impl Face {
    fn parse(bytes: &'static [u8], shaped: bool) -> Face {
        // The bytes are `include_bytes!`d from this crate's own assets, so a
        // parse failure is a corrupt checkout, not an operator's input. There
        // is no useful recovery and no caller who could act on the error.
        let damaged = "a bundled font must parse; the checkout is damaged if it does not";
        let outlines =
            fontdue::Font::from_bytes(bytes, fontdue::FontSettings::default()).expect(damaged);
        let font = harfrust::FontRef::from_index(bytes, 0).expect(damaged);
        let tables = harfrust::ShaperData::new(&font);
        let units_per_em = outlines.units_per_em();
        Face {
            outlines,
            font,
            tables,
            shaped,
            units_per_em,
        }
    }

    fn has(&self, ch: char) -> bool {
        self.outlines.lookup_glyph_index(ch) != 0
    }
}

/// The faces one weight draws with, in the order they are tried.
///
/// Parsing a 320 KB TTF is not free, and `render_cue` is called once per cue —
/// several times per scene, five hundred scenes at the design point. Parsing
/// per cue cost measured seconds across a hundred-scene film. These never
/// change, so each stack is parsed at most once.
fn faces(weight: Weight) -> &'static [Face] {
    use std::sync::OnceLock;
    static FACES: [OnceLock<Vec<Face>>; 10] = [
        OnceLock::new(),
        OnceLock::new(),
        OnceLock::new(),
        OnceLock::new(),
        OnceLock::new(),
        OnceLock::new(),
        OnceLock::new(),
        OnceLock::new(),
        OnceLock::new(),
        OnceLock::new(),
    ];

    match weight {
        Weight::Regular => FACES[0]
            .get_or_init(|| vec![Face::parse(REGULAR, false), Face::parse(DEVA_REGULAR, true)]),
        Weight::SemiBold => FACES[1].get_or_init(|| {
            vec![
                Face::parse(SEMIBOLD, false),
                Face::parse(DEVA_SEMIBOLD, true),
            ]
        }),
        Weight::Bold => {
            FACES[2].get_or_init(|| vec![Face::parse(BOLD, false), Face::parse(DEVA_BOLD, true)])
        }
        Weight::Heavy => FACES[3].get_or_init(|| {
            vec![
                Face::parse(HEAVY, false),
                Face::parse(BOLD, false),
                Face::parse(DEVA_BOLD, true),
            ]
        }),
        Weight::Serif => FACES[4].get_or_init(|| {
            vec![
                Face::parse(FRAUNCES_SEMIBOLD, false),
                Face::parse(SEMIBOLD, false),
                Face::parse(DEVA_SEMIBOLD, true),
            ]
        }),
        Weight::SerifBlack => FACES[5].get_or_init(|| {
            vec![
                Face::parse(FRAUNCES_BLACK, false),
                Face::parse(BOLD, false),
                Face::parse(DEVA_BOLD, true),
            ]
        }),
        Weight::Condensed => FACES[6].get_or_init(|| {
            vec![
                Face::parse(BEBAS_NEUE, false),
                Face::parse(BOLD, false),
                Face::parse(DEVA_BOLD, true),
            ]
        }),
        Weight::Tech => FACES[7].get_or_init(|| {
            vec![
                Face::parse(ORBITRON, false),
                Face::parse(SEMIBOLD, false),
                Face::parse(DEVA_SEMIBOLD, true),
            ]
        }),
        Weight::Comic => FACES[8].get_or_init(|| {
            vec![
                Face::parse(BANGERS, false),
                Face::parse(BOLD, false),
                Face::parse(DEVA_BOLD, true),
            ]
        }),
        Weight::Humanist => FACES[9].get_or_init(|| {
            vec![
                Face::parse(NOTO_BLACK, false),
                Face::parse(BOLD, false),
                Face::parse(DEVA_BOLD, true),
            ]
        }),
    }
}

/// Every character in `text` that no bundled face can draw (D-157).
///
/// What the caller does with this is tell the operator. Drawing a row of
/// `.notdef` boxes and saying nothing is the defect this whole decision is
/// about; drawing them *and naming the characters* at least ends with somebody
/// able to act. Returned in first-seen order, deduplicated, because one
/// unsupported script produces the same handful of characters hundreds of
/// times and a list of hundreds is a list nobody reads (D-145).
#[must_use]
pub fn undrawable(text: &str) -> Vec<char> {
    let faces = faces(Weight::Regular);
    let mut seen = Vec::new();
    for ch in text.chars() {
        // A character with no visible form of its own is not missing: a space
        // draws nothing wherever it comes from, and a zero-width joiner is an
        // instruction to the shaper rather than a mark on the frame.
        if ch.is_whitespace() || ch.is_control() || matches!(ch, '\u{200b}'..='\u{200f}') {
            continue;
        }
        if faces.iter().any(|f| f.has(ch)) || seen.contains(&ch) {
            continue;
        }
        seen.push(ch);
    }
    seen
}

/// One glyph as the shaper placed it, in font units.
///
/// Font units rather than pixels because [`balance`] bisects: the same run is
/// measured at a dozen widths and, in the shrink loop, at several sizes.
/// Shaping does not depend on the size, so it is done once and scaled.
#[derive(Clone, Copy)]
struct Placed {
    glyph: u16,
    x_advance: f32,
    x_offset: f32,
    y_offset: f32,
}

/// One face's shaped runs, kept for as long as the cue is being laid out.
///
/// `Rc` rather than a clone per lookup: [`balance`] bisects, so the same word
/// is asked for a dozen times while the width moves, and the answer does not
/// change with the width.
type ShapedRuns =
    std::cell::RefCell<std::collections::HashMap<(usize, String), std::rc::Rc<Vec<Placed>>>>;

/// A weight, plus the measurements taken from it so far.
///
/// The cache is what makes [`balance`] affordable. Bisecting for the narrowest
/// width that holds the same number of lines re-wraps the same words a dozen
/// times, and every wrap measures every candidate line — so one two-line
/// caption asked fontdue for the same glyph's advance some hundreds of times.
/// Keyed by `(char, px)` because the shrink loop changes `px`.
struct Fonts {
    faces: &'static [Face],
    /// Extra tracking between adjacent unshaped glyphs, as a share of `px`.
    tracking: f32,
    /// The least a space may advance, as a share of `px`; `0.0` for the
    /// font's own ([`ThemeStyle::word_gap`]).
    word_gap: f32,
    advance: std::cell::RefCell<std::collections::HashMap<(usize, char, u32), f32>>,
    kern: std::cell::RefCell<std::collections::HashMap<(usize, char, char, u32), f32>>,
    /// Shaped runs, keyed by face and text. Not by size — see [`Placed`].
    shaped: ShapedRuns,
}

/// A maximal span of one line drawn by one face.
struct Run {
    face: usize,
    at: std::ops::Range<usize>,
}

impl Fonts {
    #[cfg(test)]
    fn for_weight(weight: Weight) -> Fonts {
        Self::with_tracking(weight, 0.0)
    }

    fn for_style(style: &ThemeStyle) -> Fonts {
        Self::spaced(style.weight, style.tracking as f32, style.word_gap as f32)
    }

    #[cfg(test)]
    fn with_tracking(weight: Weight, tracking: f32) -> Fonts {
        Self::spaced(weight, tracking, 0.0)
    }

    fn spaced(weight: Weight, tracking: f32, word_gap: f32) -> Fonts {
        let positive = |value: f32| {
            if value.is_finite() && value > 0.0 {
                value
            } else {
                0.0
            }
        };
        Fonts {
            faces: faces(weight),
            tracking: positive(tracking),
            word_gap: positive(word_gap),
            advance: std::cell::RefCell::new(std::collections::HashMap::new()),
            kern: std::cell::RefCell::new(std::collections::HashMap::new()),
            shaped: std::cell::RefCell::new(std::collections::HashMap::new()),
        }
    }

    /// Which face draws `ch`: the first that has it, else the primary.
    ///
    /// A character nothing has still goes to face 0, whose `.notdef` is what
    /// gets drawn — the same box as before, now reported by [`undrawable`]
    /// rather than left to be discovered on the finished film.
    fn face_for(&self, ch: char) -> usize {
        self.faces
            .iter()
            .position(|f| f.has(ch))
            .unwrap_or_default()
    }

    /// Split a line into maximal spans sharing one face.
    ///
    /// A space is drawn by the primary face wherever it appears, so a Hindi
    /// sentence is one run per word. That is deliberate: it keeps word spacing
    /// identical whatever the words are, and it makes the shaping cache key a
    /// word rather than a whole line, which is what makes re-wrapping cheap.
    fn runs(&self, line: &str) -> Vec<Run> {
        let mut runs: Vec<Run> = Vec::new();
        for (at, ch) in line.char_indices() {
            let face = self.face_for(ch);
            match runs.last_mut() {
                Some(run) if run.face == face => run.at.end = at + ch.len_utf8(),
                _ => runs.push(Run {
                    face,
                    at: at..at + ch.len_utf8(),
                }),
            }
        }
        runs
    }

    fn advance_of(&self, face: usize, ch: char, px: f32) -> f32 {
        *self
            .advance
            .borrow_mut()
            .entry((face, ch, px.to_bits()))
            .or_insert_with(|| self.faces[face].outlines.metrics(ch, px).advance_width)
    }

    fn kern_between(&self, face: usize, left: char, right: char, px: f32) -> f32 {
        *self
            .kern
            .borrow_mut()
            .entry((face, left, right, px.to_bits()))
            .or_insert_with(|| {
                self.faces[face]
                    .outlines
                    .horizontal_kern(left, right, px)
                    .unwrap_or(0.0)
            })
    }

    /// Shape one run, once, in font units.
    fn shape(&self, face: usize, text: &str) -> std::rc::Rc<Vec<Placed>> {
        if let Some(done) = self.shaped.borrow().get(&(face, text.to_owned())) {
            return std::rc::Rc::clone(done);
        }
        let mut buffer = harfrust::UnicodeBuffer::new();
        buffer.push_str(text);
        // The script and the direction are read out of the characters
        // themselves — nothing above this has to know what language a caption
        // is in, which is the whole point (D-157).
        buffer.guess_segment_properties();
        let shaper = self.faces[face]
            .tables
            .shaper(&self.faces[face].font)
            .build();
        let output = shaper.shape(buffer, harfrust::ShapeOptions::default());

        let placed: Vec<Placed> = output
            .glyph_infos()
            .iter()
            .zip(output.glyph_positions())
            .map(|(info, pos)| Placed {
                glyph: u16::try_from(info.glyph_id).unwrap_or(0),
                x_advance: pos.x_advance as f32,
                x_offset: pos.x_offset as f32,
                y_offset: pos.y_offset as f32,
            })
            .collect();
        let placed = std::rc::Rc::new(placed);
        self.shaped
            .borrow_mut()
            .insert((face, text.to_owned()), std::rc::Rc::clone(&placed));
        placed
    }

    fn scale(&self, face: usize, px: f32) -> f32 {
        px / self.faces[face].units_per_em
    }

    /// What `ch` advances the pen by, given what its face says: a space is
    /// never narrower than the theme's [`ThemeStyle::word_gap`].
    fn advance_with_gap(&self, ch: char, px: f32, advance: f32) -> f32 {
        if ch == ' ' && self.word_gap > 0.0 {
            advance.max(self.word_gap * px)
        } else {
            advance
        }
    }

    /// Advance width of one run at `px`.
    fn measure_run(&self, run: &Run, line: &str, px: f32) -> f32 {
        let text = &line[run.at.clone()];
        if self.faces[run.face].shaped {
            let scale = self.scale(run.face, px);
            return self
                .shape(run.face, text)
                .iter()
                .map(|g| g.x_advance * scale)
                .sum();
        }
        let step = if self.tracking > 0.0 {
            self.tracking * px
        } else {
            0.0
        };
        let mut width = 0.0;
        let mut previous: Option<char> = None;
        for ch in text.chars() {
            if let Some(p) = previous {
                width += self.kern_between(run.face, p, ch, px);
                if step > 0.0 {
                    width += step;
                }
            }
            width += self.advance_with_gap(ch, px, self.advance_of(run.face, ch, px));
            previous = Some(ch);
        }
        width
    }

    /// Advance width of one line at `px`, kerning included.
    fn measure(&self, line: &str, px: f32) -> f32 {
        self.runs(line)
            .iter()
            .map(|run| self.measure_run(run, line, px))
            .sum()
    }

    /// Ascent and descent tall enough for every face these lines use.
    ///
    /// Taken from the faces actually drawn with, not from all of them: a Latin
    /// caption keeps Inter's metrics exactly, so its band is the height it has
    /// always been. A Devanagari one gets Noto's, which is taller — and has to
    /// be, or the matras above the headline are cut off against the top of the
    /// canvas, which is the same defect D-117 fixed for a shadow.
    fn line_metrics(&self, lines: &[String], px: f32) -> (f32, f32) {
        let mut used: Vec<usize> = Vec::new();
        for line in lines {
            for run in self.runs(line) {
                if !used.contains(&run.face) {
                    used.push(run.face);
                }
            }
        }
        if used.is_empty() {
            used.push(0);
        }
        let mut ascent: f32 = 0.0;
        let mut descent: f32 = 0.0;
        for face in used {
            let metrics = self.faces[face]
                .outlines
                .horizontal_line_metrics(px)
                .expect("a horizontal font has horizontal line metrics");
            ascent = ascent.max(metrics.ascent);
            descent = descent.max(-metrics.descent); // fontdue reports descent as negative
        }
        (ascent, descent)
    }
}

/// Greedily wrap `text` into lines no wider than `limit`.
///
/// A word wider than the limit on its own gets its own line and is allowed to
/// overflow, rather than being broken mid-word: a hyphen we invented is a
/// spelling mistake on screen.
fn wrap(fonts: &Fonts, text: &str, px: f32, limit: f32) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    let mut current = String::new();

    for word in text.split_whitespace() {
        let candidate = if current.is_empty() {
            word.to_string()
        } else {
            format!("{current} {word}")
        };
        if current.is_empty() || fonts.measure(&candidate, px) <= limit {
            current = candidate;
        } else {
            lines.push(std::mem::take(&mut current));
            current = word.to_string();
        }
    }
    if !current.is_empty() {
        lines.push(current);
    }
    if lines.is_empty() {
        lines.push(String::new());
    }
    lines
}

/// How many lines a cue may have and still be worth breaking well. No look puts
/// up more than three. A cue of hundreds is a book beside a two-second
/// recording, which nobody can read however it is broken, and weighing it took
/// twenty seconds and half a gigabyte (D-253).
const LINES_WORTH_CHOOSING: usize = 8;

/// Re-wrap to the same number of lines, as evenly as they will go.
///
/// Greedy wrapping fills each line to the brim and leaves whatever is left on
/// the last one, which is how "…and by seven the harbour was" ends up above a
/// line reading "full." Two lines of similar length read as a caption; one full
/// line over an orphan reads as a mistake.
///
/// The trick is the standard one: the narrowest width that still produces the
/// same number of lines is the width at which those lines are most nearly
/// equal. Found by bisection, which costs a dozen measurements of text that is
/// at most a couple of lines long.
fn balance(fonts: &Fonts, text: &str, px: f32, limit: f32, lines: usize) -> Vec<String> {
    if !(2..=LINES_WORTH_CHOOSING).contains(&lines) {
        return wrap(fonts, text, px, limit);
    }
    let (mut lo, mut hi) = (0.0_f32, limit);
    for _ in 0..12 {
        let mid = (lo + hi) / 2.0;
        if wrap(fonts, text, px, mid).len() <= lines {
            hi = mid;
        } else {
            lo = mid;
        }
    }
    let balanced = wrap(fonts, text, px, hi);
    // Never accept a rebalance that added a line, which bisection can do when
    // the text has a word wider than `hi`.
    if balanced.len() == lines {
        balanced
    } else {
        wrap(fonts, text, px, limit)
    }
}

/// A cue's text as the theme writes it.
fn cased(text: &str, style: &ThemeStyle) -> String {
    if style.uppercase {
        text.to_uppercase()
    } else {
        text.to_owned()
    }
}

/// The type size a cue is drawn at and the lines it wraps to, evenly.
fn fit(fonts: &Fonts, text: &str, style: &ThemeStyle, output: OutputSpec) -> (f32, Vec<String>) {
    let limit = (style.max_width * f64::from(output.width())) as f32;

    // Fit the cue into the theme's line budget by shrinking the type, not by
    // narrowing the text. Six percent a step is small enough that the operator
    // reads it as "this line is a bit long" rather than as a different theme.
    let base_px = (style.size * f64::from(output.height())).max(8.0);
    let mut px = base_px;
    let mut lines = wrap(fonts, text, px as f32, limit);
    while lines.len() as u32 > style.max_lines && px > base_px * MIN_SHRINK {
        px = (px * 0.94).max(base_px * MIN_SHRINK);
        lines = wrap(fonts, text, px as f32, limit);
    }
    let px_f = px as f32;
    let lines = balance(fonts, text, px_f, limit, lines.len());
    (px_f, lines)
}

/// One scene's caption, cut and timed for a look on a frame, its lines broken
/// where they read best (D-248).
///
/// The one place a caption is cut: the film burns this in, the subtitle file is
/// written from it, and the window's preview is a picture of it — so none of
/// the three can show words the others do not, or in other pieces.
#[must_use]
pub fn cut(
    text: &str,
    seconds: f64,
    theme: SubtitleTheme,
    output: OutputSpec,
    heard: Option<&[SpokenWord]>,
    speech: Option<&Speech>,
) -> Timed {
    cut_inside(text, false, seconds, theme, output, heard, speech)
}

/// [`cut`], for a scene that begins in the middle of what somebody in the story
/// is saying when `inside` ([`spoonstill_core::dialogue::goes_on`]). Only a look
/// that shows who is talking is any different for it.
#[must_use]
pub fn cut_inside(
    text: &str,
    inside: bool,
    seconds: f64,
    theme: SubtitleTheme,
    output: OutputSpec,
    heard: Option<&[SpokenWord]>,
    speech: Option<&Speech>,
) -> Timed {
    if let Some(highlight) = theme.highlight() {
        let ruler = Ruler::new(theme, output);
        return captions::word_timed(text, inside, seconds, &highlight, &ruler, heard, speech);
    }
    let style = theme.style();
    let mut timed = captions::timed(text, seconds, style.max_chars, speech);
    if style.max_lines > 1 {
        let fonts = Fonts::for_style(&style);
        for cue in &mut timed.cues {
            cue.breaks = better_breaks(&cue.text, &fonts, &style, output);
        }
    }
    timed
}

/// How much better a cue must read to be broken anywhere but where the even
/// wrap breaks it: less than an ordinary word's difference is not worth a
/// ragged pair of lines.
const WORTH_BREAKING: f64 = 0.25;

/// Where a cue's lines break, when somewhere reads better than the even wrap's
/// own choice; empty when that is as good as any, or the cue is one line.
fn better_breaks(text: &str, fonts: &Fonts, style: &ThemeStyle, output: OutputSpec) -> Vec<usize> {
    let shown = cased(text, style);
    let (px, lines) = fit(fonts, &shown, style, output);
    if !(2..=LINES_WORTH_CHOOSING).contains(&lines.len()) {
        return Vec::new();
    }
    let limit = style.max_width * f64::from(output.width());
    let script = Script::new(text);
    let widths = Widths::new(&script, f64::from(fonts.measure(" ", px)) / limit, |word| {
        f64::from(fonts.measure(&cased(word, style), px)) / limit
    });
    // The even wrap breaks at spaces, so its breaks are counted in them.
    let mut spaced = 0;
    let even: Vec<usize> = lines[..lines.len() - 1]
        .iter()
        .map(|line| {
            spaced += line.split_whitespace().count();
            (0..script.len())
                .find(|&at| script.token(at) >= spaced)
                .unwrap_or(script.len())
        })
        .collect();
    let all = 0..script.len();
    match script.onto(all.clone(), lines.len(), &widths) {
        Some(best) if best.cost + WORTH_BREAKING < script.reads(all, &even, &widths) => best.breaks,
        _ => Vec::new(),
    }
}

/// Draw one cue on the lines chosen for it ([`cut`]), or on the even wrap's.
#[must_use]
pub fn draw_cue(
    cue: &Cue,
    theme: SubtitleTheme,
    placement: Placement,
    output: OutputSpec,
) -> CaptionImage {
    let chosen = (!cue.breaks.is_empty()).then(|| cue.lines());
    render_lines(&cue.text, chosen, theme, placement, output)
}

/// Draw one cue's text.
///
/// The returned image is always the full width of `output`, so the caller
/// overlays it at `x=0`.
///
/// # Panics
///
/// Does not panic on any caption text. It will panic only if a bundled font
/// fails to parse, which means the binary's own assets are damaged.
#[must_use]
pub fn render_cue(
    text: &str,
    theme: SubtitleTheme,
    placement: Placement,
    output: OutputSpec,
) -> CaptionImage {
    render_lines(text, None, theme, placement, output)
}

/// [`render_cue`], on the lines `chosen` for it when there are any.
fn render_lines(
    text: &str,
    chosen: Option<Vec<String>>,
    theme: SubtitleTheme,
    placement: Placement,
    output: OutputSpec,
) -> CaptionImage {
    let style = theme.style();
    let fonts = Fonts::for_style(&style);
    let limit = (style.max_width * f64::from(output.width())) as f32;
    let (mut px_f, mut lines) = fit(&fonts, &cased(text, &style), &style, output);
    if let Some(chosen) = chosen
        && chosen.len() == lines.len()
    {
        lines = chosen.iter().map(|line| cased(line, &style)).collect();
    }

    // A single word wider than the frame is one line, so the fitting above never
    // shrinks for it and it ran off both edges (D-208: found by a stress run's
    // 66-letter word in `recap`, and reachable in every theme with a longer
    // one). Shrink until the widest line fits. A line that already fits is
    // untouched, so no caption that rendered whole changes by a pixel.
    let widest = lines
        .iter()
        .map(|line| fonts.measure(line, px_f))
        .fold(0.0_f32, f32::max);
    if widest > limit && widest > 0.0 {
        px_f = (px_f * limit / widest * 0.99).max(8.0);
    }

    // The fitting tries to reach `max_lines` by shrinking the type and gives
    // up at `MIN_SHRINK`. Nothing then stopped `draw` from allocating a band as
    // tall as however many lines were left over — and a band taller than the
    // frame cannot be shown, so those pixels are cost with no picture in them.
    //
    // Measured before this clamp (D-139): a three-second scene with a caption
    // file of 256 KiB — which D-126 explicitly permits, and which D-106 makes a
    // caption by putting a `.txt` beside a recording — split into three cues,
    // the longest 87 334 characters, and the first rendered as a **1920x39 839**
    // band: 291.8 MB of RGBA for one cue on a 1080p frame, 49 seconds to draw,
    // multiplied by `--jobs`. This is D-114's defect one layer down: there the
    // *output* geometry had no ceiling, here a geometry *derived* from it had
    // none.
    //
    // The clamp is the frame, not `style.max_lines`. Every theme declares two
    // lines, and enforcing that as a hard cap would silently shorten captions
    // that render three or four lines today and look fine — a change to films
    // that already exist. The frame is the honest limit: past it there is
    // nothing to see either way.
    // Mirrors `draw`'s own geometry rather than approximating it, because an
    // estimate that forgets the outline and the shadow puts the band back over
    // the edge — measured at 1094px on a 1080px frame before these terms were
    // included.
    let line_height = (px_f * style.line_spacing as f32).round().max(1.0);
    let pad_y = (style.padding_y * f64::from(px_f)) as f32;
    let outline_r = (style.outline_width * f64::from(px_f)).round().max(0.0) as f32;
    let shadow_off = (style.shadow_offset * f64::from(px_f)).round().max(0.0) as f32;
    let shadow_blur = (style.shadow_blur * f64::from(px_f)).round().max(0.0) as f32;
    let spread = (style.shadow_spread * f64::from(px_f)).round().max(0.0) as f32;
    #[allow(clippy::cast_precision_loss)]
    let margin = outline_r.max(spread) + shadow_off + shadow_blur * SHADOW_BLUR_PASSES as f32;

    // The faces `draw` is about to use, so the clamp is computed against the
    // band that will actually be built and not against a taller one that could
    // shorten a Latin caption in a film that already exists (D-157).
    let (ascent, descent) = fonts.line_metrics(&lines, px_f);
    let first_line = ascent + descent;

    // `draw` builds a band of
    //   line_height * (n - 1) + ascent + descent + 2 * pad_y + 2 * margin
    // so this is that, solved for n.
    #[allow(clippy::cast_precision_loss)]
    let frame_h_f = output.height() as f32;
    // `draw` also offsets the band from the frame edge by `style.margin`, so
    // that room is not available for text either. Subtracted once, not twice:
    // the band is pushed away from one edge, not both.
    #[allow(clippy::cast_precision_loss)]
    let placement_margin = (style.margin * f64::from(frame_h_f)) as f32;
    let spare = frame_h_f - first_line - 2.0 * pad_y - 2.0 * margin - placement_margin;
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let fits = if spare <= 0.0 {
        1
    } else {
        ((spare / line_height).floor() as usize)
            .saturating_add(1)
            .max(1)
    };
    if lines.len() > fits {
        lines.truncate(fits);
    }

    draw(&fonts, &lines, px_f, &style, placement, output)
}

/// One moment of a scene's captions, drawn, and where its top-left corner goes
/// on the frame (D-220). The position may be negative; the renderer clips.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WordsImage {
    /// The pixels.
    pub canvas: Canvas,
    /// Where its left edge sits on the frame.
    pub x: i64,
    /// Where its top edge sits on the frame.
    pub y: i64,
}

impl WordsImage {
    /// The same picture on its way in or out (D-258): `pose` of its size, place
    /// and strength, and `slant` degrees up to the right, about the point `about`
    /// of the frame, which stays where it is. `em` is the type size.
    fn moved(self, pose: Pose, em: f64, slant: f64, about: (f64, f64)) -> WordsImage {
        if pose == Pose::AT_REST && slant == 0.0 {
            return self;
        }
        let (sin, cos) = (-slant.to_radians()).sin_cos();
        let about_after = (about.0, about.1 + pose.below * em);
        let there = |x: f64, y: f64| {
            let (x, y) = ((x - about.0) * pose.scale, (y - about.1) * pose.scale);
            (
                about_after.0 + x * cos - y * sin,
                about_after.1 + x * sin + y * cos,
            )
        };
        let (left, top) = (self.x as f64, self.y as f64);
        let (wide, tall) = (self.canvas.width as usize, self.canvas.height as usize);
        let (right, bottom) = (left + wide as f64, top + tall as f64);
        let corners =
            [(left, top), (right, top), (left, bottom), (right, bottom)].map(|(x, y)| there(x, y));
        let least = |of: fn(&(f64, f64)) -> f64| {
            corners.iter().map(of).fold(f64::INFINITY, f64::min).floor() as i64
        };
        let most = |of: fn(&(f64, f64)) -> f64| {
            corners
                .iter()
                .map(of)
                .fold(f64::NEG_INFINITY, f64::max)
                .ceil() as i64
        };
        let (x, y) = (least(|at| at.0), least(|at| at.1));
        let mut canvas = Canvas::new(
            (most(|at| at.0) - x).max(1) as u32,
            (most(|at| at.1) - y).max(1) as u32,
        );
        let pixels = self.canvas.pixels.as_chunks::<4>().0;
        let at = |x: i64, y: i64| match (usize::try_from(x), usize::try_from(y)) {
            (Ok(x), Ok(y)) if x < wide && y < tall => weighed(pixels[y * wide + x]),
            _ => [0.0; 4],
        };
        let solid = pose.solid.clamp(0.0, 1.0) as f32;
        let across = canvas.width as usize * 4;
        for (row, line) in canvas.pixels.chunks_exact_mut(across).enumerate() {
            for (column, pixel) in line.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                // The middle of this pixel, and where in the picture as it was
                // set that comes from.
                let dx = (x + column as i64) as f64 + 0.5 - about_after.0;
                let dy = (y + row as i64) as f64 + 0.5 - about_after.1;
                let from_x = (dx * cos + dy * sin) / pose.scale + about.0 - left - 0.5;
                let from_y = (dy * cos - dx * sin) / pose.scale + about.1 - top - 0.5;
                let (x0, y0) = (from_x.floor(), from_y.floor());
                let (part_x, part_y) = ((from_x - x0) as f32, (from_y - y0) as f32);
                let (x0, y0) = (x0 as i64, y0 as i64);
                let [a, b] = [at(x0, y0), at(x0 + 1, y0)];
                let [c, d] = [at(x0, y0 + 1), at(x0 + 1, y0 + 1)];
                let mixed: [f32; 4] = std::array::from_fn(|own| {
                    let above = a[own] + (b[own] - a[own]) * part_x;
                    let under = c[own] + (d[own] - c[own]) * part_x;
                    above + (under - above) * part_y
                });
                let [r, g, b, own] = mixed;
                let left = (own * solid).round() as u8;
                // A clear pixel has no colour here either, or the picture would
                // have ink nobody can see.
                if left > 0 {
                    let colour = |of: f32| (of * 255.0 / own).round() as u8;
                    *pixel = [colour(r), colour(g), colour(b), left];
                }
            }
        }
        WordsImage { canvas, x, y }
    }

    /// The same picture with nothing round its ink, or `None` when it has no
    /// ink.
    ///
    /// The canvases captions are drawn on are mostly air (D-247): a plain cue's
    /// is the whole width of the frame, and a revealing line's three times as
    /// tall as its letters, for the word that pops.
    pub(crate) fn trimmed(&self) -> Option<WordsImage> {
        let wide = self.canvas.width as usize;
        let ink = |pixel: &[u8; 4]| pixel[3] > 0;
        let (mut left, mut right) = (wide, 0);
        let (mut top, mut bottom) = (0, 0);
        for (y, row) in self.canvas.pixels.chunks_exact(wide.max(1) * 4).enumerate() {
            let row = row.as_chunks::<4>().0;
            let Some(first) = row.iter().position(ink) else {
                continue;
            };
            let last = row.iter().rposition(ink).unwrap_or(first);
            if right == 0 {
                top = y;
            }
            (left, right) = (left.min(first), right.max(last + 1));
            bottom = y + 1;
        }
        if right == 0 {
            return None;
        }
        let rows = self.canvas.pixels.chunks_exact(wide * 4);
        let pixels = rows
            .skip(top)
            .take(bottom - top)
            .flat_map(|row| &row[left * 4..right * 4])
            .copied()
            .collect();
        Some(WordsImage {
            canvas: Canvas {
                width: (right - left) as u32,
                height: (bottom - top) as u32,
                pixels,
            },
            x: self.x + left as i64,
            y: self.y + top as i64,
        })
    }
}

/// A pixel with its colour already multiplied by how solid it is, which is what
/// can be averaged with its neighbours: straight, the black under a clear pixel
/// would come out as a dark line round every letter.
fn weighed(pixel: [u8; 4]) -> [f32; 4] {
    let solid = f32::from(pixel[3]);
    let [r, g, b, _] = pixel.map(|own| f32::from(own) * solid / 255.0);
    [r, g, b, solid]
}

/// Where the parts of a cue are on their way in or out ([`Pose`]): all of it
/// together, and each word of it. A word past the end of the list is at rest.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Poses {
    /// The cue as a whole.
    pub cue: Pose,
    /// Its words, each by itself.
    pub words: Vec<Pose>,
}

/// One moment of a scene's captions — a cue, its lit word, and where they are
/// on their way in or out, as [`crate::scene::moments`] has them — drawn in its
/// look.
///
/// Every picture of a caption comes from here, the film's and the preview's
/// alike.
pub(crate) fn draw_moment(
    spec: &SubtitleSpec,
    (cue, lit, poses): &(usize, Option<usize>, Poses),
    output: OutputSpec,
) -> WordsImage {
    let cue = &spec.cues[*cue];
    let mut image = if let Some(highlight) = spec.theme.highlight() {
        render_said(
            &captions::drawn_words(cue, &highlight),
            *lit,
            poses,
            spec.theme,
            spec.placement,
            output,
            cue.aloud,
        )
    } else {
        let image = draw_cue(cue, spec.theme, spec.placement, output);
        WordsImage {
            canvas: image.canvas,
            x: 0,
            y: i64::from(image.y),
        }
    };
    let lift = (spec.lift * f64::from(output.height())).round() as i64;
    image.y += match spec.placement {
        Placement::Bottom => -lift,
        Placement::Top => lift,
    };
    image
}

/// A look timed by the word, set on a frame: its type at its size, and what is
/// between two words.
struct Setting {
    style: ThemeStyle,
    fonts: Fonts,
    /// Type size and longest line, in pixels.
    size: f64,
    line: f64,
    /// What a gap has more than a space, as a share of the type size
    /// ([`captions::Highlight::room_to_grow`]).
    room: f64,
}

impl Setting {
    fn new(theme: SubtitleTheme, output: OutputSpec) -> Setting {
        let style = theme.style();
        let on_frame = theme.on_frame(output);
        Setting {
            fonts: Fonts::for_style(&style),
            size: on_frame.size,
            line: on_frame.line,
            room: theme.highlight().map_or(0.0, |look| look.room_to_grow()),
            style,
        }
    }

    fn word(&self, word: &str, px: f64) -> f64 {
        f64::from(self.fonts.measure(word, px as f32))
    }

    /// The gap between two words: a space, no narrower than the theme allows,
    /// the tracking a letter on either side of it would have had, and the room
    /// a word grows into.
    fn space(&self, px: f64) -> f64 {
        self.word(" ", px) + (2.0 * f64::from(self.fonts.tracking) + self.room) * px
    }
}

/// How wide a look's words are on a frame, for cutting its cues to what fits
/// ([`Measure`], D-248).
pub struct Ruler {
    setting: Setting,
    capitals: bool,
}

impl Ruler {
    /// For a look timed by the word, on the frame it will be drawn on.
    #[must_use]
    pub fn new(theme: SubtitleTheme, output: OutputSpec) -> Ruler {
        Ruler {
            setting: Setting::new(theme, output),
            capitals: theme.highlight().is_some_and(|look| look.capitals),
        }
    }
}

impl Measure for Ruler {
    fn word(&self, word: &str) -> f64 {
        let (size, line) = (self.setting.size, self.setting.line);
        if self.capitals {
            self.setting.word(&word.to_uppercase(), size) / line
        } else {
            self.setting.word(word, size) / line
        }
    }

    fn space(&self) -> f64 {
        self.setting.space(self.setting.size) / self.setting.line
    }
}

/// Draw one moment of a word-timed cue (D-220): every word in the theme's
/// colour, the word being said (`active`) in [`Highlight::fill`] and up to
/// [`Highlight::grow`] times larger on the same baseline, and everything where
/// `poses` has it on its way in or out.
///
/// `words` are the words as they are drawn — [`drawn_words`] — so this does
/// no casing of its own. They are on the lines they say they are; a line too
/// long for the look, which only a cue nobody cut for this frame or a single
/// long word can be, makes the whole cue smaller.
///
/// **Every word keeps its place, whichever is lit** (D-248). The one being said
/// grows about its own middle into the room beside it
/// ([`Highlight::room_to_grow`]). The cue's middle stays on one line of the
/// frame at every scale, so the pop grows out of the middle, and a cue of two
/// lines has its nearer line where a cue of one would be.
///
/// A theme with no highlight draws every word alike, which is what `active:
/// None` draws in any theme.
///
/// A look that also pops *out* (D-258) is set once, at its full size, and that
/// picture is moved: its letters keep their places in the word while it springs,
/// where setting them again at every size rounds each to its own pixel.
///
/// [`Highlight::fill`]: spoonstill_core::captions::Highlight::fill
/// [`Highlight::grow`]: spoonstill_core::captions::Highlight::grow
/// [`Highlight::room_to_grow`]: spoonstill_core::captions::Highlight::room_to_grow
/// [`drawn_words`]: spoonstill_core::captions::drawn_words
#[must_use]
pub fn render_words(
    words: &[DrawnWord],
    active: Option<usize>,
    poses: &Poses,
    theme: SubtitleTheme,
    placement: Placement,
    output: OutputSpec,
) -> WordsImage {
    render_said(words, active, poses, theme, placement, output, false)
}

/// [`render_words`], in the colour of what somebody in the story is saying when
/// `aloud`, for a look that has one ([`captions::Highlight::aloud`]).
fn render_said(
    words: &[DrawnWord],
    active: Option<usize>,
    poses: &Poses,
    theme: SubtitleTheme,
    placement: Placement,
    output: OutputSpec,
    aloud: bool,
) -> WordsImage {
    let setting = Setting::new(theme, output);
    let (style, fonts) = (&setting.style, &setting.fonts);
    let highlight = theme.highlight();
    let fill = highlight
        .and_then(|look| look.aloud)
        .filter(|_| aloud)
        .unwrap_or(style.fill);
    let (grow, lit_fill) = highlight.map_or((1.0, style.fill), |h| (h.grow.max(1.0), h.fill));
    // D-222: a revealing theme hides what is not yet said and pops only the
    // newest word; a boxed one sets the word being said on a box.
    let reveal = highlight.is_some_and(|h| h.reveal);
    let boxed = highlight.and_then(|h| h.boxed);
    // D-245: a line that is all there from the start, on one plate, with the
    // words still to come in a colour of their own.
    let ahead = highlight.and_then(|h| h.ahead);
    let plate = style.backdrop == Backdrop::Fitted && style.backdrop_fill.is_visible();
    let frame_w = f64::from(output.width());
    let frame_h = f64::from(output.height());
    let moved = highlight.filter(|h| h.leaves.is_some());
    let sized = |pose: Pose| {
        if pose.scale.is_finite() {
            pose.scale.clamp(0.05, 4.0)
        } else {
            1.0
        }
    };
    let pose_of = |index: usize| poses.words.get(index).copied().unwrap_or_default();

    let mut lines: Vec<Range<usize>> = Vec::new();
    for (at, word) in words.iter().enumerate() {
        match lines.last_mut() {
            Some(line) if word.after != After::Line => line.end = at + 1,
            _ => lines.push(at..at + 1),
        }
    }
    let width_of = |line: &Range<usize>, px: f64| -> f64 {
        let spaces = words[line.clone()]
            .iter()
            .skip(1)
            .filter(|word| word.after == After::Space)
            .count();
        #[allow(clippy::cast_precision_loss)]
        let spaces = spaces as f64;
        words[line.clone()]
            .iter()
            .map(|word| setting.word(&word.text, px))
            .sum::<f64>()
            + setting.space(px) * spaces
    };
    let widest = |px: f64| {
        lines
            .iter()
            .map(|line| width_of(line, px))
            .fold(0.0, f64::max)
    };
    let full = widest(setting.size);
    let fitted = if full > setting.line && full > 0.0 {
        (setting.size * (setting.line / full)).max(4.0)
    } else {
        setting.size.max(4.0)
    };
    // The pop scales the whole cue, except in a revealing theme, where it is
    // the newest word's and every word keeps the place it will have.
    let cue_scale = if moved.is_some() {
        1.0
    } else {
        sized(poses.cue)
    };
    let word_scale = poses.words.iter().copied().map(sized).fold(1.0, f64::max);
    let px = fitted * cue_scale;
    let hop = (poses.words.iter())
        .map(|pose| (pose.below.abs() * px).ceil())
        .fold(0.0, f64::max);

    let text = [words
        .iter()
        .map(|word| word.text.as_str())
        .collect::<Vec<_>>()
        .join(" ")];
    let (ascent, descent) = fonts.line_metrics(&text, (px * grow * word_scale) as f32);
    let outline_r = (style.outline_width * px).round().max(0.0) as usize;
    let shadow_off = (style.shadow_offset * px).round().max(0.0) as usize;
    let shadow_blur = (style.shadow_blur * px).round().max(0.0) as usize;
    let spread = (style.shadow_spread * px).round().max(0.0) as usize;
    // Room for what may reach past the words: the box's padding, a newest word
    // drawn a little larger than its place while it pops, or the word being
    // said grown into the room beside it.
    let room = if boxed.is_some() || plate {
        (style.padding_x.max(style.padding_y) * px).ceil() as usize
    } else if reveal {
        // All of the growth is to the right of the word (D-244), so what the
        // widest one gains is what may stick out.
        let widest = words
            .iter()
            .map(|word| setting.word(&word.text, px))
            .fold(0.0, f64::max);
        (widest.max(px * 2.0) * (word_scale - 1.0)).ceil() as usize
    } else {
        (setting.room * px).ceil() as usize
    };
    let bleed = outline_r.max(spread) + shadow_blur * SHADOW_BLUR_PASSES + room + hop as usize;

    let text_w = widest(px);
    let line_height = (px * style.line_spacing).round();
    #[allow(clippy::cast_precision_loss)]
    let below_first = line_height * lines.len().saturating_sub(1) as f64;
    let canvas_w = text_w.ceil().max(1.0) as usize + 2 * bleed + shadow_off;
    let canvas_h = f64::from(ascent + descent).ceil().max(1.0) as usize
        + below_first as usize
        + 2 * bleed
        + shadow_off;
    let baseline = bleed as f32 + ascent;

    // Three masks: every word for the edge and the shadow, and the plain and
    // lit words apart, so neither colour is painted under the other and no
    // white fringe shows round a yellow word.
    let mut all = Mask::new(canvas_w, canvas_h);
    let mut plain = Mask::new(canvas_w, canvas_h);
    let mut lit = Mask::new(canvas_w, canvas_h);
    let mut coming = Mask::new(canvas_w, canvas_h);
    let space = setting.space(px) as f32;
    // Where the word being said was drawn, for its box: left edge, baseline,
    // width, size.
    let mut said: Option<(f32, f32, f32, f32)> = None;
    for (row, line) in lines.iter().enumerate() {
        let mut pen = bleed as f32 + ((text_w - width_of(line, px)) / 2.0) as f32;
        #[allow(clippy::cast_precision_loss)]
        let baseline = baseline + line_height as f32 * row as f32;
        for index in line.clone() {
            let word = words[index].text.as_str();
            let own_px = px as f32;
            let place = fonts.measure(word, own_px);
            let shown = !reveal || active.is_some_and(|newest| index <= newest);
            if shown {
                let mut size = own_px;
                let mut left = pen;
                let pose = pose_of(index);
                let baseline = baseline + (pose.below * px) as f32;
                let solid = (pose.solid.clamp(0.0, 1.0) * 255.0).round() as u8;
                if reveal {
                    // The newest word of a revealing line pops from its own
                    // left edge: nothing is drawn to its right yet, and to
                    // its left is the word before it. Popping about its
                    // middle, a long word grew over the gap —
                    // "PrimeCrystals" (D-244). Smaller than its place, there
                    // is nothing to grow over, and it comes up in the middle.
                    let own = sized(pose) as f32;
                    size = own_px * own;
                    if own < 1.0 {
                        left += (place - fonts.measure(word, size)) / 2.0;
                    }
                } else if Some(index) == active && grow > 1.0 && place > 0.0 {
                    let most = 1.0 + 2.0 * setting.room * px / f64::from(place);
                    size = (px * grow.min(most)) as f32;
                    left = pen - (fonts.measure(word, size) - place) / 2.0;
                }
                lay(fonts, &mut all, word, size, left, baseline, solid);
                let own = if Some(index) == active {
                    said = Some((left, baseline, fonts.measure(word, size), size));
                    &mut lit
                } else if ahead.is_some() && active.is_none_or(|now| index > now) {
                    &mut coming
                } else {
                    &mut plain
                };
                lay(fonts, own, word, size, left, baseline, solid);
            }
            let gap = match words[line.clone()].get(index + 1 - line.start) {
                Some(next) if next.after == After::Space => space,
                _ => 0.0,
            };
            pen += place + gap;
        }
    }

    let mut canvas = Canvas::new(canvas_w as u32, canvas_h as u32);
    if plate {
        let (pad_x, pad_y) = (style.padding_x * px, style.padding_y * px);
        // The plate, or what of it is `edge` in from its own edge.
        let within = |edge: f32| {
            rounded_rect(
                canvas_w,
                canvas_h,
                (bleed as f64 - pad_x) as f32 + edge,
                baseline - ascent - pad_y as f32 + edge,
                (text_w + 2.0 * pad_x) as f32 - 2.0 * edge,
                ascent + descent + below_first as f32 + 2.0 * pad_y as f32 - 2.0 * edge,
                (style.radius * px) as f32 - edge,
            )
        };
        let whole = within(0.0);
        if style.shadow.is_visible() {
            whole
                .shadow(spread, shadow_off, shadow_blur)
                .paint(&mut canvas, style.shadow);
        }
        if style.backdrop_border.is_visible() {
            whole.paint(&mut canvas, style.backdrop_border);
            within((style.backdrop_border_width * px) as f32)
                .paint(&mut canvas, style.backdrop_fill);
        } else {
            whole.paint(&mut canvas, style.backdrop_fill);
        }
    } else if style.shadow.is_visible() {
        all.shadow(spread, shadow_off, shadow_blur)
            .paint(&mut canvas, style.shadow);
    }
    if style.outline.is_visible() && outline_r > 0 {
        all.dilate(outline_r).paint(&mut canvas, style.outline);
    }
    // The box goes over the shadow and under the letters.
    if let (Some(colour), Some((left, baseline, width, size))) = (boxed, said) {
        let (word_ascent, word_descent) = fonts.line_metrics(&text, size);
        let pad_x = style.padding_x as f32 * size;
        let pad_y = style.padding_y as f32 * size;
        rounded_rect(
            canvas_w,
            canvas_h,
            left - pad_x,
            baseline - word_ascent - pad_y,
            width + 2.0 * pad_x,
            word_ascent + word_descent + 2.0 * pad_y,
            style.radius as f32 * size,
        )
        .paint(&mut canvas, colour);
    }
    plain.paint(&mut canvas, fill);
    lit.paint(&mut canvas, if aloud { fill } else { lit_fill });
    if let Some(colour) = ahead {
        coming.paint(&mut canvas, colour);
    }

    // The middle of the line, unlit and at full size, is the cue's fixed
    // point on the frame. A phrase stands on its own face's metrics whatever
    // else is on the line, or a sentence with a Hindi word in it would sit
    // higher than the one before it.
    let metrics = |px: f64| {
        if highlight.is_some_and(|look| look.is_phrase()) {
            fonts.line_metrics(&[], px as f32)
        } else {
            fonts.line_metrics(&text, px as f32)
        }
    };
    let (full_ascent, full_descent) = metrics(fitted);
    let half = f64::from(full_ascent + full_descent) / 2.0;
    let margin = style.margin * frame_h;
    let (own_ascent, own_descent) = metrics(px);
    let above_middle = f64::from(own_ascent - own_descent) / 2.0;
    let baseline_on_frame = match placement {
        Placement::Bottom => frame_h - margin - half + above_middle - below_first,
        Placement::Top => margin + half + above_middle,
    };
    let image = WordsImage {
        canvas,
        x: ((frame_w - text_w) / 2.0).round() as i64 - bleed as i64,
        y: (baseline_on_frame - f64::from(baseline)).round() as i64,
    };
    match moved {
        Some(look) => image.moved(
            Pose {
                scale: sized(poses.cue),
                ..poses.cue
            },
            px,
            look.slant,
            (
                frame_w / 2.0,
                baseline_on_frame - above_middle + below_first / 2.0,
            ),
        ),
        None => image,
    }
}

/// Lay one rasterized glyph into the mask at `(gx, gy)`.
///
/// Split out when a second caller appeared (D-157) — the shaped path and the
/// per-character path place a bitmap differently and blend it identically, and
/// two copies of a compositing loop is how the two quietly stop agreeing.
fn blit(mask: &mut Mask, m: &fontdue::Metrics, bitmap: &[u8], (gx, gy): (isize, isize), solid: u8) {
    for by in 0..m.height {
        for bx in 0..m.width {
            let v = bitmap[by * m.width + bx];
            if v == 0 {
                continue;
            }
            let tx = gx + bx as isize;
            let ty = gy + by as isize;
            if tx >= 0 && ty >= 0 {
                let v = u16::from(v) * u16::from(solid) / 255;
                mask.raise(tx as usize, ty as usize, v as u8);
            }
        }
    }
}

/// Draw one line's glyphs into `glyphs`, from `pen` along `baseline`.
///
/// Split out of [`draw`] when word-timed cues needed each word at its own size
/// (D-220): one loop placing glyphs, so the two never disagree about where a
/// letter goes. `solid` is how much of them there is, of 255.
fn lay(
    fonts: &Fonts,
    glyphs: &mut Mask,
    line: &str,
    px: f32,
    mut pen: f32,
    baseline: f32,
    solid: u8,
) {
    let mut previous: Option<char> = None;
    for run in fonts.runs(line) {
        let text = &line[run.at.clone()];
        let face = &fonts.faces[run.face];

        // A shaped run is drawn by glyph index at the offsets the shaper
        // gave, which is the only way a conjunct or a reordered matra can
        // land where it belongs (D-157). Everything else is drawn a
        // character at a time, unchanged.
        if face.shaped {
            let scale = fonts.scale(run.face, px);
            for placed in fonts.shape(run.face, text).iter() {
                let (m, bitmap) = face.outlines.rasterize_indexed(placed.glyph, px);
                let gx = (pen + placed.x_offset * scale + m.xmin as f32).round() as isize;
                let gy = (baseline - placed.y_offset * scale - (m.ymin + m.height as i32) as f32)
                    .round() as isize;
                blit(glyphs, &m, &bitmap, (gx, gy), solid);
                pen += placed.x_advance * scale;
            }
            previous = None;
            continue;
        }

        let step = if fonts.tracking > 0.0 {
            fonts.tracking * px
        } else {
            0.0
        };
        let mut in_run = false;
        for ch in text.chars() {
            if let Some(p) = previous {
                pen += fonts.kern_between(run.face, p, ch, px);
                if in_run && step > 0.0 {
                    pen += step;
                }
            }
            let (m, bitmap) = face.outlines.rasterize(ch, px);
            // fontdue hands back a bitmap positioned by `xmin` from the pen
            // and `ymin` from the baseline, measured upward — so the top
            // edge is the baseline less the height above it.
            let gx = (pen + m.xmin as f32).round() as isize;
            let gy = (baseline - (m.ymin + m.height as i32) as f32).round() as isize;
            blit(glyphs, &m, &bitmap, (gx, gy), solid);
            pen += fonts.advance_with_gap(ch, px, m.advance_width);
            previous = Some(ch);
            in_run = true;
        }
    }
}

/// Everything after the text has been wrapped: geometry, masks, compositing.
#[allow(clippy::too_many_lines)]
fn draw(
    fonts: &Fonts,
    lines: &[String],
    px: f32,
    style: &ThemeStyle,
    placement: Placement,
    output: OutputSpec,
) -> CaptionImage {
    let frame_w = output.width();
    let frame_h = output.height();

    let (ascent, descent) = fonts.line_metrics(lines, px);

    let line_height = (px * style.line_spacing as f32).round();
    let text_h = (line_height * (lines.len().saturating_sub(1)) as f32 + ascent + descent).ceil();
    let text_w = lines
        .iter()
        .map(|l| fonts.measure(l, px))
        .fold(0.0_f32, f32::max)
        .ceil();

    let pad_x = (style.padding_x * f64::from(px)) as f32;
    let pad_y = (style.padding_y * f64::from(px)) as f32;
    let outline_r = (style.outline_width * f64::from(px)).round().max(0.0) as usize;
    let shadow_off = (style.shadow_offset * f64::from(px)).round().max(0.0) as usize;
    let shadow_blur = (style.shadow_blur * f64::from(px)).round().max(0.0) as usize;
    let spread = (style.shadow_spread * f64::from(px)).round().max(0.0) as usize;

    // Room for what spills outside the box: the outline in every direction,
    // the shadow down and to the right, the blur in every direction. Kept
    // asymmetric on purpose — a theme whose band is flush to the frame edge
    // (Backdrop::Band, margin 0) must have nothing at all below it, or a strip
    // of photograph shows under the band and reads as a rendering fault.
    //
    // `* SHADOW_BLUR_PASSES`, not `* 2` (D-117): `Mask::shadow` runs **three**
    // box blurs, and three passes of radius r spread 3r, so reserving 2r cut
    // the outermost ring off against the canvas edge. Downward is the binding
    // direction, because the offset moves the shadow that way.
    let edge = outline_r.max(spread);
    let bleed_up = edge + shadow_blur * SHADOW_BLUR_PASSES;
    let bleed_down = edge + shadow_off + shadow_blur * SHADOW_BLUR_PASSES;

    let box_h = (text_h + pad_y * 2.0).ceil() as usize;
    let box_w = match style.backdrop {
        Backdrop::Band => frame_w as usize,
        Backdrop::Fitted | Backdrop::None => {
            (text_w + pad_x * 2.0).ceil().min(f64::from(frame_w) as f32) as usize
        }
    };

    let canvas_w = frame_w as usize;
    let canvas_h = box_h + bleed_up + bleed_down;

    let box_x = match style.backdrop {
        Backdrop::Band => 0usize,
        Backdrop::Fitted | Backdrop::None => canvas_w.saturating_sub(box_w) / 2,
    };
    let box_y = bleed_up;

    // The text block, centred inside the box.
    let text_left = |line_w: f32| -> f32 { (canvas_w as f32 - line_w) / 2.0 };
    let text_top = box_y as f32 + pad_y;

    // --- the glyph mask ------------------------------------------------------
    let mut glyphs = Mask::new(canvas_w, canvas_h);
    for (row, line) in lines.iter().enumerate() {
        let line_w = fonts.measure(line, px);
        let baseline = text_top + ascent + line_height * row as f32;
        lay(
            fonts,
            &mut glyphs,
            line,
            px,
            text_left(line_w),
            baseline,
            255,
        );
    }

    // --- the backdrop mask ---------------------------------------------------
    let radius = (style.radius * f64::from(px)).round().max(0.0) as f32;
    let plate = match style.backdrop {
        Backdrop::None => None,
        Backdrop::Band | Backdrop::Fitted => Some(rounded_rect(
            canvas_w,
            canvas_h,
            box_x as f32,
            box_y as f32,
            box_w as f32,
            box_h as f32,
            if style.backdrop == Backdrop::Band {
                0.0
            } else {
                radius
            },
        )),
    };

    // --- composite -----------------------------------------------------------
    let mut canvas = Canvas::new(canvas_w as u32, canvas_h as u32);

    // The shadow belongs to whatever the theme's outermost shape is: the plate
    // when there is one, the letters when there is not.
    if style.shadow.is_visible() {
        let caster = plate.as_ref().unwrap_or(&glyphs);
        caster
            .shadow(spread, shadow_off, shadow_blur)
            .paint(&mut canvas, style.shadow);
    }
    if let Some(plate) = &plate {
        plate.paint(&mut canvas, style.backdrop_fill);
        let border_px = (style.backdrop_border_width * f64::from(px))
            .round()
            .max(0.0) as f32;
        if style.backdrop == Backdrop::Fitted
            && style.backdrop_border.is_visible()
            && border_px >= 1.0
        {
            let inner_w = (box_w as f32 - 2.0 * border_px).max(0.0);
            let inner_h = (box_h as f32 - 2.0 * border_px).max(0.0);
            let inner = rounded_rect(
                canvas_w,
                canvas_h,
                box_x as f32 + border_px,
                box_y as f32 + border_px,
                inner_w,
                inner_h,
                (radius - border_px).max(0.0),
            );
            let mut ring = Mask::new(canvas_w, canvas_h);
            for (dst, (&outer_a, &inner_a)) in
                ring.a.iter_mut().zip(plate.a.iter().zip(inner.a.iter()))
            {
                *dst = outer_a.saturating_sub(inner_a);
            }
            ring.paint(&mut canvas, style.backdrop_border);
        }
    }
    if style.outline.is_visible() && outline_r > 0 {
        glyphs.dilate(outline_r).paint(&mut canvas, style.outline);
    }
    glyphs.paint(&mut canvas, style.fill);

    // --- place it on the frame ----------------------------------------------
    let margin = (style.margin * f64::from(frame_h)).round() as i64;
    let box_bottom_in_canvas = (box_y + box_h) as i64;
    let y = match placement {
        Placement::Bottom => i64::from(frame_h) - margin - box_bottom_in_canvas,
        Placement::Top => margin - box_y as i64,
    };
    // Never off the top, and never so low that the band's own pixels leave the
    // frame. The bleed may leave it — it is transparent.
    let lowest = i64::from(frame_h) - box_bottom_in_canvas;
    let y = y.clamp(-(box_y as i64), lowest.max(0)).max(0);

    CaptionImage {
        canvas,
        y: u32::try_from(y).unwrap_or(0),
    }
}

/// A rounded rectangle as a coverage mask, antialiased over one pixel.
fn rounded_rect(width: usize, height: usize, x: f32, y: f32, w: f32, h: f32, radius: f32) -> Mask {
    let mut mask = Mask::new(width, height);
    let r = radius.min(w / 2.0).min(h / 2.0).max(0.0);

    let x0 = x.floor().max(0.0) as usize;
    let y0 = y.floor().max(0.0) as usize;
    let x1 = ((x + w).ceil() as usize).min(width);
    let y1 = ((y + h).ceil() as usize).min(height);

    let (half_w, half_h) = (w / 2.0, h / 2.0);
    let (cx0, cy0) = (x + half_w, y + half_h);

    for py in y0..y1 {
        for px_ in x0..x1 {
            // The signed distance from the pixel centre to the rounded
            // rectangle. `qx`/`qy` are the offsets outside the straight part of
            // each edge, so the first term is the distance around a corner and
            // the second is the (negative) distance from an interior pixel to
            // the nearest edge. Without that second term the distance is zero
            // everywhere inside instead of negative, and the whole plate draws
            // at half its intended alpha — which is what
            // `the_band_theme_sits_flush_against_the_frame_edge` caught.
            let cx = px_ as f32 + 0.5;
            let cy = py as f32 + 0.5;
            let qx = (cx - cx0).abs() - (half_w - r);
            let qy = (cy - cy0).abs() - (half_h - r);
            let outside = (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt();
            let inside = qx.max(qy).min(0.0);
            let distance = outside + inside - r;

            // A one-pixel ramp across zero is the antialiasing.
            let coverage = (0.5 - distance).clamp(0.0, 1.0);
            if coverage > 0.0 {
                mask.raise(px_, py, (coverage * 255.0).round() as u8);
            }
        }
    }
    mask
}

/// What a film with these subtitles shows at `seconds` into the scene, and
/// where on the frame it goes; `None` where it shows none.
///
/// The film's own pictures and the film's own choosing between them: the
/// moments are [`crate::scene::moments`]', which the renderer writes out, not
/// a likeness of them.
#[must_use]
pub fn shown_at(spec: &SubtitleSpec, seconds: f64, output: OutputSpec) -> Option<WordsImage> {
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let frame = (seconds.max(0.0) * f64::from(output.fps())).floor() as u64;
    let moments = crate::scene::moments(spec, output.fps());
    let (_, moment) = moments.iter().rfind(|(from, _)| *from <= frame)?;
    Some(draw_moment(spec, moment.as_ref()?, output))
}

/// Every picture a film with these subtitles shows in the first `frames` frames
/// of a scene, each with the frame it goes up on: it is up until the next one.
/// `None` is nothing at all. With nothing round its ink, as the film lays it.
///
/// For a preview that plays (D-258). The film's own pictures, as
/// [`shown_at`]'s are.
#[must_use]
pub fn pictures(
    spec: &SubtitleSpec,
    frames: u64,
    output: OutputSpec,
) -> Vec<(u64, Option<WordsImage>)> {
    crate::scene::moments(spec, output.fps())
        .into_iter()
        .take_while(|(from, _)| *from < frames)
        .map(|(from, moment)| {
            let image = moment.and_then(|moment| draw_moment(spec, &moment, output).trimmed());
            (from, image)
        })
        .collect()
}

/// A whole frame showing what a film with these subtitles looks like at
/// `seconds` into the scene, for the window's chooser.
///
/// Rendered by the code that renders the film — not by CSS that resembles it.
/// A preview drawn a second way is a preview that can be wrong, and the only
/// thing an operator uses it for is deciding whether the real one will be
/// legible.
///
/// The backdrop is deliberately not flat: a translucent plate over a flat grey
/// tells you nothing, and half of these themes are translucent.
#[must_use]
pub fn preview(spec: &SubtitleSpec, seconds: f64, output: OutputSpec) -> Canvas {
    let mut canvas = preview_frame(output);
    if let Some(image) = shown_at(spec, seconds, output) {
        for y in 0..image.canvas.height() {
            for x in 0..image.canvas.width() {
                let p = image.canvas.pixel(x, y);
                let (fx, fy) = (image.x + i64::from(x), image.y + i64::from(y));
                if p.a > 0
                    && let (Ok(fx), Ok(fy)) = (u32::try_from(fx), u32::try_from(fy))
                {
                    canvas.blend(fx, fy, Rgba::new(p.r, p.g, p.b, 255), p.a);
                }
            }
        }
    }
    canvas
}

/// The stand-in photograph on its own, with nothing burned into it.
///
/// This is what "no subtitles" looks like, and the window shows exactly it when
/// that row is selected. Shared with [`preview`] so that switching between a
/// theme and none changes the caption and never the picture underneath.
#[must_use]
pub fn preview_frame(output: OutputSpec) -> Canvas {
    let mut canvas = Canvas::new(output.width(), output.height());
    let w = f64::from(output.width());
    let h = f64::from(output.height());

    for y in 0..output.height() {
        for x in 0..output.width() {
            let fx = f64::from(x) / w;
            let fy = f64::from(y) / h;
            // A sky over a shoreline: bright at the top where white type has to
            // survive, dark at the bottom where dark type does, and a band of
            // mid-tone across the middle where most captions actually land.
            let sky = 232.0 - 90.0 * fy;
            let land = 78.0 - 26.0 * (fy - 0.55);
            let blend = ((fy - 0.52) * 9.0).clamp(0.0, 1.0);
            let base = sky * (1.0 - blend) + land * blend;
            // A little structure, so a translucent plate has something to sit on.
            let ripple = 14.0 * ((fx * 11.0).sin() * (fy * 7.0).cos());
            let v = (base + ripple).clamp(0.0, 255.0) as u8;
            let warm = (f64::from(v) * 1.04).min(255.0) as u8;
            let cool = (f64::from(v) * 0.94) as u8;
            canvas.blend(x, y, Rgba::new(cool, v, warm, 255), 255);
        }
    }
    canvas
}

#[cfg(test)]
mod tests {
    use super::*;

    impl Mask {
        /// The coverage at a point, nothing off the edge.
        fn get(&self, x: usize, y: usize) -> u8 {
            if x >= self.width || y >= self.height {
                0
            } else {
                self.a[y * self.width + x]
            }
        }
    }

    /// Words on one line, a space between each.
    fn in_a_row(words: &[&str]) -> Vec<DrawnWord> {
        words
            .iter()
            .map(|word| DrawnWord {
                text: (*word).to_owned(),
                after: After::Space,
            })
            .collect()
    }

    /// Where on a word picture a colour is: how many pixels, and their mean x.
    fn colour_at(image: &WordsImage, wanted: (u8, u8, u8)) -> (usize, f64) {
        let (mut n, mut sum) = (0usize, 0f64);
        for y in 0..image.canvas.height() {
            for x in 0..image.canvas.width() {
                let p = image.canvas.pixel(x, y);
                let near = |a: u8, b: u8| a.abs_diff(b) < 24;
                if p.a > 200 && near(p.r, wanted.0) && near(p.g, wanted.1) && near(p.b, wanted.2) {
                    n += 1;
                    sum += f64::from(x);
                }
            }
        }
        (n, if n == 0 { f64::NAN } else { sum / n as f64 })
    }

    /// D-222. The word being said sits on the theme's box, and the box moves
    /// with it: under the first word it is left of the middle, under the
    /// last, right.
    #[test]
    fn a_boxed_theme_sets_the_word_being_said_on_its_box() {
        let output = OutputSpec::new(Aspect::Landscape16x9, 1080, 30).unwrap();
        let words = in_a_row(&["THE", "LAST", "THING"]);
        let purple = (124, 58, 237);
        let first = render_words(
            &words,
            Some(0),
            &Poses::default(),
            SubtitleTheme::WordBox,
            Placement::Bottom,
            output,
        );
        let last = render_words(
            &words,
            Some(2),
            &Poses::default(),
            SubtitleTheme::WordBox,
            Placement::Bottom,
            output,
        );
        let (n_first, x_first) = colour_at(&first, purple);
        let (n_last, x_last) = colour_at(&last, purple);
        assert!(
            n_first > 2000 && n_last > 2000,
            "{n_first} and {n_last} box pixels"
        );
        let middle = f64::from(first.canvas.width()) / 2.0;
        assert!(
            x_first < middle && x_last > middle,
            "{x_first} and {x_last} about {middle}"
        );
        // No word lit, no box.
        let none = render_words(
            &words,
            None,
            &Poses::default(),
            SubtitleTheme::WordBox,
            Placement::Bottom,
            output,
        );
        assert_eq!(colour_at(&none, purple).0, 0);
    }

    /// D-222. A revealing line draws only what has been said, in the places
    /// the whole line will have: the second word lit shows two words, the
    /// first exactly where it is when all three are there.
    #[test]
    fn a_revealing_line_shows_only_what_has_been_said() {
        let output = OutputSpec::new(Aspect::Landscape16x9, 1080, 30).unwrap();
        let words = in_a_row(&["one", "two", "three"]);
        let white = (255, 255, 255);
        let yellow = (255, 214, 10);
        let two = render_words(
            &words,
            Some(1),
            &Poses::default(),
            SubtitleTheme::Reveal,
            Placement::Bottom,
            output,
        );
        let three = render_words(
            &words,
            Some(2),
            &Poses::default(),
            SubtitleTheme::Reveal,
            Placement::Bottom,
            output,
        );
        let (white_two, x_white_two) = colour_at(&two, white);
        let (_, x_yellow_two) = colour_at(&two, yellow);
        let (white_three, _) = colour_at(&three, white);
        assert!(
            white_two > 0 && white_three > white_two,
            "{white_two} then {white_three}"
        );
        // "one" is white and left of "two", which is lit; nothing is drawn
        // where "three" will be.
        assert!(
            x_white_two < x_yellow_two,
            "{x_white_two} vs {x_yellow_two}"
        );
        assert_eq!(
            (two.x, two.y, two.canvas.width()),
            (three.x, three.y, three.canvas.width())
        );
    }

    /// The first and last columns with ink at least `solid`, among pixels
    /// `wanted` accepts.
    fn columns(image: &WordsImage, wanted: impl Fn(Rgba) -> bool) -> Option<(u32, u32)> {
        let mut found: Option<(u32, u32)> = None;
        for x in 0..image.canvas.width() {
            if (0..image.canvas.height()).any(|y| wanted(image.canvas.pixel(x, y))) {
                found = Some(found.map_or((x, x), |(first, _)| (first, x)));
            }
        }
        found
    }

    /// D-244, found on the author's own film: "Prime" and "Crystals" were one
    /// word while "Crystals" popped in, because it grew about its middle. The
    /// gap before the newest word is the same at the top of the pop as when
    /// it has landed, and the word still fits on its picture.
    #[test]
    fn a_popping_word_never_closes_the_gap_before_it() {
        let words = in_a_row(&["Nine", "hundred", "thousand", "Prime", "Crystals"]);
        for short_edge in [720, 1080, 2160] {
            let output = OutputSpec::new(Aspect::Landscape16x9, short_edge, 30).unwrap();
            let gap = |scale: f64| {
                let image = render_words(
                    &words,
                    Some(4),
                    &Poses {
                        words: [vec![Pose::AT_REST; 4], vec![Pose::sized(scale)]].concat(),
                        ..Poses::default()
                    },
                    SubtitleTheme::Reveal,
                    Placement::Bottom,
                    output,
                );
                let solid = |p: Rgba| p.a > 200;
                let white = columns(&image, |p| solid(p) && p.r > 200 && p.b > 200).unwrap();
                let yellow = columns(&image, |p| solid(p) && p.r > 200 && p.b < 90).unwrap();
                assert!(
                    yellow.1 + 1 < image.canvas.width(),
                    "the word is cut off at {scale}"
                );
                f64::from(yellow.0) - f64::from(white.1)
            };
            let (landed, popping) = (gap(1.0), gap(1.15));
            assert!(landed > 0.0);
            assert!(
                (landed - popping).abs() <= landed * 0.2 + 1.0,
                "{short_edge}p: {landed} px landed, {popping} px while popping"
            );
        }
    }

    /// D-245. The line is all there from its first word: what is said is
    /// white, what is to come is grey, and neither the words nor the plate
    /// move as it is read.
    #[test]
    fn a_lyric_line_lights_in_place() {
        let words = in_a_row(&["enough", "for", "three", "days"]);
        let draw = |active| {
            render_words(
                &words,
                active,
                &Poses::default(),
                SubtitleTheme::Lyric,
                Placement::Bottom,
                out(),
            )
        };
        let (white, grey) = ((255, 255, 255), (158, 162, 170));
        let mut last = 0;
        let mut to_come = usize::MAX;
        for active in [None, Some(0), Some(1), Some(2), Some(3)] {
            let image = draw(active);
            let lit = colour_at(&image, white).0;
            assert!(active.is_none() == (lit == 0), "{active:?}: {lit}");
            assert!(lit >= last, "a word went dark at {active:?}");
            last = lit;
            // Fewer each time, not none at the end: a white letter's soft
            // edge on the plate passes through the same grey.
            let left = colour_at(&image, grey).0;
            assert!(left < to_come, "{left} then {to_come} at {active:?}");
            to_come = left;
            let whole = draw(Some(3));
            assert_eq!(
                (image.x, image.y, image.canvas.width()),
                (whole.x, whole.y, whole.canvas.width())
            );
            for y in 0..image.canvas.height() {
                for x in 0..image.canvas.width() {
                    assert_eq!(image.canvas.pixel(x, y).a, whole.canvas.pixel(x, y).a);
                }
            }
        }
    }

    /// D-245. The grey is meant to be read ahead of the voice, so it has to
    /// be readable over the brightest picture there is: 3:1, WCAG's bar for
    /// type this large.
    #[test]
    fn a_word_to_come_can_be_read_over_white() {
        let light = |v: f64| {
            let v = v / 255.0;
            if v <= 0.04045 {
                v / 12.92
            } else {
                ((v + 0.055) / 1.055).powf(2.4)
            }
        };
        let lum =
            |r: f64, g: f64, b: f64| 0.2126 * light(r) + 0.7152 * light(g) + 0.0722 * light(b);
        let plate = SubtitleTheme::Lyric.style().backdrop_fill;
        let a = f64::from(plate.a) / 255.0;
        let over = |c: u8| f64::from(c) * a + 255.0 * (1.0 - a);
        let behind = lum(over(plate.r), over(plate.g), over(plate.b));
        let grey = SubtitleTheme::Lyric.highlight().unwrap().ahead.unwrap();
        let ink = lum(f64::from(grey.r), f64::from(grey.g), f64::from(grey.b));
        let ratio = (ink + 0.05) / (behind + 0.05);
        assert!(ratio >= 3.0, "{ratio:.2}:1");
    }
    use spoonstill_core::Aspect;

    /// Where a picture's ink is on the frame — left, top, right, bottom — and
    /// how solid the most solid of it is.
    fn ink(image: &WordsImage) -> ([i64; 4], u8) {
        let own = image.trimmed().expect("it drew nothing");
        let strongest = own.canvas.pixels.as_chunks::<4>().0.iter().map(|p| p[3]);
        let (right, bottom) = (own.canvas.width(), own.canvas.height());
        (
            [
                own.x,
                own.y,
                own.x + i64::from(right),
                own.y + i64::from(bottom),
            ],
            strongest.max().unwrap_or(0),
        )
    }

    /// D-258. On its way out a caption is the same caption, smaller and fainter
    /// about its own middle — not one that slides to a corner as it goes.
    #[test]
    fn a_caption_goes_about_its_own_middle() {
        let output = out();
        let words = in_a_row(&["He", "hid", "it"]);
        for theme in SubtitleTheme::ALL.into_iter().filter(|t| t.pops_out()) {
            for placement in Placement::ALL {
                let drawn = |scale, solid| {
                    let poses = Poses {
                        cue: Pose {
                            scale,
                            below: 0.0,
                            solid,
                        },
                        words: Vec::new(),
                    };
                    ink(&render_words(
                        &words,
                        Some(2),
                        &poses,
                        theme,
                        placement,
                        output,
                    ))
                };
                let (whole, solid) = drawn(1.0, 1.0);
                let (half, faint) = drawn(0.5, 0.5);
                assert_eq!(solid, 255, "{theme}");
                assert!((125..=130).contains(&faint), "{theme}: {faint}");
                let share = (half[2] - half[0]) as f64 / (whole[2] - whole[0]) as f64;
                assert!((share - 0.5).abs() < 0.02, "{theme}: {share}");
                let middle = |at: [i64; 4]| ((at[0] + at[2]) / 2, (at[1] + at[3]) / 2);
                let (was, is) = (middle(whole), middle(half));
                // A shadow is under its letters, so the ink's middle is a little
                // under the line's, and comes up to it as it shrinks.
                let slack = i64::from(output.height()) / 50;
                let centre = i64::from(output.width()) / 2;
                let across = centre + (was.0 - centre) / 2;
                assert!(
                    (across - is.0).abs() <= 1 && (was.1 - is.1).abs() <= slack,
                    "{theme} {placement}: {was:?} became {is:?}"
                );
            }
        }
    }

    /// D-258. A caption under its place is drawn there, by its own type size.
    #[test]
    fn a_caption_rises_by_its_type_size() {
        let output = out();
        let words = in_a_row(&["He", "hid", "it"]);
        let theme = SubtitleTheme::Float;
        let drawn = |below| {
            let poses = Poses {
                cue: Pose {
                    below,
                    ..Pose::AT_REST
                },
                words: Vec::new(),
            };
            ink(&render_words(
                &words,
                None,
                &poses,
                theme,
                Placement::Bottom,
                output,
            ))
            .0
        };
        let em = theme.on_frame(output).size;
        let moved = (drawn(0.5)[1] - drawn(0.0)[1]) as f64;
        assert!((moved - em / 2.0).abs() <= 1.5, "{moved} px of {em}");
    }

    /// D-258. Comic lettering goes up to the right, as a comic's does.
    #[test]
    fn a_slanted_caption_ends_higher_than_it_starts() {
        let output = out();
        let words = in_a_row(&["HHH", "HHH", "HHH", "HHH"]);
        let image = render_words(
            &words,
            None,
            &Poses::default(),
            SubtitleTheme::Comic,
            Placement::Bottom,
            output,
        );
        let across = i64::from(image.canvas.width());
        let top = |from: i64, to: i64| {
            (0..image.canvas.height())
                .find(|y| (from..to).any(|x| image.canvas.pixel(x as u32, *y).a > 128))
                .unwrap()
        };
        let (start, end) = (top(0, across / 4), top(across * 3 / 4, across));
        let rise = f64::from(start) - f64::from(end);
        let wanted = 2.0_f64.to_radians().tan() * across as f64;
        assert!(
            rise > wanted * 0.55 && rise < wanted,
            "{rise} px over {across}"
        );
    }

    /// D-258. A hop lifts the word being said, and no other.
    #[test]
    fn a_hop_lifts_one_word() {
        let output = out();
        let words = in_a_row(&["one", "two", "three"]);
        let top_of_lit = |below| {
            let mut poses = vec![Pose::AT_REST; 2];
            poses[1].below = below;
            let poses = Poses {
                cue: Pose::AT_REST,
                words: poses,
            };
            let theme = SubtitleTheme::Bounce;
            let image = render_words(&words, Some(1), &poses, theme, Placement::Bottom, output);
            let top = |lit: bool| {
                let yellow = |p: Rgba| p.a > 200 && p.r > 200 && (p.b < 60) == lit;
                (0..image.canvas.height())
                    .find(|y| (0..image.canvas.width()).any(|x| yellow(image.canvas.pixel(x, *y))))
                    .map(|y| image.y + i64::from(y))
            };
            (top(true).unwrap(), top(false).unwrap())
        };
        let (still, others) = top_of_lit(0.0);
        let (up, unmoved) = top_of_lit(-0.1);
        let em = SubtitleTheme::Bounce.on_frame(output).size;
        assert!(
            ((still - up) as f64 - em * 0.1).abs() <= 1.5,
            "{still} {up}"
        );
        assert_eq!(others, unmoved);
    }

    /// D-258. A word at the top of its hop, both ends of a line that slants and
    /// the box round the words are inside the place the caption claims: what is
    /// written in the picture is kept clear of the caption by that and nothing
    /// else. Seen on the author's own page: the box of `bubble` was over the
    /// tops of the letters its words had stepped aside for.
    #[test]
    fn a_hop_a_slant_and_a_box_are_inside_the_place_they_claim() {
        for aspect in Aspect::ALL {
            let output = OutputSpec::new(aspect, 1080, 30).expect("a size it renders");
            let height = f64::from(output.height());
            for (theme, words) in [
                (SubtitleTheme::Bounce, "HIDDEN HILL"),
                (SubtitleTheme::Comic, "SHE MISSED THE LAST FERRY HOME"),
                (SubtitleTheme::Bubble, "Seven small paper boats"),
            ] {
                let look = theme.highlight().expect("it lights a word");
                let words: Vec<&str> = words.split(' ').collect();
                let mut up = vec![Pose::AT_REST; words.len()];
                up[0].below = -look.hop;
                let poses = Poses {
                    cue: Pose::AT_REST,
                    words: up,
                };
                for placement in [Placement::Bottom, Placement::Top] {
                    let own = theme.area(placement, output);
                    let image =
                        render_words(&in_a_row(&words), Some(0), &poses, theme, placement, output);
                    let rows: Vec<u32> = (0..image.canvas.height())
                        .filter(|y| {
                            (0..image.canvas.width())
                                .map(|x| image.canvas.pixel(x, *y))
                                .any(|p| p.a > 200 && p.r > 200)
                        })
                        .collect();
                    let y = |row: u32| (image.y + i64::from(row)) as f64 / height;
                    let (top, bottom) = (y(rows[0]), y(rows[rows.len() - 1]));
                    // To the pixel a row is rounded to, and the little by which
                    // letters made with a brush are not all of one height.
                    let off = (1.0 + 0.02 * theme.on_frame(output).size) / height;
                    assert!(
                        top >= own.top - off && bottom <= own.bottom + off,
                        "{theme} {aspect} {placement:?}: from {top:.4} to {bottom:.4} of {own:?}"
                    );
                }
            }
        }
    }

    /// D-258. A picture made smaller is averaged by how solid each pixel is. Its
    /// clear pixels are black underneath, and counted as they are they would
    /// draw a dark line round everything.
    #[test]
    fn a_caption_being_moved_grows_no_dark_edge() {
        let mut canvas = Canvas::new(40, 20);
        for y in 5..15 {
            for x in 5..35 {
                // Half of it as solid as an edge or a shadow is.
                let solid = if x < 20 { 255 } else { 90 };
                canvas.blend(x, y, Rgba::new(100, 100, 100, 255), solid);
            }
        }
        let image = WordsImage {
            canvas,
            x: 100,
            y: 50,
        };
        let pose = Pose {
            scale: 0.73,
            below: 0.3,
            solid: 0.6,
        };
        let moved = image.moved(pose, 11.0, 3.0, (120.0, 60.0));
        let pixels = moved.canvas.pixels.as_chunks::<4>().0;
        let mut edges = 0;
        for [r, g, b, a] in pixels.iter().filter(|pixel| pixel[3] > 0) {
            // To the rounding of a pixel that is hardly there.
            let off = [r, g, b].map(|own| own.abs_diff(100));
            assert!(off.iter().all(|off| *off <= 1), "{r} {g} {b}, {a} solid");
            edges += usize::from(*a < 50);
        }
        assert!(edges > 20, "nothing in between was looked at");
        assert_eq!(pixels.iter().map(|p| p[3]).max(), Some(153));
    }

    fn out() -> OutputSpec {
        OutputSpec::new(Aspect::Landscape16x9, 1080, 30).expect("1080p")
    }

    /// The property the whole module exists for: ink appears, and it appears
    /// where a subtitle belongs.
    #[test]
    fn a_cue_puts_ink_on_the_canvas() {
        let image = render_cue(
            "The tide came in before dawn.",
            SubtitleTheme::Classic,
            Placement::Bottom,
            out(),
        );
        assert_eq!(image.canvas.width(), 1920, "always the full frame width");
        assert!(image.canvas.height() > 0);

        let ink = image
            .canvas
            .bytes()
            .chunks_exact(4)
            .filter(|p| p[3] > 0)
            .count();
        assert!(
            ink > 500,
            "only {ink} non-transparent pixels — nothing drew"
        );

        // Bottom placement, on a 1080-high frame, belongs in the bottom third.
        assert!(
            image.y > 1080 / 2,
            "a bottom caption at y={} is not at the bottom",
            image.y
        );
        assert!(
            image.y + image.canvas.height() <= 1080,
            "the band runs off the frame: y={} h={}",
            image.y,
            image.canvas.height()
        );
    }

    #[test]
    fn top_placement_goes_to_the_top() {
        let image = render_cue("Up here.", SubtitleTheme::Classic, Placement::Top, out());
        assert!(image.y < 1080 / 3, "top caption at y={}", image.y);
    }

    /// Every theme has to survive every aspect (D-070) without running off the
    /// frame or drawing nothing.
    #[test]
    fn every_theme_draws_inside_every_frame() {
        let text = "The harbour was already full of them, and the light was going.";
        for aspect in [
            Aspect::Landscape16x9,
            Aspect::Portrait9x16,
            Aspect::Square1x1,
        ] {
            let output = OutputSpec::new(aspect, 720, 30).expect("720 is valid at every aspect");
            for theme in SubtitleTheme::ALL {
                for placement in Placement::ALL {
                    let image = render_cue(text, theme, placement, output);
                    assert_eq!(image.canvas.width(), output.width(), "{theme} {aspect}");
                    assert!(
                        image.y + image.canvas.height() <= output.height() + 64,
                        "{theme} {placement} at {aspect}: y={} h={} frame={}",
                        image.y,
                        image.canvas.height(),
                        output.height()
                    );
                    let ink = image
                        .canvas
                        .bytes()
                        .chunks_exact(4)
                        .filter(|p| p[3] > 8)
                        .count();
                    assert!(ink > 200, "{theme} {placement} at {aspect} drew nothing");
                }
            }
        }
    }

    /// The band theme is flush to the frame edge. A gap under it is the exact
    /// defect the asymmetric bleed calculation exists to prevent, and it is
    /// invisible in a unit test unless something asserts it.
    #[test]
    fn the_band_theme_sits_flush_against_the_frame_edge() {
        let image = render_cue("Flush.", SubtitleTheme::Band, Placement::Bottom, out());
        assert_eq!(
            image.y + image.canvas.height(),
            1080,
            "the band must reach the bottom edge exactly"
        );
        // And the bottom row must actually be painted, not transparent bleed.
        let bottom = image.canvas.height() - 1;
        let opaque = (0..image.canvas.width())
            .filter(|&x| image.canvas.pixel(x, bottom).a > 128)
            .count();
        assert!(
            opaque > 1900,
            "the bottom row of the band is not solid: {opaque} of 1920"
        );
    }

    /// Long text wraps rather than running off the side.
    /// D-248. Captions that keep clear of a sign are the same captions, further
    /// in from the edge they are at by what was asked for, in every look and at
    /// every moment.
    #[test]
    fn a_lifted_caption_is_the_same_caption_further_in() {
        let output = out();
        for theme in SubtitleTheme::ALL {
            for placement in Placement::ALL {
                let at = |lift: f64| SubtitleSpec {
                    theme,
                    placement,
                    lift,
                    cues: cut("The ferry came in late.", 3.0, theme, output, None, None).cues,
                };
                let (own, lifted) = (at(0.0), at(0.1));
                for seconds in [0.02, 0.6, 1.4] {
                    let own = shown_at(&own, seconds, output).expect("a caption");
                    let lifted = shown_at(&lifted, seconds, output).expect("a caption");
                    assert!(lifted.canvas == own.canvas && lifted.x == own.x, "{theme}");
                    let further_in = match placement {
                        Placement::Bottom => own.y - lifted.y,
                        Placement::Top => lifted.y - own.y,
                    };
                    assert_eq!(further_in, 108, "{theme} {placement} at {seconds}");
                }
            }
        }
    }

    /// D-248. Where a look says its captions go is where their letters are, at
    /// both ends and in every shape of film — which is what it is asked before
    /// a caption is moved off a sign. And it is not said generously: a full
    /// caption reaches most of the way across what it claims.
    #[test]
    fn a_captions_letters_are_inside_the_place_it_claims() {
        // One letter after another as wide as they come, in English and in
        // Hindi, whose marks go over the letters and under them, and a line
        // that fits on one. With each, how far its marks reach, in type sizes.
        let texts = [
            (
                "Mwomwo Wamwemm swam womwam wamwom mwomm awm Mwamwom wommaw mammow.",
                0.0,
            ),
            (
                "घाटी के ऊपर बर्फ़ गिर रही थी और बूढ़ा चौकीदार दीया लेकर बाहर निकला।",
                0.2,
            ),
            ("It rained.", 0.0),
        ];
        for aspect in Aspect::ALL {
            let output = OutputSpec::new(aspect, 1080, 30).expect("a size it renders");
            let (w, h) = (f64::from(output.width()), f64::from(output.height()));
            for theme in [
                SubtitleTheme::Episode,
                SubtitleTheme::Follow,
                SubtitleTheme::Float,
            ] {
                for placement in [Placement::Bottom, Placement::Top] {
                    let own = theme.area(placement, output);
                    let (mut widest, mut tallest) = (0.0_f64, 0.0_f64);
                    for (text, marks) in texts {
                        // And a pixel for the row they were rounded to.
                        let marks = (marks * theme.on_frame(output).size + 1.0) / h;
                        let cues = cut(text, 6.0, theme, output, None, None).cues;
                        assert!(!cues.is_empty());
                        for cue in cues {
                            let seconds = (cue.start + cue.end) / 2.0;
                            let spec = SubtitleSpec {
                                theme,
                                placement,
                                lift: 0.0,
                                cues: vec![cue],
                            };
                            let image = shown_at(&spec, seconds, output).expect("it is up");
                            // The letters, and not the shadow under them.
                            let letter = |p: Rgba| p.a == 255 && p.r > 200;
                            let (left, right) = columns(&image, letter).expect("letters");
                            let rows: Vec<u32> = (0..image.canvas.height())
                                .filter(|y| {
                                    (0..image.canvas.width())
                                        .any(|x| letter(image.canvas.pixel(x, *y)))
                                })
                                .collect();
                            let x = |column: u32| (image.x + i64::from(column)) as f64 / w;
                            let y = |row: u32| (image.y + i64::from(row)) as f64 / h;
                            let (top, bottom) = (y(rows[0]), y(rows[rows.len() - 1]));
                            assert!(
                                x(left) >= own.left
                                    && x(right) <= own.right
                                    && top >= own.top - marks
                                    && bottom <= own.bottom + marks,
                                "{theme} {aspect} {placement:?} {text:?}: letters from {:.3},{top:.3} \
                                 to {:.3},{bottom:.3}, and it claims {own:?}",
                                x(left),
                                x(right),
                            );
                            widest = widest.max(x(right) - x(left));
                            tallest = tallest.max(bottom - top);
                        }
                    }
                    assert!(
                        widest > 0.7 * (own.right - own.left)
                            && tallest > 0.9 * (own.bottom - own.top),
                        "{theme} {aspect}: {widest:.3} by {tallest:.3} of {own:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn a_long_cue_wraps_within_the_theme_width() {
        let long = "By seven the harbour was full, and the boats that had waited \
                    all winter went out one after another into a flat grey sea.";
        let image = render_cue(long, SubtitleTheme::Boxed, Placement::Bottom, out());

        // Find the leftmost and rightmost painted columns.
        let mut left = u32::MAX;
        let mut right = 0u32;
        for y in 0..image.canvas.height() {
            for x in 0..image.canvas.width() {
                if image.canvas.pixel(x, y).a > 16 {
                    left = left.min(x);
                    right = right.max(x);
                }
            }
        }
        assert!(left < right, "nothing drew");
        assert!(left > 4, "the caption touches the left edge at x={left}");
        assert!(
            right < 1920 - 4,
            "the caption touches the right edge at x={right}"
        );
        // Two lines of this theme, at 0.046 of 1080, is a band of a few hundred
        // pixels — not one enormous line.
        assert!(
            image.canvas.height() > 90 && image.canvas.height() < 400,
            "unexpected band height {}",
            image.canvas.height()
        );
    }

    /// A cue with more words than the theme's line budget shrinks the type
    /// rather than dropping the words.
    #[test]
    fn an_overlong_cue_shrinks_rather_than_truncates() {
        let short = render_cue("Short.", SubtitleTheme::Classic, Placement::Bottom, out());
        let long = render_cue(
            "An unusually long single caption that has considerably more words in \
             it than this theme's two-line budget was ever designed to hold at all.",
            SubtitleTheme::Classic,
            Placement::Bottom,
            out(),
        );
        let short_ink = short
            .canvas
            .bytes()
            .chunks_exact(4)
            .filter(|p| p[3] > 0)
            .count();
        let long_ink = long
            .canvas
            .bytes()
            .chunks_exact(4)
            .filter(|p| p[3] > 0)
            .count();
        assert!(
            long_ink > short_ink * 3,
            "the long cue drew {long_ink} against {short_ink} — words were dropped"
        );
    }

    /// The light theme really is light, and the loud one really is yellow.
    /// Cheap, and it catches a theme table edited into nonsense.
    #[test]
    fn a_themes_colours_reach_the_pixels() {
        let card = render_cue("Print.", SubtitleTheme::Card, Placement::Bottom, out());
        let bright = card
            .canvas
            .bytes()
            .chunks_exact(4)
            .filter(|p| p[3] > 200 && p[0] > 220 && p[1] > 220 && p[2] > 220)
            .count();
        assert!(bright > 1000, "the card theme has no light plate: {bright}");

        let punch = render_cue("Loud.", SubtitleTheme::Punch, Placement::Bottom, out());
        let yellow = punch
            .canvas
            .bytes()
            .chunks_exact(4)
            .filter(|p| p[3] > 200 && p[0] > 200 && p[1] > 160 && p[2] < 90)
            .count();
        assert!(yellow > 200, "the punch theme is not yellow: {yellow}");
    }

    /// Same input, same pixels — the property the segment cache rests on
    /// (D-043) and that D-077 asserts for the film as a whole.
    #[test]
    fn rendering_is_deterministic() {
        let once = render_cue("Twice.", SubtitleTheme::Boxed, Placement::Bottom, out());
        let again = render_cue("Twice.", SubtitleTheme::Boxed, Placement::Bottom, out());
        assert_eq!(once, again);
    }

    /// Text the operator can type: an emoji the font has no glyph for, a
    /// right-to-left fragment, a very long unbreakable token. None of these
    /// may panic, and none may produce an empty band.
    #[test]
    fn awkward_text_does_not_panic() {
        for text in [
            "Caf\u{e9} \u{2014} na\u{ef}ve r\u{e9}sum\u{e9}",
            "\u{1f680} launch \u{1f30a}",
            "\u{5317}\u{4eac} \u{306e} \u{5199}\u{771f}",
            "Llanfairpwllgwyngyllgogerychwyrndrobwllllantysiliogogogoch",
            "\"Quoted.\" (Bracketed.) [Also.]",
            "   ",
        ] {
            let image = render_cue(text, SubtitleTheme::Classic, Placement::Bottom, out());
            assert!(image.canvas.height() > 0, "empty band for {text:?}");
        }
    }

    /// The preview is a real frame drawn by the real renderer, so it must be
    /// fully opaque and must actually contain the caption.
    #[test]
    fn the_preview_is_an_opaque_frame_with_the_caption_in_it() {
        let small = OutputSpec::new(Aspect::Landscape16x9, 360, 30).expect("360p");
        let theme = SubtitleTheme::Band;
        let spec = SubtitleSpec {
            theme,
            placement: Placement::Bottom,
            lift: 0.0,
            cues: cut("A quiet morning.", 2.0, theme, small, None, None).cues,
        };
        let canvas = preview(&spec, 1.0, small);
        assert_eq!((canvas.width(), canvas.height()), (640, 360));
        assert!(
            canvas.bytes().chunks_exact(4).all(|p| p[3] == 255),
            "a preview frame must be opaque"
        );
        // The band theme paints a near-black bar; the gradient never is.
        let dark = canvas
            .bytes()
            .chunks_exact(4)
            .filter(|p| p[0] < 40 && p[1] < 40 && p[2] < 40)
            .count();
        assert!(
            dark > 2000,
            "the caption is missing from the preview: {dark}"
        );
    }

    /// Source-over on straight alpha, checked at the two ends and the middle.
    #[test]
    fn blending_is_source_over() {
        let mut canvas = Canvas::new(3, 1);
        canvas.blend(0, 0, Rgba::new(255, 0, 0, 255), 255);
        assert_eq!(canvas.pixel(0, 0), Rgba::new(255, 0, 0, 255));

        // Opaque white over opaque red is white.
        canvas.blend(0, 0, Rgba::new(255, 255, 255, 255), 255);
        assert_eq!(canvas.pixel(0, 0), Rgba::new(255, 255, 255, 255));

        // Zero coverage changes nothing.
        canvas.blend(1, 0, Rgba::new(255, 255, 255, 255), 0);
        assert_eq!(canvas.pixel(1, 0), Rgba::NONE);

        // Half-covered black over nothing is half-alpha black.
        canvas.blend(2, 0, Rgba::new(0, 0, 0, 255), 128);
        assert_eq!(canvas.pixel(2, 0).a, 128);
    }

    /// A two-line caption is two comparable lines, not a full line over an
    /// orphan. Measured on the mask, because "looks balanced" is exactly the
    /// kind of claim that needs a number.
    #[test]
    fn a_two_line_cue_is_balanced() {
        let image = render_cue(
            "The tide came in before dawn, and by seven the harbour was full.",
            SubtitleTheme::Classic,
            Placement::Bottom,
            out(),
        );
        // Painted width of the top half against the bottom half of the band.
        let half = image.canvas.height() / 2;
        let mut widths = [0u32; 2];
        for (band, width) in widths.iter_mut().enumerate() {
            let (mut left, mut right) = (u32::MAX, 0u32);
            let rows = if band == 0 {
                0..half
            } else {
                half..image.canvas.height()
            };
            for y in rows {
                for x in 0..image.canvas.width() {
                    if image.canvas.pixel(x, y).a > 16 {
                        left = left.min(x);
                        right = right.max(x);
                    }
                }
            }
            *width = right.saturating_sub(if left == u32::MAX { right } else { left });
        }
        let (a, b) = (widths[0].min(widths[1]), widths[0].max(widths[1]));
        assert!(a > 0 && b > 0, "expected two painted lines: {widths:?}");
        assert!(
            f64::from(a) / f64::from(b) > 0.55,
            "line widths {widths:?} are a full line over an orphan"
        );
    }

    /// A disc, not a square: the corner of the bounding box must stay empty.
    #[test]
    fn dilation_is_round() {
        let mut mask = Mask::new(21, 21);
        mask.raise(10, 10, 255);
        let grown = mask.dilate(6);
        assert_eq!(grown.get(10, 4), 255, "straight up, within the radius");
        assert_eq!(grown.get(4, 4), 0, "the diagonal corner is outside a disc");
    }

    /// D-130. The fast dilation is the **same** dilation.
    ///
    /// `dilate` used to walk a list of every offset inside the disc, for every
    /// pixel. It now walks the disc's horizontal chords, which is the same set
    /// of pixels reached a different way — so this asserts the two agree
    /// exactly, on shapes chosen to catch the ways a decomposition goes wrong:
    /// the edges, a single dot, a diagonal, and radii either side of a whole
    /// number of pixels.
    #[test]
    fn the_decomposed_dilation_matches_the_disc_it_replaced() {
        /// The original implementation, kept here as the definition of right.
        fn by_offsets(mask: &Mask, radius: usize) -> Mask {
            if radius == 0 {
                return mask.clone();
            }
            let r = radius as isize;
            let mut disc = Vec::new();
            for dy in -r..=r {
                for dx in -r..=r {
                    if dx * dx + dy * dy <= r * r {
                        disc.push((dx, dy));
                    }
                }
            }
            let mut out = Mask::new(mask.width, mask.height);
            for y in 0..mask.height {
                for x in 0..mask.width {
                    let mut best = 0u8;
                    for &(dx, dy) in &disc {
                        let sx = x as isize + dx;
                        let sy = y as isize + dy;
                        if sx < 0 || sy < 0 {
                            continue;
                        }
                        best = best.max(mask.get(sx as usize, sy as usize));
                    }
                    out.a[y * mask.width + x] = best;
                }
            }
            out
        }

        let mut shapes = Vec::new();

        // A single dot in the middle: the disc's own shape, drawn.
        let mut dot = Mask::new(31, 31);
        dot.a[15 * 31 + 15] = 255;
        shapes.push(("a dot", dot));

        // Ink in every corner and along both edges, where an offset can fall
        // outside the mask and a chord can be clipped wrongly.
        let mut edges = Mask::new(24, 18);
        for x in 0..24 {
            edges.a[x] = 200;
            edges.a[17 * 24 + x] = 90;
        }
        for y in 0..18 {
            edges.a[y * 24] = 255;
            edges.a[y * 24 + 23] = 40;
        }
        shapes.push(("the edges", edges));

        // A diagonal, and a range of greys — dilation is a maximum, not a
        // presence test, so the values have to travel too.
        let mut diagonal = Mask::new(29, 29);
        for i in 0..29 {
            diagonal.a[i * 29 + i] = (i * 8) as u8;
        }
        shapes.push(("a diagonal", diagonal));

        // Nothing at all, which must stay nothing.
        shapes.push(("an empty band", Mask::new(20, 12)));

        for (name, shape) in &shapes {
            for radius in [0usize, 1, 2, 3, 5, 8, 13] {
                let fast = shape.dilate(radius);
                let slow = by_offsets(shape, radius);
                assert_eq!(
                    fast.a, slow.a,
                    "{name} at radius {radius}: the decomposition is not the \
                     same kernel"
                );
            }
        }
    }

    /// D-130. The running-sum blur is the **same** blur, edges included.
    ///
    /// A box blur on a running sum is only equal to the naive one if the
    /// window is treated identically at the borders — where samples fall off
    /// the end, and where the divisor stays `2r+1` rather than shrinking. Those
    /// are exactly the places an off-by-one hides, and getting one wrong would
    /// change every shadow in every rendered frame by a shade nobody would
    /// notice until they compared two builds.
    #[test]
    fn the_running_sum_blur_matches_the_one_it_replaced() {
        /// The original implementation, kept as the definition of right.
        fn by_resumming(mask: &Mask, radius: usize) -> Mask {
            let mut mid = Mask::new(mask.width, mask.height);
            let span = (radius * 2 + 1) as u32;
            for y in 0..mask.height {
                for x in 0..mask.width {
                    let mut sum = 0u32;
                    for k in 0..=radius * 2 {
                        let sx = x as isize + k as isize - radius as isize;
                        if sx >= 0 {
                            sum += u32::from(mask.get(sx as usize, y));
                        }
                    }
                    mid.a[y * mask.width + x] = u8::try_from(sum / span).unwrap_or(255);
                }
            }
            let mut out = Mask::new(mask.width, mask.height);
            for y in 0..mask.height {
                for x in 0..mask.width {
                    let mut sum = 0u32;
                    for k in 0..=radius * 2 {
                        let sy = y as isize + k as isize - radius as isize;
                        if sy >= 0 {
                            sum += u32::from(mid.get(x, sy as usize));
                        }
                    }
                    out.a[y * mask.width + x] = u8::try_from(sum / span).unwrap_or(255);
                }
            }
            out
        }

        let mut shapes = Vec::new();

        let mut block = Mask::new(23, 19);
        for y in 5..14 {
            for x in 6..17 {
                block.a[y * 23 + x] = 255;
            }
        }
        shapes.push(("a block", block));

        // Ink hard against all four edges, which is where the window runs off.
        let mut edges = Mask::new(17, 13);
        for x in 0..17 {
            edges.a[x] = 255;
            edges.a[12 * 17 + x] = 128;
        }
        for y in 0..13 {
            edges.a[y * 17] = 200;
            edges.a[y * 17 + 16] = 64;
        }
        shapes.push(("the edges", edges));

        let mut dot = Mask::new(15, 15);
        dot.a[7 * 15 + 7] = 255;
        shapes.push(("a dot", dot));

        shapes.push(("nothing", Mask::new(11, 9)));

        for (name, shape) in &shapes {
            // Radii past the mask's own size too: the window is then wider than
            // the data, which is the case most likely to be wrong.
            for radius in [0usize, 1, 2, 3, 6, 10, 20] {
                assert_eq!(
                    shape.box_blur(radius).a,
                    by_resumming(shape, radius).a,
                    "{name} at radius {radius}: the running sum is not the same blur"
                );
            }
        }
    }

    /// D-124. The font is compiled into the binary, so the licence has to be
    /// distributed with the binary — the OFL's condition 2 asks that *"each
    /// copy contains the above copyright notice and this license"*.
    ///
    /// Asserted against the licence file the fonts came with, not against a
    /// copy of the words, so the notice cannot drift away from what is actually
    /// embedded. Replace the fonts and this fails until the notice is updated,
    /// which is the point: `include_bytes!` makes the obligation invisible at
    /// the call site, and nothing else in the build would notice.
    /// D-157. Hindi is drawn, not boxed.
    ///
    /// Two defects in one line of text, and this asserts both. **Coverage**:
    /// Inter has no Devanagari at all, so every character used to come out as
    /// Inter's `.notdef` — which is a box with the words NO GLYPH in it, so a
    /// Hindi caption rendered as a row of little warning labels. **Shaping**:
    /// a font with the glyphs is not enough, because `स` + `्` + `त` is one
    /// conjunct and a matra is not drawn where its character sits.
    #[test]
    fn a_hindi_caption_is_drawn_by_a_face_that_has_it_and_is_shaped() {
        let hindi = "नमस्ते दुनिया";
        let fonts = Fonts::for_weight(Weight::Regular);

        // Coverage: the primary face has none of it, a bundled face has all of
        // it, and so nothing is reported as undrawable.
        for ch in hindi.chars().filter(|c| !c.is_whitespace()) {
            assert!(
                !fonts.faces[0].has(ch),
                "Inter has gained {ch:?}; this test's premise is gone"
            );
            assert!(
                fonts.faces[fonts.face_for(ch)].has(ch),
                "no bundled face draws {ch:?}"
            );
        }
        assert!(undrawable(hindi).is_empty(), "{:?}", undrawable(hindi));

        // Shaping: `नमस्ते` is six characters and five glyphs, because
        // `स` + `्` + `त` is one. Asserted as *fewer*, not as five: the count
        // is the font's business and a font update may change it, while "the
        // conjunct formed" is the property.
        let word = "नमस्ते";
        let face = fonts.face_for('न');
        assert!(
            fonts.faces[face].shaped,
            "the Devanagari face is not shaped"
        );
        let glyphs = fonts.shape(face, word);
        assert!(
            glyphs.len() < word.chars().count(),
            "no conjunct formed: {} glyphs for {} characters — the text went \
             through unshaped, which draws Hindi wrong even with the right font",
            glyphs.len(),
            word.chars().count()
        );
        assert!(
            glyphs.iter().all(|g| g.glyph != 0),
            "the shaper still produced a .notdef"
        );

        // And it reaches the frame: a Hindi cue has ink on it.
        let image = render_cue(hindi, SubtitleTheme::Boxed, Placement::Bottom, out());
        assert!(
            image.canvas.bytes().chunks_exact(4).any(|p| p[3] > 0),
            "a Hindi cue drew nothing at all"
        );
    }

    /// D-208. The heavy themes draw in Montserrat, and lose nothing by it.
    ///
    /// Montserrat covers less than Inter. A stack of Montserrat alone would
    /// draw some character of a `recap` caption as a `.notdef` box while
    /// [`undrawable`] — which asks the Regular stack — said nothing, so the
    /// warning and the frame would disagree. Inter Bold behind it is what keeps
    /// them agreeing, and this asserts it over every character Inter draws
    /// rather than over one example a font update could quietly add.
    #[test]
    fn a_heavy_theme_draws_in_montserrat_and_falls_back_to_inter() {
        let fonts = Fonts::for_weight(Weight::Heavy);
        assert_eq!(fonts.face_for('a'), 0, "Latin is Montserrat's");

        let inter = Fonts::for_weight(Weight::Bold);
        let mut fell_through = 0usize;
        for ch in (0x20u32..0x3000).filter_map(char::from_u32) {
            if !inter.faces[0].has(ch) {
                continue;
            }
            let face = fonts.face_for(ch);
            assert!(
                fonts.faces[face].has(ch),
                "{ch:?} is Inter's and fell to a box"
            );
            fell_through += usize::from(face > 0);
        }
        assert!(
            fell_through > 0,
            "Montserrat now covers everything Inter does; the fallback is untested"
        );
        assert!(
            fonts.faces[fonts.face_for('न')].has('न'),
            "Devanagari fell to a box"
        );

        for theme in [
            SubtitleTheme::Recap,
            SubtitleTheme::Bold,
            SubtitleTheme::Glow,
            SubtitleTheme::Pill,
        ] {
            assert_eq!(theme.style().weight, Weight::Heavy, "{theme}");
            let image = render_cue("λόγος и नमस्ते", theme, Placement::Bottom, out());
            assert!(
                image.canvas.bytes().chunks_exact(4).any(|p| p[3] > 0),
                "{theme} drew nothing"
            );
        }
    }

    /// D-208. A one-line theme keeps every word of a cue too long for a line.
    ///
    /// `cues` lengthens a cue rather than let it flicker (D-116), so a theme
    /// that asks for one line can be handed three lines' worth. The band must
    /// then grow, not clip: the same text drawn at a wider frame fits in fewer
    /// lines, so a narrow frame's band is the taller one.
    #[test]
    fn a_one_line_theme_takes_a_second_line_rather_than_losing_words() {
        let long =
            "Only three players worldwide were chosen to test the experimental neural system";
        let one = render_cue(
            "Only three players",
            SubtitleTheme::Recap,
            Placement::Bottom,
            out(),
        );
        let many = render_cue(long, SubtitleTheme::Recap, Placement::Bottom, out());
        assert!(
            many.canvas.height() > one.canvas.height(),
            "a cue longer than one line drew in a band no taller than one line \
             ({} against {}) — words were lost",
            many.canvas.height(),
            one.canvas.height()
        );
    }

    /// D-208. A word wider than the frame is shrunk to fit, not cut off.
    ///
    /// Wrapping breaks between words, so one unbroken word is one line however
    /// long it is, and the line-count shrink never saw it. Asserted as ink on
    /// the band's two outer columns, which is where a clipped word shows.
    #[test]
    fn a_word_wider_than_the_frame_is_shrunk_to_fit() {
        let word = "Supercalifragilisticexpialidociousandthensomemorewithoutanyspaces";
        for theme in SubtitleTheme::ALL {
            let image = render_cue(word, theme, Placement::Bottom, out());
            let (w, h) = (
                image.canvas.width() as usize,
                image.canvas.height() as usize,
            );
            let bytes = image.canvas.bytes();
            if theme.style().backdrop == Backdrop::Band {
                continue; // a band is meant to touch both edges
            }
            for x in [0, w - 1] {
                let inked = (0..h).any(|y| bytes[(y * w + x) * 4 + 3] > 0);
                assert!(!inked, "{theme}: the word runs off the frame at x={x}");
            }
        }
    }

    /// D-157. Adding a script did not move a caption that already exists.
    ///
    /// These three numbers were taken from the build **before** the face stack
    /// and the shaper existed, and every one of them was unchanged by it. That
    /// is the promise: a film rendered last week re-renders to the same pixels
    /// this week, so nobody's burned-in captions shift because Hindi was made
    /// to work. It is why Latin is deliberately *not* shaped — one code path
    /// would be tidier and would move every caption ever burned in.
    #[test]
    fn a_latin_caption_is_byte_for_byte_what_it_was_before_hindi_worked() {
        for (text, expected) in [
            ("Hello world, this is a test.", 0x5c11_0c32_3c57_bcc3_u64),
            ("Wavy AVA To Yo, kerning pairs.", 0xfd9d_e51e_34a9_653d_u64),
        ] {
            let image = render_cue(text, SubtitleTheme::Boxed, Placement::Bottom, out());
            let got = spoonstill_core::hash::fnv1a(image.canvas.bytes());
            assert_eq!(
                got, expected,
                "{text:?} renders differently now — 0x{got:016x}. If this was \
                 deliberate, every caption in every film already made moves too"
            );
        }
    }

    /// D-157. A mark above the headline is not cut off against the band.
    ///
    /// The band's height comes from the ascent, and the ascent used to be
    /// Inter's whatever was being drawn. Devanagari's marks sit higher, so a
    /// band sized for Latin clips them — D-117's defect, in a different term of
    /// the same sum. Asserted as a property of the output: the top row of the
    /// image is empty, so nothing ran off the edge to reach it.
    #[test]
    fn a_devanagari_mark_is_not_clipped_against_the_top_of_the_band() {
        // Marks above the headline: the i-matra's hook, the anusvara dot, the
        // chandrabindu — the tallest things this script draws.
        let image = render_cue(
            "ऊँची चीज़ें, हिंदी की पंक्ति",
            SubtitleTheme::Classic,
            Placement::Bottom,
            out(),
        );
        let width = image.canvas.width() as usize;
        let top: Vec<u8> = image
            .canvas
            .bytes()
            .chunks_exact(4)
            .take(width)
            .map(|p| p[3])
            .collect();
        assert!(
            top.iter().all(|&a| a == 0),
            "ink reaches the first row of the band, so something taller than \
             the band was drawn and lost its top: {} of {width} pixels lit",
            top.iter().filter(|&&a| a > 0).count()
        );
    }

    /// D-157. A script nothing bundled can draw is named, not silently boxed.
    ///
    /// This is the honest half. Bundling every Noto face is tens of megabytes
    /// and the wrong trade for a batch renderer, so some scripts still come out
    /// as boxes — and an operator who is shown boxes and told nothing has no
    /// way to find out why. First-seen order and deduplicated, because one
    /// unsupported script produces the same handful of characters hundreds of
    /// times (D-145's one-line rule).
    #[test]
    fn a_character_no_bundled_face_can_draw_is_reported() {
        assert!(undrawable("Plain English, with punctuation — and 1234.").is_empty());
        assert!(undrawable("हिंदी में लिखा हुआ वाक्य").is_empty());

        // Bengali and Chinese are not bundled. Reported once each, in the
        // order they were met.
        let found = undrawable("চ chapter 中 চ 中");
        assert_eq!(found, vec!['চ', '中'], "{found:?}");

        // A space draws nothing wherever it comes from, and a zero-width
        // joiner is an instruction to the shaper rather than a mark on the
        // frame. Neither is a missing glyph.
        assert!(undrawable(" \t\n\u{200d}").is_empty());
    }

    #[test]
    fn the_notices_file_carries_the_licence_of_the_font_that_is_embedded() {
        let fonts = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/fonts");
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .and_then(std::path::Path::parent)
            .expect("the workspace root");

        let notices = std::fs::read_to_string(root.join("THIRD-PARTY-NOTICES.md"))
            .expect("THIRD-PARTY-NOTICES.md is at the workspace root");

        // Every family embedded, its licence file, and the copyright line the
        // OFL names separately from the licence body. A second family was
        // added by D-157, and the point of the loop is that a third cannot be
        // added without its licence following it.
        let families: [(&str, &str, &[&str]); 8] = [
            (
                "LICENSE-Inter.txt",
                "Copyright 2020 The Inter Project Authors",
                &["Inter-Regular.ttf", "Inter-SemiBold.ttf", "Inter-Bold.ttf"],
            ),
            (
                "LICENSE-NotoSansDevanagari.txt",
                "Copyright 2022 The Noto Project Authors",
                &[
                    "NotoSansDevanagari-Regular.ttf",
                    "NotoSansDevanagari-SemiBold.ttf",
                    "NotoSansDevanagari-Bold.ttf",
                ],
            ),
            (
                "LICENSE-Montserrat.txt",
                "Copyright 2024 The Montserrat.Git Project Authors",
                &["Montserrat-ExtraBold.ttf"],
            ),
            (
                "LICENSE-Fraunces.txt",
                "Copyright 2018 The Fraunces Project Authors",
                &["Fraunces-SemiBoldSoft.ttf", "Fraunces-BlackSoft.ttf"],
            ),
            (
                "LICENSE-BebasNeue.txt",
                "Copyright © 2010 by Dharma Type.",
                &["BebasNeue.ttf"],
            ),
            (
                "LICENSE-Orbitron.txt",
                "Copyright 2018 The Orbitron Project Authors",
                &["Orbitron.ttf"],
            ),
            (
                "LICENSE-Bangers.txt",
                "Copyright 2010 The Bangers Project Authors",
                &["Bangers.ttf"],
            ),
            (
                "LICENSE-NotoSans.txt",
                "Copyright 2022 The Noto Project Authors",
                &["NotoSans-Black.ttf"],
            ),
        ];
        for entry in std::fs::read_dir(&fonts).expect("the fonts") {
            let name = entry.expect("a font").file_name();
            let name = name.to_string_lossy();
            assert!(
                !name.ends_with(".ttf") || families.iter().any(|own| own.2.contains(&&*name)),
                "{name} ships, and its licence is not looked for here"
            );
        }
        for (licence, copyright, weights) in families {
            let text = std::fs::read_to_string(fonts.join(licence))
                .unwrap_or_else(|e| panic!("the fonts ship with {licence}: {e}"));
            assert!(
                notices.contains(text.trim()),
                "the notices file no longer contains {licence} — update \
                 THIRD-PARTY-NOTICES.md from \
                 crates/spoonstill-media/assets/fonts/{licence}"
            );
            assert!(
                notices.contains(copyright),
                "the copyright notice for {licence} is missing"
            );
            for weight in weights {
                assert!(
                    fonts.join(weight).exists(),
                    "{weight} is embedded by name in this file"
                );
            }
        }
    }

    #[test]
    fn new_genre_themes_draw_in_their_faces_and_fall_back_cleanly() {
        let inter = Fonts::for_weight(Weight::SemiBold);
        for (theme, expected_weight) in [
            (SubtitleTheme::Stranger, Weight::SerifBlack),
            (SubtitleTheme::Storybook, Weight::Serif),
            (SubtitleTheme::Cinematic, Weight::Condensed),
            (SubtitleTheme::System, Weight::Tech),
        ] {
            assert_eq!(theme.style().weight, expected_weight, "{theme}");
            let fonts = Fonts::for_weight(expected_weight);
            assert_eq!(
                fonts.face_for('A'),
                0,
                "{theme}: Latin capitals use primary face"
            );
            for ch in (0x20u32..0x3000).filter_map(char::from_u32) {
                if !inter.faces[0].has(ch) {
                    continue;
                }
                let face = fonts.face_for(ch);
                assert!(
                    fonts.faces[face].has(ch),
                    "{theme}: {ch:?} is Inter's and fell to a box"
                );
            }
            assert!(
                fonts.faces[fonts.face_for('न')].has('न'),
                "{theme}: Devanagari fell to a box"
            );
            let image = render_cue(
                "System Alert — λόγος — नमस्ते",
                theme,
                Placement::Bottom,
                out(),
            );
            assert!(
                image.canvas.bytes().chunks_exact(4).any(|p| p[3] > 0),
                "{theme} drew nothing"
            );
        }
    }

    #[test]
    fn tracking_widens_unshaped_runs_without_breaking_shaped_devanagari() {
        let plain = Fonts::with_tracking(Weight::Tech, 0.0);
        let tracked = Fonts::with_tracking(Weight::Tech, 0.12);
        let latin_plain = plain.measure("SYSTEM ONLINE", 48.0);
        let latin_tracked = tracked.measure("SYSTEM ONLINE", 48.0);
        assert!(
            latin_tracked > latin_plain + 50.0,
            "tracking did not widen Latin capitals: {latin_tracked} vs {latin_plain}"
        );
        // Shaped Devanagari words must never have tracking inserted between
        // conjuncts or matras, which would break the headline bar.
        let hindi_plain = plain.measure("नमस्ते", 48.0);
        let hindi_tracked = tracked.measure("नमस्ते", 48.0);
        assert!(
            (hindi_tracked - hindi_plain).abs() < 1e-4,
            "tracking altered shaped Devanagari width: {hindi_tracked} vs {hindi_plain}"
        );

        // Word-timed cues with tracking (`Cinematic`) must widen inter-word
        // spaces alongside inter-letter spaces so words do not run together.
        let one = render_words(
            &in_a_row(&["THEBLASTWAVE"]),
            None,
            &Poses::default(),
            SubtitleTheme::Cinematic,
            Placement::Bottom,
            out(),
        );
        let three = render_words(
            &in_a_row(&["THE", "BLAST", "WAVE"]),
            None,
            &Poses::default(),
            SubtitleTheme::Cinematic,
            Placement::Bottom,
            out(),
        );
        assert!(
            three.canvas.width() > one.canvas.width() + 65,
            "tracked word gaps collapsed into inter-letter spacing: {} vs {}",
            three.canvas.width(),
            one.canvas.width()
        );
    }

    /// D-228. `stranger` drew "OPENSHIS" and "ANDABIG": its edge took most of
    /// Fraunces's narrow space. The floor widens a space and nothing else.
    #[test]
    fn a_word_gap_widens_spaces_and_leaves_letters_alone() {
        let plain = Fonts::spaced(Weight::SerifBlack, 0.0, 0.0);
        let gapped = Fonts::spaced(Weight::SerifBlack, 0.0, 0.36);
        let px = 60.0;
        assert!(
            plain.measure(" ", px) < 0.36 * px,
            "the face's own space is already as wide as the floor, so this tests nothing"
        );
        assert!((gapped.measure(" ", px) - 0.36 * px).abs() < 1e-3);
        assert!(
            (gapped.measure("OPENS", px) - plain.measure("OPENS", px)).abs() < 1e-4,
            "the floor moved letters inside a word"
        );
        let extra = gapped.measure("A BIG BOY", px) - plain.measure("A BIG BOY", px);
        let per_gap = 0.36 * px - plain.measure(" ", px);
        assert!(
            (extra - 2.0 * per_gap).abs() < 1e-2,
            "two spaces should have widened by {per_gap} each, and the line grew {extra}"
        );
        // What is measured is what is drawn: the picture is wider by the same.
        let wide = |fonts: &Fonts| {
            let mut mask = Mask::new(900, 120);
            lay(fonts, &mut mask, "A BIG BOY", px, 10.0, 80.0, 255);
            (0..900)
                .rev()
                .find(|&x| (0..120).any(|y| mask.a[y * 900 + x] > 0))
                .expect("something was drawn")
        };
        let drawn = wide(&gapped) as f32 - wide(&plain) as f32;
        assert!(
            (drawn - extra).abs() <= 2.0,
            "measured {extra} wider and drew {drawn} wider"
        );
    }

    #[test]
    fn the_system_theme_draws_a_cyan_border_around_its_plate() {
        let image = render_cue(
            "Level up: strength awakened.",
            SubtitleTheme::System,
            Placement::Bottom,
            out(),
        );
        let cyan_border = image
            .canvas
            .bytes()
            .chunks_exact(4)
            .filter(|p| p[3] > 200 && p[0] < 40 && p[1] > 180 && p[2] > 230)
            .count();
        let navy_plate = image
            .canvas
            .bytes()
            .chunks_exact(4)
            .filter(|p| p[3] > 180 && p[0] < 30 && p[1] < 50 && p[2] > 35 && p[2] < 100)
            .count();
        assert!(
            cyan_border > 800,
            "System HUD cyan border missing: only {cyan_border} pixels"
        );
        assert!(
            navy_plate > 4000,
            "System HUD navy plate missing: only {navy_plate} pixels"
        );
    }

    /// D-259. White is somebody speaking and yellow is the telling, on the frame
    /// and not only in the plan.
    #[test]
    fn speech_is_drawn_white_and_the_telling_yellow() {
        let theme = SubtitleTheme::Dialogue;
        let text = "\"Is the harbour full?\" By seven, every boat was in.";
        let cues = cut(text, 4.0, theme, out(), None, None).cues;
        assert_eq!(cues.len(), 2, "{cues:?}");
        let spec = SubtitleSpec {
            theme,
            placement: Placement::Bottom,
            lift: 0.0,
            cues,
        };
        let (white, yellow) = ((254, 254, 254), (251, 235, 6));
        for (cue, own, other) in [
            (&spec.cues[0], white, yellow),
            (&spec.cues[1], yellow, white),
        ] {
            let when = (cue.start + cue.end) / 2.0;
            let image = shown_at(&spec, when, out()).expect("it is up");
            let (much, middle) = colour_at(&image, own);
            assert!(much > 3000, "{}: {much}", cue.text);
            assert_eq!(colour_at(&image, other).0, 0, "{}", cue.text);
            // It does not move, and is in the middle.
            let later = shown_at(&spec, cue.end - 0.05, out()).expect("it is up");
            assert_eq!(image, later);
            #[allow(clippy::cast_precision_loss)]
            let on_the_frame = image.x as f64 + middle;
            assert!((on_the_frame - 960.0).abs() < 25.0, "{on_the_frame}");
        }
    }
}
