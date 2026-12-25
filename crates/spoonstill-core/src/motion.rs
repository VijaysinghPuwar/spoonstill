//! The Ken Burns filter graph (D-030 … D-035). Pure. No I/O.
//!
//! This module is the whole reason the project has measurements. Every
//! constant in it is a number from `ffmpeg-findings.md`, taken on this machine,
//! and every ordering rule below removes a failure mode rather than bounding
//! one. The reference implementations in `plan/` each get at least one of these
//! wrong; see `ffmpeg-findings.md` §1–§3.
//!
//! # The emitted chain
//!
//! ```text
//! scale=<3*OUT_W>:<3*OUT_H>:force_original_aspect_ratio=increase:out_range=tv,
//! crop=<3*OUT_W>:<3*OUT_H>,
//! zoompan=z='<f(on)>':x='<expr>':y='<expr>':d=<N>:s=<OUT_W>x<OUT_H>:fps=<FPS>,
//! setparams=range=tv:color_primaries=bt709:color_trc=bt709:colorspace=bt709,
//! setsar=1,
//! format=yuv420p
//! ```
//!
//! A picture that is not the frame's shape is first drawn whole on a blurred
//! copy of itself, at the size of the crop (D-240); from `zoompan` on the chain
//! is the same.
//!
//! Why each position is fixed:
//!
//! - **Cover-fit before `zoompan`** (D-034). The prescale canvas is already at
//!   or above the output aspect in both axes, so `zoompan`'s window is
//!   structurally incapable of walking off the image. This is stronger than
//!   clamping the pan expressions afterwards.
//! - **`setsar=1` last, before `format`** (D-033). A 1999x1001 source produces
//!   SAR 30007:30000 without it, and a `setsar` placed earlier does not survive
//!   the motion filters.
//! - **The frame count is structural** (D-030). One still, no `-loop`, `d=N`,
//!   `-frames:v N`. The unbounded `-loop 1` form is the five-hour "hang".
//! - **`setparams` and `out_range=tv`** (D-037). Measured while building M1:
//!   a JPEG is full-range, and that range flag survives `format=yuv420p` all
//!   the way into the encoder, which then reports `yuvj420p`. Two segments from
//!   differently-ranged sources concat with exit 0 and different colour.

use crate::geometry::{Aspect, Fit, OutputSpec, SourceGeometry};
use crate::hash::fnv1a_fields;
use crate::lettering::Area;
use crate::living;
use crate::shot::{Ease, Key, Shot};
use core::fmt;

/// Colour normalization pinned into every segment (D-037).
///
/// Not cosmetic. `ffprobe` reporting `yuvj420p` instead of `yuv420p` is a
/// segment-profile mismatch, and per D-041 the concat demuxer will not mention
/// it.
const COLOUR: &str = "setparams=range=tv:color_primaries=bt709:color_trc=bt709:colorspace=bt709";

/// Recap Forge's grade (D-224), as FFmpeg's `eq`.
const GRADE: &str = "eq=saturation=1.10:contrast=1.07:brightness=0.008";

/// How much of its light a panel's backdrop keeps (D-240): film-maker's default,
/// 45% darker. Measured in the reference film at 0.54.
const BACKDROP: f64 = 0.55;

/// Recap Forge's `make_vignette` at the reference's 0.2 (D-224), as an FFmpeg
/// expression in a picture's `X`, `Y`, `W` and `H`: 1 within 45% of the way
/// from the middle to a corner, falling to 0.8 at the corners along a 1.6
/// power, measured on the frame's own proportions. FFmpeg's own `vignette`
/// was measured and does not have this shape — it darkens from the middle out
/// and, shaped to a 16:9 frame, turns the corners black.
const VIGNETTE: &str =
    "(1-0.2*pow(clip((hypot((X-W/2)/(W/2),(Y-H/2)/(H/2))/sqrt(2)-0.45)/0.55,0,1),1.6))";

/// [`VIGNETTE`] in Rust, for the frames spoonstill draws itself (D-247): how
/// much of its light the pixel `x`, `y` of a `w` by `h` plane keeps.
///
/// Written operation for operation as the expression is, so the two darken a
/// frame to the same bytes; `spoonstill-media` holds them to it.
#[must_use]
pub fn vignette(x: f64, y: f64, w: f64, h: f64) -> f64 {
    let (half_w, half_h) = (w / 2.0, h / 2.0);
    let from_middle = ((x - half_w) / half_w).hypot((y - half_h) / half_h) / 2f64.sqrt();
    1.0 - 0.2 * ((from_middle - 0.45) / 0.55).clamp(0.0, 1.0).powf(1.6)
}

/// How the camera moves across the still.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MotionKind {
    /// Push in: zoom rises from 1 to `1 + amount`.
    ZoomIn,
    /// Pull out: zoom falls from `1 + amount` to 1.
    ZoomOut,
    /// Track left: the window travels toward the left edge at fixed zoom.
    PanLeft,
    /// Track right: the window travels toward the right edge at fixed zoom.
    PanRight,
    /// Track up.
    PanUp,
    /// Track down.
    PanDown,
}

impl MotionKind {
    /// Every kind, in a fixed order.
    ///
    /// The order is load-bearing: [`MotionSpec::seeded`] indexes into it, so
    /// reordering this array silently re-rolls the motion of every existing
    /// scene in every existing project and invalidates the cache (D-035,
    /// D-043). Append, never reorder.
    pub const ALL: [MotionKind; 6] = [
        MotionKind::ZoomIn,
        MotionKind::ZoomOut,
        MotionKind::PanLeft,
        MotionKind::PanRight,
        MotionKind::PanUp,
        MotionKind::PanDown,
    ];

    /// Stable name, as accepted on the command line and stored in state.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            MotionKind::ZoomIn => "zoom-in",
            MotionKind::ZoomOut => "zoom-out",
            MotionKind::PanLeft => "pan-left",
            MotionKind::PanRight => "pan-right",
            MotionKind::PanUp => "pan-up",
            MotionKind::PanDown => "pan-down",
        }
    }

    /// Parse the command-line form.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        let normalized = text.trim().to_ascii_lowercase().replace(['_', ' '], "-");
        MotionKind::ALL
            .into_iter()
            .find(|k| k.as_str() == normalized)
    }

    /// Whether this kind holds zoom constant and translates instead.
    #[must_use]
    pub const fn is_pan(self) -> bool {
        matches!(
            self,
            MotionKind::PanLeft | MotionKind::PanRight | MotionKind::PanUp | MotionKind::PanDown
        )
    }
}

impl fmt::Display for MotionKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// The focal point a zoom converges on, and the cross-axis position of a pan.
///
/// Expressed as a fraction of the legal window travel in each axis, which is
/// what makes D-034 structural: `0.0` is flush with one edge, `1.0` flush with
/// the other, and there is no value that addresses a pixel outside the canvas.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Anchor {
    /// Dead centre — the classic Ken Burns push.
    Center,
    /// Top edge, horizontally centred.
    North,
    /// Bottom edge, horizontally centred.
    South,
    /// Left edge, vertically centred.
    West,
    /// Right edge, vertically centred.
    East,
    /// Top-left corner.
    NorthWest,
    /// Top-right corner.
    NorthEast,
    /// Bottom-left corner.
    SouthWest,
    /// Bottom-right corner.
    SouthEast,
}

impl Anchor {
    /// Every anchor, in a fixed order. Indexed by [`MotionSpec::seeded`], so
    /// this order is as load-bearing as [`MotionKind::ALL`].
    pub const ALL: [Anchor; 9] = [
        Anchor::Center,
        Anchor::North,
        Anchor::South,
        Anchor::West,
        Anchor::East,
        Anchor::NorthWest,
        Anchor::NorthEast,
        Anchor::SouthWest,
        Anchor::SouthEast,
    ];

    /// Position as `(x, y)` fractions of the legal travel, each in `[0, 1]`.
    #[must_use]
    pub const fn fractions(self) -> (f64, f64) {
        match self {
            Anchor::Center => (0.5, 0.5),
            Anchor::North => (0.5, 0.0),
            Anchor::South => (0.5, 1.0),
            Anchor::West => (0.0, 0.5),
            Anchor::East => (1.0, 0.5),
            Anchor::NorthWest => (0.0, 0.0),
            Anchor::NorthEast => (1.0, 0.0),
            Anchor::SouthWest => (0.0, 1.0),
            Anchor::SouthEast => (1.0, 1.0),
        }
    }

    /// Parse the manifest's `zoom_anchor` cell, or the command-line form.
    ///
    /// Compass names are canonical because they are what [`Self::as_str`]
    /// writes into state. The corner and edge synonyms are accepted because
    /// operators hand-write manifests (D-013) and `top_left` is what a person
    /// types; refusing it would be a validation error for a cell whose meaning
    /// was never in doubt. Separators are interchangeable for the same reason.
    ///
    /// `center`/`centre` both work. Nothing else is guessed at — an
    /// unrecognised cell is [`crate::ProblemKind::UnknownZoomAnchor`], never a
    /// silent fall back to centre (D-035).
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        let normalized = text.trim().to_ascii_lowercase().replace(['_', ' '], "-");
        Some(match normalized.as_str() {
            "center" | "centre" | "middle" | "c" => Anchor::Center,
            "north" | "top" | "n" => Anchor::North,
            "south" | "bottom" | "s" => Anchor::South,
            "west" | "left" | "w" => Anchor::West,
            "east" | "right" | "e" => Anchor::East,
            "north-west" | "top-left" | "left-top" | "nw" => Anchor::NorthWest,
            "north-east" | "top-right" | "right-top" | "ne" => Anchor::NorthEast,
            "south-west" | "bottom-left" | "left-bottom" | "sw" => Anchor::SouthWest,
            "south-east" | "bottom-right" | "right-bottom" | "se" => Anchor::SouthEast,
            _ => return None,
        })
    }

    /// Stable name.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Anchor::Center => "center",
            Anchor::North => "north",
            Anchor::South => "south",
            Anchor::West => "west",
            Anchor::East => "east",
            Anchor::NorthWest => "north-west",
            Anchor::NorthEast => "north-east",
            Anchor::SouthWest => "south-west",
            Anchor::SouthEast => "south-east",
        }
    }
}

impl fmt::Display for Anchor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Smallest zoom span worth rendering — below this the move reads as a static
/// frame with encoder noise.
pub const MIN_AMOUNT: f64 = 0.02;
/// Largest zoom span. Beyond ~50% the crop window is small enough that a
/// 3x prescale no longer guarantees unique frames (D-032 was measured at 10%).
pub const MAX_AMOUNT: f64 = 0.50;
/// The zoom span every benchmark in `ffmpeg-findings.md` was taken at.
pub const DEFAULT_AMOUNT: f64 = 0.10;

/// How the camera behaves through each shot and at each cut (D-220).
///
/// A property of the whole film, not of one scene: a film is rendered under one
/// camera and the choice is made once — `camera:` in `project.yaml`, `--camera`
/// on the command line, the Camera choice in the window.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Camera {
    /// The move runs at an even speed from the first frame to the last, and a
    /// cut is a cut. **The default, and it must stay the default**: every film
    /// made before D-220 was made with it, and a project that does not say
    /// `camera:` renders exactly the segments it always has.
    #[default]
    Classic,
    /// The recap-channel look (D-220, D-249): a film edited rather than shown.
    /// A cut is a cut; a passage of time may dissolve and a blow may land, no
    /// two of them within ten scenes ([`crate::accent`]). Each shot moves
    /// slowly toward what its picture is about ([`crate::shot`]), its near and
    /// far parts apart ([`crate::living`]), under the reference's grade.
    Recap,
}

impl Camera {
    /// Every camera, in the order a chooser should offer them.
    pub const ALL: [Camera; 2] = [Camera::Classic, Camera::Recap];

    /// The name in `project.yaml`, on the command line and in the cache key.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Camera::Classic => "classic",
            Camera::Recap => "recap",
        }
    }

    /// One line an operator can choose between.
    #[must_use]
    pub const fn description(self) -> &'static str {
        match self {
            Camera::Classic => {
                "A slow, even zoom or pan on every still, and a plain cut between them."
            }
            Camera::Recap => {
                "Clean cuts. Each picture moves slowly toward what matters in it and holds still when there are words to read; a jump in time may dissolve and a real blow may land, never two within ten scenes."
            }
        }
    }

    /// Parse the `camera:` value or `--camera`. Case-insensitive.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        let wanted = text.trim().to_ascii_lowercase();
        Camera::ALL
            .into_iter()
            .find(|camera| camera.as_str() == wanted)
    }
}

impl fmt::Display for Camera {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// One camera move: what it does, how far, and about which point.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MotionSpec {
    /// Which move.
    pub kind: MotionKind,
    /// Zoom span as a fraction, clamped to `[MIN_AMOUNT, MAX_AMOUNT]`.
    pub amount: f64,
    /// Focal point for zooms; cross-axis position for pans.
    pub anchor: Anchor,
    /// The seed this spec was derived from, carried so it can be written into
    /// state and the cache key (D-035, D-043). Zero when hand-specified.
    pub seed: u64,
    /// How the move is paced and what it is (D-220). [`Camera::Classic`]
    /// unless the film asked for another.
    pub camera: Camera,
    /// The move a [`Camera::Recap`] shot makes, planned for the whole film by
    /// [`crate::shot::plan`]. `None` for the plain camera, and for a Recap shot
    /// rendered on its own, which then makes its seeded move on an ease.
    pub shot: Option<Shot>,
}

/// Which rule decides a scene's Ken Burns move (D-153).
///
/// A film's motion is seeded rather than chosen, so changing the rule changes
/// every scene of every film made under the old one. D-140 refused the
/// improvement for exactly that reason and named this as the shape of the fix:
/// **the rule a project renders under is written in the project**, so an
/// existing folder keeps rendering the film it has always rendered and a new
/// one gets the better rule.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum MotionSeed {
    /// The original rule: `project id + scene index + content hash` (D-035).
    ///
    /// **The default, and it must stay the default.** A `project.yaml` with no
    /// `motion_seed:` key is every project made before D-153 existed, and the
    /// promise made to those is that they render exactly as they did.
    #[default]
    V1,
    /// `project id + occurrence + content hash` — no scene index (D-153).
    ///
    /// A photograph's move is a property of the photograph, so reordering a
    /// film re-encodes only the scenes whose *content* moved and changes the
    /// motion on none of the others. What `still new` writes into a fresh
    /// `project.yaml`.
    V2,
}

impl MotionSeed {
    /// The spelling used in `project.yaml` and in a log line.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            MotionSeed::V1 => "v1",
            MotionSeed::V2 => "v2",
        }
    }

    /// Parse the `motion_seed:` value. Case-insensitive, `v` optional.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        match text.trim().to_ascii_lowercase().trim_start_matches('v') {
            "1" => Some(MotionSeed::V1),
            "2" => Some(MotionSeed::V2),
            _ => None,
        }
    }
}

impl fmt::Display for MotionSeed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl MotionSpec {
    /// A hand-specified move. `amount` is clamped rather than rejected: an
    /// out-of-range zoom is a slider that went too far, not a corrupt project.
    #[must_use]
    pub fn new(kind: MotionKind, amount: f64, anchor: Anchor) -> Self {
        Self {
            kind,
            amount: clamp_amount(amount),
            anchor,
            seed: 0,
            camera: Camera::Classic,
            shot: None,
        }
    }

    /// The same move, under `camera`.
    #[must_use]
    pub const fn with_camera(mut self, camera: Camera) -> Self {
        self.camera = camera;
        self
    }

    /// Derive a move deterministically from stable scene identity (D-035).
    ///
    /// The same project, the same scene index and the same source bytes always
    /// produce the same move — on this machine, on the operator's machine, and
    /// after a re-render six months later. Unseeded `random.choice()`, as in
    /// `ffmpeg-ai`, breaks resume and makes every cache entry a miss.
    ///
    /// `content_hash` is the hash of the source image bytes, not its path
    /// (D-043): moving a file must not re-roll its motion, and two scenes
    /// pointing at the same bytes must not share a move by accident — which is
    /// why the scene index is in the seed too.
    ///
    /// **This is [`MotionSeed::V1`] and it is frozen.** Every film ever rendered
    /// by this program was made with it, and it must keep producing exactly
    /// these moves forever (D-153). New work goes in
    /// [`MotionSpec::seeded_with`].
    #[must_use]
    pub fn seeded(project_id: &str, scene_index: u32, content_hash: &str) -> Self {
        Self::from_seed(fnv1a_fields(&[
            project_id.as_bytes(),
            &scene_index.to_le_bytes(),
            content_hash.as_bytes(),
        ]))
    }

    /// Derive a move under a stated seed rule (D-153).
    ///
    /// `occurrence` is how many **earlier scenes in this film use the same
    /// still**, and it is ignored by [`MotionSeed::V1`]. It exists so that
    /// [`MotionSeed::V2`] can keep D-035's promise that two scenes showing one
    /// photograph do not move identically, without making the move depend on
    /// where the scene sits — which is the whole of D-140's cost.
    #[must_use]
    pub fn seeded_with(
        version: MotionSeed,
        project_id: &str,
        scene_index: u32,
        occurrence: u32,
        content_hash: &str,
    ) -> Self {
        match version {
            MotionSeed::V1 => Self::seeded(project_id, scene_index, content_hash),
            // No scene index, so a photograph's move is a property of the
            // photograph. The version tag is in the seed as well: without it,
            // the first occurrence under V2 would hash identically to scene
            // index 0 under V1, and one film in every set would silently be
            // unchanged while the rest moved — a coincidence that would look
            // like a bug in whichever direction it was noticed.
            MotionSeed::V2 => Self::from_seed(fnv1a_fields(&[
                b"motion-seed-v2",
                project_id.as_bytes(),
                &occurrence.to_le_bytes(),
                content_hash.as_bytes(),
            ])),
        }
    }

    fn from_seed(seed: u64) -> Self {
        // Three independent byte ranges of the same seed, so the kind, the
        // anchor and the amount do not move in lockstep across scenes.
        let kind = MotionKind::ALL[(seed % MotionKind::ALL.len() as u64) as usize];
        let anchor = Anchor::ALL[((seed >> 20) % Anchor::ALL.len() as u64) as usize];
        // 0.08, 0.09, 0.10, 0.11, 0.12 — centred on the measured default.
        let amount = 0.08 + ((seed >> 40) % 5) as f64 * 0.01;

        Self {
            kind,
            amount: clamp_amount(amount),
            anchor,
            seed,
            camera: Camera::Classic,
            shot: None,
        }
    }

    /// A short stable description, for logs, state, and the cache key.
    ///
    /// **Unchanged under [`Camera::Classic`]**, character for character: the
    /// segment key is built from this string (D-043), and a film that never
    /// asked for a camera must find every segment it already has (D-220).
    #[must_use]
    pub fn descriptor(&self) -> String {
        let plain = format!(
            "{}@{}:{:.4}",
            self.kind.as_str(),
            self.anchor.as_str(),
            self.amount
        );
        match self.camera {
            Camera::Classic => plain,
            Camera::Recap => {
                let shot = self
                    .shot
                    .map_or_else(String::new, |shot| format!("+shot:{}", shot.descriptor()));
                format!("{plain}+recap{shot}")
            }
        }
    }
}

fn clamp_amount(amount: f64) -> f64 {
    if amount.is_nan() {
        return DEFAULT_AMOUNT;
    }
    amount.clamp(MIN_AMOUNT, MAX_AMOUNT)
}

/// Format a float for an FFmpeg expression.
///
/// Fixed precision, never scientific notation, never locale-dependent. An
/// `f64` that reached FFmpeg as `1e-1` would parse, and one that reached it as
/// `0,1` would not — and the second is what a locale-aware formatter produces
/// in half of Europe.
fn expr_num(value: f64) -> String {
    format!("{value:.6}")
}

/// Build the complete video filter chain for one scene. Pure: no I/O, no
/// clock, no randomness.
///
/// `frames` is the *structural* frame count from D-030 — the same number that
/// goes to `d=` and to `-frames:v`. It is computed from the measured audio
/// duration (D-021, D-022), never estimated.
///
/// # Panics
///
/// Does not panic. A `frames` of 0 is treated as 1, because a zero-frame
/// segment is a caller bug that should surface as a failed profile assertion
/// with a real file, not as an arithmetic panic inside a string builder.
#[must_use]
pub fn build_filter(
    source: SourceGeometry,
    output: OutputSpec,
    fit: Fit,
    motion: MotionSpec,
    frames: u32,
) -> String {
    let frames = frames.max(1);
    let anchor = anchor_on_canvas(source, output, fit, motion);
    let expressions = match motion.camera {
        Camera::Classic => {
            let p = progress_expr(frames);
            (
                zoom_expr(motion, &p),
                axis_expr(Axis::X, motion, anchor, &p),
                axis_expr(Axis::Y, motion, anchor, &p),
            )
        }
        Camera::Recap => recap_exprs(motion, anchor, frames),
    };
    // The reference's look belongs to the planned Recap shot only: the plain
    // camera's chain stays byte for byte what it was (D-043).
    let look = motion.camera == Camera::Recap && motion.shot.is_some();
    chain((source, fit), output, &expressions, frames, "c", look)
}

/// The still on a `width` by `height` canvas of the output's shape, before any
/// motion: square pixels, then either the cover-fit (D-034) or, for a picture
/// that is not that shape, all of it on a blurred copy of itself (D-240).
///
/// `scaler` is the end of the picture's own `scale`: nothing, or its flags.
/// `tag` keeps the labels of two canvases in one graph apart.
fn still_on_canvas(
    (source, fit): (SourceGeometry, Fit),
    output: OutputSpec,
    (width, height): (u32, u32),
    scaler: &str,
    tag: &str,
) -> String {
    let mut chain = String::with_capacity(320);

    // Square-pixel correction, emitted only when the source needs it. `scale`
    // works on stored pixel dimensions and knows nothing about SAR, so an
    // anamorphic source would otherwise be squashed by the cover-fit below.
    // Computed here as integers rather than left to an `iw*sar` expression, so
    // the emitted chain is fully determined by values we probed.
    if !source.has_square_pixels() {
        let (num, den) = source.sar();
        let corrected = (u64::from(source.width()) * u64::from(num) / u64::from(den)).max(2);
        // Even, because every downstream filter and the encoder assume it.
        let corrected = corrected.div_ceil(2) * 2;
        chain.push_str(&format!("scale={corrected}:{},", source.height()));
    }

    // D-037: out_range=tv here, where the full-range JPEG first meets a scaler.
    let Some(panel) = source.panel(&output, fit) else {
        chain.push_str(&format!(
            "scale={width}:{height}:force_original_aspect_ratio=increase:out_range=tv{scaler},\
             crop={width}:{height}"
        ));
        return chain;
    };

    // The backdrop is worked out small and enlarged. It is a blur either way,
    // and small is what makes it the same blur at every output size: 2 of the
    // 198 pixels across the frame's short edge. Darkened by [`BACKDROP`] of
    // the light above black, colour with it, which is what scaling RGB does;
    // `round`, because `lutyuv` cuts the fraction off and a colour cut toward
    // one side is a green tint.
    let (small_w, small_h) = match output.aspect() {
        Aspect::Landscape16x9 => (352, 198),
        Aspect::Portrait9x16 => (198, 352),
        Aspect::Square1x1 => (198, 198),
    };
    let (x, y, w, h) = panel.pixels(width, height);
    chain.push_str(&format!(
        "split[pb{tag}][pf{tag}];\
         [pb{tag}]crop='min(iw,ih*{width}/{height})':'min(ih,iw*{height}/{width})':exact=1,\
         scale={small_w}:{small_h}:flags=area:out_range=tv,format=yuv444p,\
         gblur=sigma=2:steps=3,\
         lutyuv=y='round((val-16)*{BACKDROP}+16)':u='round((val-128)*{BACKDROP}+128)':\
         v='round((val-128)*{BACKDROP}+128)',\
         scale={width}:{height}:flags=bicubic,setsar=1,format=yuv420p[pg{tag}];\
         [pf{tag}]scale={w}:{h}:out_range=tv{scaler},setsar=1,format=yuv420p[pp{tag}];\
         [pg{tag}][pp{tag}]overlay={x}:{y}"
    ));
    chain
}

/// The chain around a move: the still on its canvas, `zoompan` with these `z`,
/// `x` and `y` for `frames` frames, and the fixed tail.
fn chain(
    still: (SourceGeometry, Fit),
    output: OutputSpec,
    (z, x, y): &(String, String, String),
    frames: u32,
    tag: &str,
    look: bool,
) -> String {
    let canvas = (output.prescale_width(), output.prescale_height());
    let mut chain = still_on_canvas(still, output, canvas, "", tag);
    chain.push(',');

    // D-224: the reference's grade, once, on the still — Recap Forge's
    // `_grade`: saturation up a tenth, contrast up 7%, two levels brighter.
    if look {
        chain.push_str(&format!("{GRADE},"));
    }

    // D-030: d=N on a single non-looped still. The frame count is structural.
    chain.push_str(&format!(
        "zoompan=z='{z}':x='{x}':y='{y}':d={frames}:s={w}x{h}:fps={fps}",
        w = output.width(),
        h = output.height(),
        fps = output.fps(),
    ));

    // D-224: and its vignette, on every frame, before the tail.
    chain.push_str(&tail(output, look.then_some(tag)));
    chain
}

/// What follows the camera: the reference's vignette when there is a look
/// (D-224), then D-037's colour pinning, D-033's `setsar` and the pixel
/// format. Shared by `zoompan`'s chain and by frames drawn by spoonstill
/// (D-225), which arrive with their vignette on (D-247) and need the rest.
fn tail(output: OutputSpec, look: Option<&str>) -> String {
    let mut chain = String::new();
    // The mask is drawn once, a single frame that `lut2` holds for every
    // frame after it; light above black is scaled by it, and colour toward
    // neutral by the same amount, which is what scaling RGB does. Labels are
    // tagged so a scene's camera and its transition's held frame can each have
    // one in the same graph.
    if let Some(tag) = look {
        chain.push_str(&format!(
            ",format=yuv420p[vg{tag}];\
             color=c=black:s={w}x{h}:r={fps},format=yuv420p,trim=end_frame=1,\
             geq=lum='255*{VIGNETTE}':cb='255*{VIGNETTE}':cr='255*{VIGNETTE}'[vm{tag}];\
             [vg{tag}][vm{tag}]lut2=c0='(x-16)*y/255+16':c1='(x-128)*y/255+128':\
             c2='(x-128)*y/255+128'",
            w = output.width(),
            h = output.height(),
            fps = output.fps(),
        ));
    }

    // D-037, then D-033, then the pixel format. This tail is not negotiable.
    chain.push(',');
    chain.push_str(COLOUR);
    chain.push_str(",setsar=1,format=yuv420p");
    chain
}

/// The chain for a shot whose frames spoonstill draws itself (D-225): they
/// arrive as raw `yuv420p` at the output size, moved, graded and with their
/// vignette, and get the tail `zoompan`'s frames get.
///
/// The vignette was this chain's too, until it was measured (D-247): drawing
/// its mask cost FFmpeg a whole second of processor time in every scene.
#[must_use]
pub fn drawn_frames_filter(output: OutputSpec) -> String {
    format!("format=yuv420p{}", tail(output, None))
}

/// The still those frames are drawn from (D-225), on a `width` by `height`
/// canvas of the output's shape — the canvas `zoompan` gets, at the size the
/// shot needs rather than three times the frame — with Lanczos, as Recap
/// Forge enlarges, then the reference's grade, as raw `yuv420p`.
#[must_use]
pub fn drawn_canvas_filter(
    source: SourceGeometry,
    output: OutputSpec,
    fit: Fit,
    width: u32,
    height: u32,
) -> String {
    let canvas = still_on_canvas(
        (source, fit),
        output,
        (width, height),
        ":flags=lanczos",
        "c",
    );
    format!("{canvas},{GRADE},format=yuv420p")
}

/// Progress through the move as an FFmpeg expression in `on`, always in `[0,1]`.
///
/// The denominator is `frames - 1` so the final frame lands exactly on the end
/// of the move rather than one step short. It is computed in Rust and emitted
/// as a literal, because a `frames` of 1 would otherwise divide by zero inside
/// the expression evaluator and yield `nan` — which FFmpeg propagates silently
/// into the crop window.
fn progress_expr(frames: u32) -> String {
    if frames <= 1 {
        // A one-frame segment has no travel. Freeze at the start of the move.
        return "0".to_string();
    }
    format!("min(on/{},1)", frames - 1)
}

fn zoom_expr(motion: MotionSpec, p: &str) -> String {
    let a = expr_num(motion.amount);
    match motion.kind {
        MotionKind::ZoomIn => format!("1+{a}*{p}"),
        MotionKind::ZoomOut => format!("1+{a}-{a}*{p}"),
        // A pan needs room to travel, and the room is exactly what the zoom
        // creates: at zoom 1 the legal window travel is zero in both axes.
        MotionKind::PanLeft | MotionKind::PanRight | MotionKind::PanUp | MotionKind::PanDown => {
            format!("1+{a}")
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Axis {
    X,
    Y,
}

/// Where a move's anchor is on the canvas. It names a place in the *picture*,
/// so on a panel "left" is the panel's left edge and not the backdrop's
/// (D-240).
fn anchor_on_canvas(
    source: SourceGeometry,
    output: OutputSpec,
    fit: Fit,
    motion: MotionSpec,
) -> (f64, f64) {
    let anchor = motion.anchor.fractions();
    source
        .panel(&output, fit)
        .map_or(anchor, |panel| panel.on_canvas(anchor))
}

/// One axis of the crop window, as a fraction of its own legal travel.
///
/// This is where D-034 becomes structural rather than clamped. The emitted form
/// is always `(<f>)*(iw-iw/zoom)`, and `iw-iw/zoom` **is** the full legal range
/// of `x` for the current zoom: 0 puts the window flush left, the whole
/// expression puts it flush right. Since `f` is confined to `[0,1]` by
/// construction — a constant anchor fraction, or `min(on/D,1)` which cannot
/// exceed 1 — no reachable value of `on` addresses a pixel outside the canvas.
/// There is no clamp because there is nothing to clamp.
fn axis_expr(axis: Axis, motion: MotionSpec, (ax, ay): (f64, f64), p: &str) -> String {
    let fraction = match (axis, motion.kind) {
        // Camera tracks right: the window travels from the left edge to the
        // right edge. "Left" and "right" name the camera move, not the image.
        (Axis::X, MotionKind::PanRight) => p.to_owned(),
        (Axis::X, MotionKind::PanLeft) => format!("1-{p}"),
        (Axis::Y, MotionKind::PanDown) => p.to_owned(),
        (Axis::Y, MotionKind::PanUp) => format!("1-{p}"),
        // Every other case is the anchor: the fixed point of a zoom, or the
        // cross-axis position of a pan.
        (Axis::X, _) => expr_num(ax),
        (Axis::Y, _) => expr_num(ay),
    };

    match axis {
        Axis::X => format!("({fraction})*(iw-iw/zoom)"),
        Axis::Y => format!("({fraction})*(ih-ih/zoom)"),
    }
}

/// `z`, `x` and `y` for [`Camera::Recap`]: the planned shot, or for a scene
/// rendered on its own the move [`Camera::Classic`] would make — same kind, same
/// anchor, same span — on an eased clock (D-220).
fn recap_exprs(motion: MotionSpec, anchor: (f64, f64), frames: u32) -> (String, String, String) {
    let p = progress_expr(frames);
    if let Some(shot) = motion.shot {
        return shot_exprs(&shot, &p);
    }
    let eased = ease_expr(Ease::Even, &p);
    (
        zoom_expr(motion, &eased),
        axis_expr(Axis::X, motion, anchor, &eased),
        axis_expr(Axis::Y, motion, anchor, &eased),
    )
}

/// [`crate::living::ease`] as FFmpeg reads it, of a `q` already in `[0,1]`.
fn ease_expr(ease: Ease, q: &str) -> String {
    match ease {
        Ease::Even => format!("(0.6*{q}+0.2*(1-cos(PI*{q})))"),
        Ease::Soft => format!("((1-cos(PI*{q}))/2)"),
        Ease::Settle => format!("(1-pow(1-{q},3))"),
    }
}

/// `z`, `x` and `y` for a planned shot at progress `p` (D-224).
///
/// Between each pair of keys the zoom and the window's middle travel together
/// on that pair's easing; a three-key shot switches pair at its middle key. The
/// planner keeps every window inside the picture (D-249), and the clamp is for
/// a rounded number, not for a move.
fn shot_exprs(shot: &Shot, p: &str) -> (String, String, String) {
    let keys = shot.keys();
    let between = |leg: usize, value: fn(&Key) -> f64| {
        let (a, b) = (keys[leg], keys[leg + 1]);
        let q = format!(
            "clip(({p}-{t})/{span},0,1)",
            t = expr_num(a.t),
            span = expr_num((b.t - a.t).max(1e-6))
        );
        format!(
            "({from}+{change}*{e})",
            from = expr_num(value(&a)),
            change = expr_num(value(&b) - value(&a)),
            e = ease_expr(shot.eases[leg], &q)
        )
    };
    let along = |value: fn(&Key) -> f64| {
        if keys.len() == 3 {
            format!(
                "if(lt({p},{middle}),{first},{second})",
                middle = expr_num(keys[1].t),
                first = between(0, value),
                second = between(1, value)
            )
        } else {
            between(0, value)
        }
    };
    let z = along(|k| k.z);
    let x = format!("clip({}*iw-iw/zoom/2,0,iw-iw/zoom)", along(|k| k.cx));
    let y = format!("clip({}*ih-ih/zoom/2,0,ih-ih/zoom)", along(|k| k.cy));
    (z, x, y)
}

/// Where on the frame the camera has what is at `area` when the whole canvas
/// shows, `p` of the way through its move (D-253). A pan slides a sign an
/// eighth of the frame.
#[must_use]
pub fn seen_at(
    source: SourceGeometry,
    output: OutputSpec,
    fit: Fit,
    motion: MotionSpec,
    area: Area,
    p: f64,
) -> Area {
    // How close the camera is, and the window's middle.
    let (z, cx, cy) = match motion.shot {
        Some(shot) if motion.camera == Camera::Recap => living::camera(&shot, p),
        // What `zoom_expr` and `axis_expr` write for FFmpeg.
        _ => {
            let (ax, ay) = anchor_on_canvas(source, output, fit, motion);
            let (closer, x, y) = match motion.kind {
                MotionKind::ZoomIn => (p, ax, ay),
                MotionKind::ZoomOut => (1.0 - p, ax, ay),
                MotionKind::PanRight => (1.0, p, ay),
                MotionKind::PanLeft => (1.0, 1.0 - p, ay),
                MotionKind::PanDown => (1.0, ax, p),
                MotionKind::PanUp => (1.0, ax, 1.0 - p),
            };
            let z = 1.0 + motion.amount * closer;
            let middle = |at: f64| at * (1.0 - 1.0 / z) + 0.5 / z;
            (z, middle(x), middle(y))
        }
    };
    let (cx, cy) = living::clamp(z, cx, cy);
    let seen = |at: f64, middle: f64| (at - middle) * z + 0.5;
    Area {
        left: seen(area.left, cx),
        top: seen(area.top, cy),
        right: seen(area.right, cx),
        bottom: seen(area.bottom, cy),
    }
}

/// The last frame of a scene's move, as one picture (D-221).
///
/// What the next scene's transition starts from: Recap Forge blends the
/// incoming shot with the outgoing one's final frame, held. Drawn from the
/// outgoing still by its own move, at its end — so the next scene needs
/// neither the previous segment nor its length, and renders in parallel with
/// it as before.
///
/// Both cameras end in the same place: at the last frame the eased clock of
/// [`Camera::Recap`] reads 1, as the linear one does. The chain is
/// [`build_filter`]'s with the progress fixed at 1 and one frame out, so it is
/// the same cover-fit, scaler, colour pinning and pixel format — a held frame
/// that differs from the scene's real last frame would jump at the start of the
/// transition.
#[must_use]
pub fn final_frame_filter(
    source: SourceGeometry,
    output: OutputSpec,
    fit: Fit,
    motion: MotionSpec,
) -> String {
    let still = (source, fit);
    let end = "1";
    // A planned shot ends on its last key.
    if let (Camera::Recap, Some(shot)) = (motion.camera, motion.shot) {
        return chain(still, output, &shot_exprs(&shot, end), 1, "h", true);
    }
    let anchor = anchor_on_canvas(source, output, fit, motion);
    let expressions = (
        zoom_expr(motion, end),
        axis_expr(Axis::X, motion, anchor, end),
        axis_expr(Axis::Y, motion, anchor, end),
    );
    chain(still, output, &expressions, 1, "h", false)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The builders as every picture the frame's shape reaches them, and every
    /// other picture did before D-240: filling the frame.
    fn build_filter(
        source: SourceGeometry,
        output: OutputSpec,
        motion: MotionSpec,
        frames: u32,
    ) -> String {
        super::build_filter(source, output, Fit::Crop, motion, frames)
    }

    use crate::geometry::Aspect;

    fn out(aspect: Aspect) -> OutputSpec {
        OutputSpec::new(aspect, 1080, 30).unwrap()
    }
    fn src() -> SourceGeometry {
        SourceGeometry::new(4000, 3000, 1, 1).unwrap()
    }

    /// The whole chain, pinned. If this string changes, every cached segment in
    /// every existing project is stale (D-043) and the change belongs in
    /// decisions.md in the same commit as the code.
    #[test]
    fn the_emitted_chain_is_exactly_the_documented_recipe() {
        let filter = build_filter(
            src(),
            out(Aspect::Landscape16x9),
            MotionSpec::new(MotionKind::ZoomIn, 0.10, Anchor::Center),
            112,
        );
        assert_eq!(
            filter,
            "scale=5760:3240:force_original_aspect_ratio=increase:out_range=tv,\
             crop=5760:3240,\
             zoompan=z='1+0.100000*min(on/111,1)':\
             x='(0.500000)*(iw-iw/zoom)':\
             y='(0.500000)*(ih-ih/zoom)':\
             d=112:s=1920x1080:fps=30,\
             setparams=range=tv:color_primaries=bt709:color_trc=bt709:colorspace=bt709,\
             setsar=1,format=yuv420p"
        );
    }

    /// D-220: the recap chain, pinned the same way: classic's zoom-in, on an
    /// eased clock, and nothing at the cut (D-249).
    #[test]
    fn the_recap_chain_is_exactly_the_documented_recipe() {
        let filter = build_filter(
            src(),
            out(Aspect::Landscape16x9),
            MotionSpec::new(MotionKind::ZoomIn, 0.10, Anchor::Center).with_camera(Camera::Recap),
            112,
        );
        assert_eq!(
            filter,
            "scale=5760:3240:force_original_aspect_ratio=increase:out_range=tv,\
             crop=5760:3240,\
             zoompan=z='1+0.100000*(0.6*min(on/111,1)+0.2*(1-cos(PI*min(on/111,1))))':\
             x='(0.500000)*(iw-iw/zoom)':\
             y='(0.500000)*(ih-ih/zoom)':\
             d=112:s=1920x1080:fps=30,\
             setparams=range=tv:color_primaries=bt709:color_trc=bt709:colorspace=bt709,\
             setsar=1,format=yuv420p"
        );
    }

    /// D-253: a sign is where the camera takes it, not only where it is in the
    /// picture.
    #[test]
    fn a_sign_goes_where_the_camera_takes_it() {
        let sign = Area {
            left: 0.4,
            top: 0.8,
            right: 0.6,
            bottom: 0.84,
        };
        let is = |motion, p, [left, top, right, bottom]: [f64; 4]| {
            let at = seen_at(
                src(),
                out(Aspect::Landscape16x9),
                Fit::Crop,
                motion,
                sign,
                p,
            );
            let off = (at.left - left).abs()
                + (at.top - top).abs()
                + (at.right - right).abs()
                + (at.bottom - bottom).abs();
            assert!(off < 1e-9, "{at:?} at {p} of {}", motion.descriptor());
        };
        let still = |kind| MotionSpec::new(kind, 0.12, Anchor::Center);

        // At 1.12 times, the window has 12% of a frame to go. The camera goes
        // down, and the picture up.
        let (low, high) = ([0.388, 0.896, 0.612, 0.9408], [0.388, 0.776, 0.612, 0.8208]);
        is(still(MotionKind::PanDown), 0.0, low);
        is(still(MotionKind::PanDown), 1.0, high);
        is(still(MotionKind::PanUp), 0.0, high);
        is(still(MotionKind::PanUp), 1.0, low);
        is(
            still(MotionKind::PanRight),
            0.0,
            [0.448, 0.836, 0.672, 0.8808],
        );
        is(
            still(MotionKind::PanRight),
            1.0,
            [0.328, 0.836, 0.552, 0.8808],
        );
        is(
            still(MotionKind::PanLeft),
            1.0,
            [0.448, 0.836, 0.672, 0.8808],
        );
        // A zoom about the middle: from where it is to 1.12 times as far out.
        let (there, out_there) = ([0.4, 0.8, 0.6, 0.84], [0.388, 0.836, 0.612, 0.8808]);
        is(still(MotionKind::ZoomIn), 0.0, there);
        is(still(MotionKind::ZoomIn), 1.0, out_there);
        is(still(MotionKind::ZoomOut), 0.0, out_there);
        is(still(MotionKind::ZoomOut), 1.0, there);

        // A scene rendered on its own, and then with a shot planned for it.
        let mut recap = still(MotionKind::PanUp).with_camera(Camera::Recap);
        is(recap, 1.0, low);
        let key = |t, z, cy| Key { t, z, cx: 0.5, cy };
        let end = key(1.0, 1.25, 0.6);
        recap.shot = Some(Shot {
            kind: crate::shot::ShotKind::Push,
            keys: [key(0.0, 1.0, 0.5), end, end],
            count: 2,
            eases: [Ease::Even; 2],
            bubble: false,
        });
        is(recap, 0.0, there);
        is(recap, 1.0, [0.375, 0.75, 0.625, 0.8]);
    }

    /// D-249: what FFmpeg is told is what the frames spoonstill draws itself do
    /// ([`crate::living::camera`]). The text is worked out here the way FFmpeg
    /// does, so a constant changed in one of the two is caught.
    #[test]
    fn a_planned_shot_reads_the_same_to_ffmpeg_as_to_the_drawer() {
        use crate::living::ease;
        for (kind, text) in [
            (Ease::Even, "(0.6*Q+0.2*(1-cos(PI*Q)))"),
            (Ease::Soft, "((1-cos(PI*Q))/2)"),
            (Ease::Settle, "(1-pow(1-Q,3))"),
        ] {
            assert_eq!(ease_expr(kind, "Q"), text);
            for step in 0..=20 {
                let q = f64::from(step) / 20.0;
                let cos = (std::f64::consts::PI * q).cos();
                let as_written = match kind {
                    Ease::Even => 0.6 * q + 0.2 * (1.0 - cos),
                    Ease::Soft => (1.0 - cos) / 2.0,
                    Ease::Settle => 1.0 - (1.0 - q).powi(3),
                };
                assert!((as_written - ease(kind, q)).abs() < 1e-12);
            }
        }
        let mut motion =
            MotionSpec::new(MotionKind::ZoomIn, 0.1, Anchor::Center).with_camera(Camera::Recap);
        let key = |t, z| Key {
            t,
            z,
            cx: 0.5,
            cy: 0.5,
        };
        motion.shot = Some(Shot {
            kind: crate::shot::ShotKind::Settle,
            keys: [key(0.0, 1.0), key(0.1, 1.05), key(1.0, 1.08)],
            count: 3,
            eases: [Ease::Settle, Ease::Soft],
            bubble: false,
        });
        let filter = build_filter(src(), out(Aspect::Landscape16x9), motion, 91);
        let p = "min(on/90,1)";
        assert!(
            filter.contains(&format!(
                "zoompan=z='if(lt({p},0.100000),\
                 (1.000000+0.050000*(1-pow(1-clip(({p}-0.000000)/0.100000,0,1),3))),\
                 (1.050000+0.030000*((1-cos(PI*clip(({p}-0.100000)/0.900000,0,1)))/2)))':"
            )),
            "{filter}"
        );
    }

    /// D-220's promise to every existing film: choosing nothing changes
    /// nothing. The classic chain and descriptor are what they were, and only
    /// a recap move's descriptor — the cache key's view of it — is new.
    #[test]
    fn classic_is_untouched_and_recap_is_a_different_key() {
        let seeded = MotionSpec::seeded("p", 3, "abc");
        assert_eq!(seeded.camera, Camera::Classic);
        assert!(!seeded.descriptor().contains("recap"));
        let filter = build_filter(src(), out(Aspect::Landscape16x9), seeded, 90);
        assert!(
            !filter.contains("cos(") && !filter.contains("pow("),
            "{filter}"
        );

        let recap = seeded.with_camera(Camera::Recap);
        assert_eq!(
            (recap.kind, recap.anchor, recap.amount),
            (seeded.kind, seeded.anchor, seeded.amount),
            "the camera changes how the move runs, not which move"
        );
        assert!(recap.descriptor().starts_with(&seeded.descriptor()));
        assert_ne!(recap.descriptor(), seeded.descriptor());
    }

    /// Every recap expression is free of the `on/0` a one-frame scene would
    /// otherwise divide by, like classic's (D-030).
    #[test]
    fn a_single_frame_recap_segment_emits_no_division_by_zero() {
        for kind in MotionKind::ALL {
            let filter = build_filter(
                src(),
                out(Aspect::Landscape16x9),
                MotionSpec::new(kind, 0.1, Anchor::NorthEast).with_camera(Camera::Recap),
                1,
            );
            assert!(!filter.contains("on/0"), "{filter}");
        }
    }

    #[test]
    fn cameras_round_trip_through_their_names() {
        for camera in Camera::ALL {
            assert_eq!(Camera::parse(camera.as_str()), Some(camera));
            assert_eq!(
                Camera::parse(&format!(" {} ", camera.as_str().to_uppercase())),
                Some(camera)
            );
        }
        assert_eq!(Camera::parse("cinematic"), None);
        assert_eq!(Camera::default(), Camera::Classic);
    }

    /// D-033. Asserted positionally, not by "contains" — a `setsar` that has
    /// drifted into the middle of the chain still "contains".
    #[test]
    fn setsar_is_the_last_filter_before_format() {
        for aspect in Aspect::ALL {
            for kind in MotionKind::ALL {
                let filter = build_filter(
                    src(),
                    out(aspect),
                    MotionSpec::new(kind, 0.1, Anchor::Center),
                    90,
                );
                let filters: Vec<&str> = filter.split(',').collect();
                let n = filters.len();
                assert_eq!(filters[n - 1], "format=yuv420p", "in {filter}");
                assert_eq!(filters[n - 2], "setsar=1", "in {filter}");
                assert_eq!(
                    filter.matches("setsar").count(),
                    1,
                    "exactly one setsar, or an earlier one is being relied on"
                );
            }
        }
    }

    /// D-034. The cover-fit must precede the motion filter, or a landscape
    /// source in a 9:16 frame grows black edges.
    #[test]
    fn cover_fit_precedes_zoompan() {
        let filter = build_filter(
            src(),
            out(Aspect::Portrait9x16),
            MotionSpec::new(MotionKind::PanRight, 0.1, Anchor::Center),
            60,
        );
        let scale = filter.find("scale=3240:5760").expect("prescale present");
        let crop = filter.find("crop=3240:5760").expect("crop present");
        let zoompan = filter.find("zoompan=").expect("zoompan present");
        assert!(scale < crop && crop < zoompan, "wrong order in {filter}");
    }

    /// D-032, restated as a property of the emitted string rather than of the
    /// geometry type, because this is the form FFmpeg actually receives.
    #[test]
    fn prescale_in_the_emitted_chain_is_three_times_the_output() {
        for aspect in Aspect::ALL {
            let o = out(aspect);
            let filter = build_filter(
                src(),
                o,
                MotionSpec::new(MotionKind::ZoomIn, 0.1, Anchor::Center),
                30,
            );
            assert!(
                filter.starts_with(&format!(
                    "scale={}:{}:force_original_aspect_ratio=increase",
                    o.width() * 3,
                    o.height() * 3
                )),
                "in {filter}"
            );
            assert!(
                !filter.contains("8000"),
                "scale=8000:-1 is superseded by D-032"
            );
        }
    }

    /// D-030. `d` and `-frames:v` are the same number, and no `-loop` form can
    /// be reached from here.
    #[test]
    fn frame_count_is_structural() {
        for frames in [1_u32, 2, 15, 112, 1800] {
            let filter = build_filter(
                src(),
                out(Aspect::Landscape16x9),
                MotionSpec::new(MotionKind::ZoomIn, 0.1, Anchor::Center),
                frames,
            );
            assert!(filter.contains(&format!(":d={frames}:")), "in {filter}");
        }
    }

    /// A one-frame segment must not divide by zero inside FFmpeg's expression
    /// evaluator. `nan` there does not fail the render — it silently produces a
    /// garbage crop window.
    #[test]
    fn a_single_frame_segment_emits_no_division() {
        let filter = build_filter(
            src(),
            out(Aspect::Square1x1),
            MotionSpec::new(MotionKind::ZoomIn, 0.1, Anchor::Center),
            1,
        );
        assert!(!filter.contains("on/0"), "division by zero in {filter}");
        assert!(filter.contains(":d=1:"));
    }

    /// The structural black-edge guarantee, checked on the emitted expressions:
    /// every axis expression is a fraction of `(iw-iw/zoom)`, which is exactly
    /// the legal travel. Nothing multiplies the canvas, and nothing adds a
    /// constant offset to it.
    #[test]
    fn every_axis_expression_is_a_fraction_of_the_legal_travel() {
        for kind in MotionKind::ALL {
            for anchor in Anchor::ALL {
                let filter = build_filter(
                    src(),
                    out(Aspect::Portrait9x16),
                    MotionSpec::new(kind, 0.5, anchor),
                    120,
                );
                assert!(
                    filter.contains(")*(iw-iw/zoom)") && filter.contains(")*(ih-ih/zoom)"),
                    "{kind}/{anchor} escaped the legal-travel form: {filter}"
                );
            }
        }
    }

    /// Fractions stay inside `[0,1]` for every anchor — the arithmetic half of
    /// the guarantee above.
    #[test]
    fn anchor_fractions_are_bounded() {
        for anchor in Anchor::ALL {
            let (x, y) = anchor.fractions();
            assert!(
                (0.0..=1.0).contains(&x) && (0.0..=1.0).contains(&y),
                "{anchor}"
            );
        }
    }

    /// A pan at zoom 1 has zero travel and would render as a still. Every pan
    /// must therefore carry a zoom above 1.
    #[test]
    fn pans_carry_enough_zoom_to_have_somewhere_to_go() {
        for kind in MotionKind::ALL.into_iter().filter(|k| k.is_pan()) {
            let filter = build_filter(
                src(),
                out(Aspect::Landscape16x9),
                MotionSpec::new(kind, 0.1, Anchor::Center),
                60,
            );
            assert!(filter.contains("z='1+0.100000'"), "{kind}: {filter}");
        }
    }

    /// D-037. The colour normalization is present and sits before `setsar`.
    #[test]
    fn colour_is_pinned_before_setsar() {
        let filter = build_filter(
            src(),
            out(Aspect::Landscape16x9),
            MotionSpec::new(MotionKind::ZoomIn, 0.1, Anchor::Center),
            30,
        );
        assert!(filter.contains("out_range=tv"), "in {filter}");
        let params = filter.find("setparams=").expect("setparams present");
        let setsar = filter.find("setsar=1").expect("setsar present");
        assert!(params < setsar, "in {filter}");
    }

    /// An anamorphic source gains a square-pixel correction; a normal one does
    /// not, so the common chain stays byte-identical to the documented recipe.
    #[test]
    fn square_pixel_correction_appears_only_when_needed() {
        let normal = build_filter(
            SourceGeometry::new(4000, 3000, 1, 1).unwrap(),
            out(Aspect::Landscape16x9),
            MotionSpec::new(MotionKind::ZoomIn, 0.1, Anchor::Center),
            30,
        );
        assert!(normal.starts_with("scale=5760:3240:"), "in {normal}");

        let anamorphic = build_filter(
            SourceGeometry::new(720, 576, 16, 11).unwrap(),
            out(Aspect::Landscape16x9),
            MotionSpec::new(MotionKind::ZoomIn, 0.1, Anchor::Center),
            30,
        );
        assert!(
            anamorphic.starts_with("scale=1048:576,scale=5760:3240:"),
            "in {anamorphic}"
        );
    }

    /// D-035. Same identity, same move — forever, and across processes.
    #[test]
    fn seeded_motion_is_reproducible() {
        let a = MotionSpec::seeded("proj-alpha", 7, "deadbeef");
        let b = MotionSpec::seeded("proj-alpha", 7, "deadbeef");
        assert_eq!(a, b);
        assert_eq!(a.descriptor(), b.descriptor());
    }

    /// Different scenes in one project must not all get the same move, and the
    /// same scene index in different projects must not either.
    #[test]
    fn seeded_motion_varies_across_identity() {
        let moves: Vec<String> = (0..12)
            .map(|i| MotionSpec::seeded("proj", i, "hash").descriptor())
            .collect();
        let distinct: std::collections::BTreeSet<&String> = moves.iter().collect();
        assert!(
            distinct.len() > 3,
            "12 consecutive scenes produced only {} distinct moves: {moves:?}",
            distinct.len()
        );

        assert_ne!(
            MotionSpec::seeded("proj-a", 3, "hash").seed,
            MotionSpec::seeded("proj-b", 3, "hash").seed
        );
        assert_ne!(
            MotionSpec::seeded("proj", 3, "hash-a").seed,
            MotionSpec::seeded("proj", 3, "hash-b").seed
        );
    }

    /// Every seeded move must be renderable — the amount inside the measured
    /// range, and the kind and anchor real variants.
    #[test]
    fn seeded_motion_is_always_in_range() {
        for i in 0..500 {
            let m = MotionSpec::seeded("p", i, "h");
            assert!(
                (MIN_AMOUNT..=MAX_AMOUNT).contains(&m.amount),
                "scene {i}: amount {} out of range",
                m.amount
            );
            assert!(MotionKind::ALL.contains(&m.kind));
            assert!(Anchor::ALL.contains(&m.anchor));
        }
    }

    /// An out-of-range amount is a slider that went too far, not a corrupt
    /// project — clamp it, and never emit `nan` into a filter expression.
    #[test]
    fn amounts_are_clamped_not_rejected() {
        assert_eq!(
            MotionSpec::new(MotionKind::ZoomIn, 9.0, Anchor::Center).amount,
            MAX_AMOUNT
        );
        assert_eq!(
            MotionSpec::new(MotionKind::ZoomIn, -1.0, Anchor::Center).amount,
            MIN_AMOUNT
        );
        assert_eq!(
            MotionSpec::new(MotionKind::ZoomIn, f64::NAN, Anchor::Center).amount,
            DEFAULT_AMOUNT
        );
        let filter = build_filter(
            src(),
            out(Aspect::Square1x1),
            MotionSpec::new(MotionKind::ZoomIn, f64::NAN, Anchor::Center),
            30,
        );
        assert!(
            !filter.contains("NaN") && !filter.contains("nan"),
            "{filter}"
        );
    }

    /// Expression numbers never reach FFmpeg in scientific notation.
    #[test]
    fn expression_numbers_are_plain_decimals() {
        assert_eq!(expr_num(0.5), "0.500000");
        assert_eq!(expr_num(0.0000001), "0.000000");
        assert!(!expr_num(1e-12).contains('e'));
    }

    #[test]
    fn motion_kinds_parse_the_forms_an_operator_will_type() {
        assert_eq!(MotionKind::parse("zoom-in"), Some(MotionKind::ZoomIn));
        assert_eq!(MotionKind::parse("Zoom_In"), Some(MotionKind::ZoomIn));
        assert_eq!(MotionKind::parse("pan right"), Some(MotionKind::PanRight));
        assert_eq!(MotionKind::parse("dolly"), None);
    }

    /// Every anchor round-trips through its own stable name. Without this,
    /// a `zoom_anchor` written back into state could fail to parse on the way
    /// in, and the scene would silently re-seed on the next run (D-035).
    #[test]
    fn every_anchor_round_trips_through_its_stable_name() {
        for anchor in Anchor::ALL {
            assert_eq!(
                Anchor::parse(anchor.as_str()),
                Some(anchor),
                "{anchor} must survive as_str -> parse"
            );
        }
    }

    #[test]
    fn anchors_parse_the_forms_an_operator_will_type() {
        assert_eq!(Anchor::parse("top_left"), Some(Anchor::NorthWest));
        assert_eq!(Anchor::parse("Bottom Right"), Some(Anchor::SouthEast));
        assert_eq!(Anchor::parse("centre"), Some(Anchor::Center));
        assert_eq!(Anchor::parse("ne"), Some(Anchor::NorthEast));

        // D-035: an unrecognised cell is a validation problem, never a quiet
        // fall back to centre.
        assert_eq!(Anchor::parse("upper-leftish"), None);
        assert_eq!(Anchor::parse(""), None);
    }

    /// D-240, the promise that matters most: a picture the frame's shape is
    /// drawn by the same text whether or not panels are blurred, so nothing
    /// about a landscape film changed.
    #[test]
    fn a_picture_the_frames_shape_is_drawn_exactly_as_it_was() {
        let shot = panel_shot();
        for (aspect, w, h) in [
            (Aspect::Landscape16x9, 1376, 768),
            (Aspect::Landscape16x9, 2752, 1536),
            (Aspect::Landscape16x9, 1920, 1080),
            (Aspect::Portrait9x16, 768, 1376),
            (Aspect::Square1x1, 1024, 1024),
        ] {
            let (source, output) = (SourceGeometry::new(w, h, 1, 1).unwrap(), out(aspect));
            for kind in MotionKind::ALL {
                let plain = MotionSpec::new(kind, 0.1, Anchor::NorthWest);
                let recap = plain.with_camera(Camera::Recap);
                let mut planned = recap;
                planned.shot = Some(shot);
                for motion in [plain, recap, planned] {
                    let both = |fit| {
                        (
                            super::build_filter(source, output, fit, motion, 90),
                            final_frame_filter(source, output, fit, motion),
                            drawn_canvas_filter(source, output, fit, 2000, 1126),
                        )
                    };
                    assert_eq!(both(Fit::Blur), both(Fit::Crop));
                    assert!(!both(Fit::Blur).0.contains("overlay"));
                }
            }
        }
    }

    fn panel_shot() -> Shot {
        let key = |t, z, cx, cy| Key { t, z, cx, cy };
        let (a, b) = (key(0.0, 1.0, 0.5, 0.5), key(1.0, 1.2, 0.6, 0.4));
        Shot {
            kind: crate::shot::ShotKind::Push,
            keys: [a, b, b],
            count: 2,
            eases: [Ease::Even; 2],
            bubble: false,
        }
    }

    /// The documented chain for a panel: the backdrop from the middle of the
    /// picture, the picture whole and centred on it, then the move every
    /// other picture gets.
    #[test]
    fn a_panel_is_drawn_whole_on_its_own_blur() {
        let source = SourceGeometry::new(768, 1376, 1, 1).unwrap();
        let motion = MotionSpec::new(MotionKind::ZoomIn, 0.1, Anchor::Center);
        let output = out(Aspect::Landscape16x9);
        assert_eq!(
            super::build_filter(source, output, Fit::Blur, motion, 90),
            "split[pbc][pfc];\
             [pbc]crop='min(iw,ih*5760/3240)':'min(ih,iw*3240/5760)':exact=1,\
             scale=352:198:flags=area:out_range=tv,format=yuv444p,gblur=sigma=2:steps=3,\
             lutyuv=y='round((val-16)*0.55+16)':u='round((val-128)*0.55+128)':\
             v='round((val-128)*0.55+128)',\
             scale=5760:3240:flags=bicubic,setsar=1,format=yuv420p[pgc];\
             [pfc]scale=1808:3240:out_range=tv,setsar=1,format=yuv420p[ppc];\
             [pgc][ppc]overlay=1976:0,\
             zoompan=z='1+0.100000*min(on/89,1)':\
             x='(0.500000)*(iw-iw/zoom)':y='(0.500000)*(ih-ih/zoom)':\
             d=90:s=1920x1080:fps=30,\
             setparams=range=tv:color_primaries=bt709:color_trc=bt709:colorspace=bt709,\
             setsar=1,format=yuv420p"
        );
    }

    /// A scene's own canvas and the frame its transition holds are in one
    /// graph, where a label may be used once.
    #[test]
    fn two_panels_in_one_graph_share_no_label() {
        let source = SourceGeometry::new(768, 1376, 1, 1).unwrap();
        let output = out(Aspect::Landscape16x9);
        let mut motion =
            MotionSpec::new(MotionKind::ZoomIn, 0.1, Anchor::Center).with_camera(Camera::Recap);
        for shot in [None, Some(panel_shot())] {
            motion.shot = shot;
            let labels = |chain: String| -> Vec<String> {
                chain
                    .split('[')
                    .skip(1)
                    .filter_map(|s| s.split_once(']').map(|(l, _)| l.to_owned()))
                    .collect()
            };
            let now = labels(super::build_filter(source, output, Fit::Blur, motion, 90));
            let held = labels(final_frame_filter(source, output, Fit::Blur, motion));
            assert!(now.len() >= 8 && held.len() >= 8, "{now:?} {held:?}");
            assert!(now.iter().all(|l| !held.contains(l)), "{now:?} {held:?}");
        }
    }

    /// "Left" is the picture's left. On a tall panel in a wide frame that is
    /// a third of the way across the canvas, and never the blur.
    #[test]
    fn an_anchor_names_a_place_in_the_panel() {
        let source = SourceGeometry::new(768, 1376, 1, 1).unwrap();
        let output = out(Aspect::Landscape16x9);
        for camera in Camera::ALL {
            let motion =
                MotionSpec::new(MotionKind::ZoomIn, 0.1, Anchor::NorthWest).with_camera(camera);
            for chain in [
                super::build_filter(source, output, Fit::Blur, motion, 90),
                final_frame_filter(source, output, Fit::Blur, motion),
            ] {
                assert!(chain.contains("x='(0.343023)*("), "{camera:?}: {chain}");
                assert!(chain.contains("y='(0.000000)*("), "{camera:?}: {chain}");
            }
        }
    }
}
