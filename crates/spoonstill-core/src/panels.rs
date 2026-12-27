//! The panels of a comic page, and the order they are read in (D-255).
//!
//! A page is cut by straight lines, each from one side of what it cuts to the
//! other: rows, columns, a slant, and again inside what is left. So that is how
//! it is taken apart here. The lines are looked for, not the boxes: a box can be
//! a window, a sign or a status screen, and none of those is cut from one edge
//! of the picture to the other by a line of one shade and one thickness with
//! another drawing on its far side.
//!
//! What is not sure is one picture, which is how it would have been shown
//! before. The order comes from the cuts: over before under, and beside in the
//! direction the page is read in ([`Reading`]), which nothing in a picture says.
//!
//! Pure, and only in sums, products and square roots, so the same pixels give
//! the same answer on every machine.

use crate::lettering::{Area, Grey};

/// A place in a picture, as shares of it or in its pixels.
pub type Spot = (f64, f64);

/// How panels side by side are read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Reading {
    /// Left to right: manhwa, webtoons and western comics.
    #[default]
    LeftToRight,
    /// Right to left: manga.
    RightToLeft,
}

/// What the pictures of a film are, for the Recap camera (D-255).
///
/// Which way a page is read is nowhere in it, so it is asked and never guessed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Artwork {
    /// Whatever each one turns out to be: a page where there is no doubt that it
    /// is one, read left to right, and one drawing everywhere else.
    #[default]
    Auto,
    /// Every one of them is one drawing.
    Landscape,
    /// Comic pages, read left to right.
    Manhwa,
    /// Comic pages, read right to left.
    Manga,
}

impl Artwork {
    /// All of them, in the order a chooser should offer them.
    pub const ALL: [Artwork; 4] = [
        Artwork::Auto,
        Artwork::Landscape,
        Artwork::Manhwa,
        Artwork::Manga,
    ];

    /// The name in `project.yaml` and on the command line.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Artwork::Auto => "auto",
            Artwork::Landscape => "landscape",
            Artwork::Manhwa => "manhwa",
            Artwork::Manga => "manga",
        }
    }

    /// One line an operator can choose between.
    #[must_use]
    pub const fn description(self) -> &'static str {
        match self {
            Artwork::Auto => {
                "Looks at every picture: a comic page is shown panel by panel, left to right, and any other picture as one scene. For a mix of both, and when in doubt."
            }
            Artwork::Landscape => {
                "Every picture is one scene, even when a line runs across it. For illustrations and photos."
            }
            Artwork::Manhwa => {
                "Comic pages, shown panel by panel from left to right. For manhwa, webtoons and western comics."
            }
            Artwork::Manga => {
                "Comic pages, shown panel by panel from right to left. For Japanese manga."
            }
        }
    }

    /// Parse the `artwork:` value or `--artwork`. Case-insensitive.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        let wanted = text.trim().to_ascii_lowercase();
        (Artwork::ALL.into_iter()).find(|artwork| artwork.as_str() == wanted)
    }

    /// The way a picture is read under this choice, when `page` is what was
    /// found in it: `None` for one drawing.
    #[must_use]
    pub fn reads(self, page: &Page, sure: bool) -> Option<Reading> {
        if page.count() < 2 {
            return None;
        }
        match self {
            Artwork::Landscape => None,
            Artwork::Auto => sure.then_some(Reading::LeftToRight),
            Artwork::Manhwa => Some(Reading::LeftToRight),
            Artwork::Manga => Some(Reading::RightToLeft),
        }
    }
}

impl std::fmt::Display for Artwork {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// A page, or a part of one.
#[derive(Debug, Clone, PartialEq, Default)]
pub enum Page {
    /// One drawing.
    #[default]
    One,
    /// Two parts with a gutter between them.
    Cut {
        /// The middle of the gutter, from end to end.
        line: (Spot, Spot),
        /// Whether the parts are over and under it, or else beside it.
        across: bool,
        /// What is over it, or to the left.
        first: Box<Page>,
        /// What is under it, or to the right.
        second: Box<Page>,
    },
}

/// The part of a picture a panel has, with straight sides, clockwise from
/// wherever, in pixels.
pub(crate) type Sides = Vec<Spot>;

/// The least a panel has: this share of the picture, and this share of the
/// picture's shorter side at its thinnest. Smaller, it is a strip of trim.
const LEAST_SHARE: f64 = 0.055;
const LEAST_THICK: f64 = 0.13;
/// The most panels there are on a page. More is a pattern.
const MOST: usize = 12;

/// How far to either side its edge is looked for, in pixels.
const REACH: usize = 14;
/// How many places along a line are looked at first, and at how many of them it
/// may be anything else: a page has a speck on it.
const FIRST_LOOKS: usize = 24;
const SPECKS: usize = 1;
/// How many of the likeliest lines are looked at closely.
const TRIED: usize = 60;
/// How far from its ends a line is not looked at, in pixels: it meets another
/// gutter there, or the border of the picture.
const ENDS: f64 = 4.0;

/// The two shades of gutter there are, and how sure each has to be.
///
/// Hardly anything in a drawing is a bright line of one thickness from edge to
/// edge. Dark ones are in every drawing — a door, a shelf, the edge of a table —
/// but they are lines of ink, which end, swell and thin out; a black gutter has
/// not one break in it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Shade {
    White,
    Black,
}

impl Shade {
    /// How bright a pixel is, or how dark for a black gutter: more is more like
    /// one.
    fn of(self, grey: f64) -> f64 {
        match self {
            Shade::White => grey,
            Shade::Black => 255.0 - grey,
        }
    }

    /// The least one pixel of a gutter is of its shade, and how much less what
    /// is up against it is.
    const fn bars(self) -> (f64, f64) {
        match self {
            Shade::White => (130.0, 70.0),
            Shade::Black => (205.0, 32.0),
        }
    }

    /// Whether a line is a gutter.
    fn sure(self, line: &Line, how: How) -> bool {
        let is = |level: f64, shade: f64, edged: f64, even: f64| {
            line.level >= level && line.shade >= shade && line.edged >= edged && line.even >= even
        };
        match self {
            // Something may lie over it here and there; and a grey one has to
            // be without a fault.
            Shade::White => {
                let (shade, even) = match how {
                    How::Alone => (0.94, 0.95),
                    How::Told => (0.90, 0.90),
                    How::Another => (0.90, 0.80),
                };
                is(205.0, shade, 0.95, even) || is(150.0, 0.98, 0.98, 0.95)
            }
            // It may run along something black on one side for a while.
            Shade::Black if line.thick <= 6.0 => {
                let faint = how != How::Alone && is(246.0, 0.995, 0.60, 0.45);
                let (edged, even) = match how {
                    How::Alone => (0.80, 0.65),
                    _ => (0.70, 0.60),
                };
                is(230.0, 0.985, edged, even) || faint
            }
            // As thick as the shadow under a table: that is never as black.
            Shade::Black => is(243.0, 0.995, 0.90, 0.85),
        }
    }
}

/// What is known when a line is asked whether it is a gutter.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum How {
    /// Nothing: it may be the only thing that makes this a page.
    Alone,
    /// Somebody said that these are pages.
    Told,
    /// There is one like it on this page already.
    Another,
}

/// What a line in a picture looks like from end to end.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Line {
    from: Spot,
    to: Spot,
    /// How much of its shade it is, and along what share of it.
    level: f64,
    shade: f64,
    /// The share of it with both its edges near.
    edged: f64,
    /// How thick it is, and the share of it that is.
    thick: f64,
    even: f64,
    /// How far the middle of the gutter is from it, at one end and at the
    /// other.
    off: (f64, f64),
}

impl Line {
    /// The middle of the gutter, from end to end. A line anywhere in a wide one
    /// is as good a gutter; and light with its edge there is on all of a panel
    /// and on no wedge of what is beside it.
    fn middle(&self) -> (Spot, Spot) {
        let (dx, dy) = (self.to.0 - self.from.0, self.to.1 - self.from.1);
        let long = dx.hypot(dy).max(1.0);
        let (nx, ny) = (-dy / long, dx / long);
        let moved = |at: Spot, by: f64| (at.0 + nx * by, at.1 + ny * by);
        (moved(self.from, self.off.0), moved(self.to, self.off.1))
    }

    fn score(&self) -> f64 {
        self.shade * self.shade * self.edged * self.even
    }

    /// Whether it looks like another one: a page has one kind of gutter, and
    /// where that is white a black line in a panel is a line of the drawing.
    fn is_like(&self, first: &Line) -> bool {
        (self.level - first.level).abs() <= 30.0
            && (self.thick - first.thick).abs() <= 1.5 + 0.4 * first.thick
    }

    /// Whether it goes across rather than down.
    fn across(&self) -> bool {
        (self.to.0 - self.from.0).abs() >= (self.to.1 - self.from.1).abs()
    }
}

struct Picture<'a> {
    grey: Grey<'a>,
    /// Where a white gutter could be, and a black one; for each, one that goes
    /// across and one that goes down.
    could: [[Vec<u8>; 2]; 2],
}

/// A pixel of a gutter's shade, and one with an edge near on both sides.
const SHADED: u8 = 1;
const THIN: u8 = 2;

/// The pixels of `picture` that could be a gutter's, and those next to them.
fn could(picture: Grey, shade: Shade, down: bool) -> Vec<u8> {
    let Grey {
        width,
        height,
        luma,
    } = picture;
    // The lines a gutter is thin along: down the picture for one across it.
    let (lines, long) = if down {
        (height, width)
    } else {
        (width, height)
    };
    let place = |line: usize, at: usize| {
        if down {
            line * width + at
        } else {
            at * width + line
        }
    };
    let far = REACH * 3 / 2;
    let (least, step) = shade.bars();
    let mut could = vec![0; luma.len()];
    for line in 0..lines {
        let of = |at: usize| shade.of(f64::from(luma[place(line, at)]));
        for at in 1..long.saturating_sub(1) {
            let level = of(at);
            if level < least {
                continue;
            }
            let edge = |other: usize| of(other) < level - step + 5.0;
            let thin = (at.saturating_sub(far)..at).rev().any(edge)
                && (at + 1..(at + far + 1).min(long)).any(edge);
            let mark = if thin { SHADED | THIN } else { SHADED };
            for near in at - 1..=at + 1 {
                could[place(line, near)] |= mark;
            }
        }
    }
    could
}

impl<'a> Picture<'a> {
    fn new(grey: Grey<'a>) -> Picture<'a> {
        let of = |shade| [false, true].map(|down| could(grey, shade, down));
        Picture {
            grey,
            could: [Shade::White, Shade::Black].map(of),
        }
    }

    /// The grey between four pixels.
    fn at(&self, x: f64, y: f64) -> f64 {
        #[allow(clippy::cast_precision_loss)]
        let (x, y) = (
            x.clamp(0.0, self.grey.width as f64 - 1.001),
            y.clamp(0.0, self.grey.height as f64 - 1.001),
        );
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let (left, top) = (x as usize, y as usize);
        #[allow(clippy::cast_precision_loss)]
        let (fx, fy) = (x - left as f64, y - top as f64);
        let of = |dx: usize, dy: usize| {
            f64::from(self.grey.luma[(top + dy) * self.grey.width + left + dx])
        };
        let (up, down) = (
            of(0, 0) + (of(1, 0) - of(0, 0)) * fx,
            of(0, 1) + (of(1, 1) - of(0, 1)) * fx,
        );
        up + (down - up) * fy
    }

    /// How much a line could be a gutter, 0 to 1, or `None` when it could not:
    /// by a few places along it, which is enough to turn nearly all of them
    /// away, and then by every pixel.
    fn could_be(&self, shade: Shade, a: Spot, b: Spot) -> Option<f64> {
        let (dx, dy) = (b.0 - a.0, b.1 - a.1);
        let could = &self.could[shade as usize][usize::from(dy.abs() > dx.abs())];
        let mark = |along: f64| {
            // Between two places in the picture, and so in it.
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            let (x, y) = (
                (a.0 + dx * along + 0.5) as usize,
                (a.1 + dy * along + 0.5) as usize,
            );
            could[y * self.grey.width + x]
        };
        #[allow(clippy::cast_precision_loss)]
        let looks = |many: usize, specks: usize, step: usize| {
            let (mut off, mut thin) = (0, 0);
            for k in 0..many {
                let mark = mark(((k * step % many) as f64 + 0.7) / (many as f64 + 0.4));
                thin += usize::from(mark & THIN != 0);
                off += usize::from(mark == 0);
                if off > specks {
                    return None;
                }
            }
            // With no edges near it, it is a line in the sky or in the dark.
            (thin * 2 >= many).then(|| (thin as f64 - 2.0 * off as f64) / many as f64)
        };
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let long = (dx.abs().max(dy.abs()) as usize).max(1);
        let specks = if shade == Shade::White { 12 } else { 2 };
        // Out of order at first, so that what is not one is found out soon.
        looks(FIRST_LOOKS, SPECKS, 7)?;
        looks(long, long * specks / 100, 1)
    }

    /// The line from one place to another, looked at all the way.
    fn line(&self, shade: Shade, from: Spot, to: Spot) -> Line {
        let (_, step) = shade.bars();
        let of = |x: f64, y: f64| shade.of(self.at(x, y));
        let (dx, dy) = (to.0 - from.0, to.1 - from.1);
        let long = (dx * dx + dy * dy).sqrt().max(1.0);
        let (ux, uy) = (dx / long, dy / long);
        let (nx, ny) = (-uy, ux);
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let steps = ((long - 2.0 * ENDS).max(8.0)) as usize;
        let mut core = Vec::with_capacity(steps);
        let mut places = Vec::with_capacity(steps);
        for step in 0..steps {
            #[allow(clippy::cast_precision_loss)]
            let along = ENDS + step as f64 + 0.5;
            let (x, y) = (from.0 + ux * along, from.1 + uy * along);
            let best = [0.0, 0.5, -0.5, 1.0, -1.0, 1.5, -1.5]
                .iter()
                .map(|off| (of(x + nx * off, y + ny * off), *off))
                .fold(
                    (-1.0, 0.0),
                    |best, one| if one.0 > best.0 { one } else { best },
                );
            core.push(best.0);
            places.push((x, y, best.1));
        }
        let level = middle(&mut core.clone());
        let slack = if shade == Shade::White { 45.0 } else { 22.0 };
        let (mut shaded, mut edged) = (0_usize, 0_usize);
        let mut thick = Vec::with_capacity(steps);
        // How far along it the middle of the gutter is how far to its side.
        let mut middles = Vec::with_capacity(steps);
        for (at, ((x, y, off), value)) in places.iter().zip(&core).enumerate() {
            if *value >= level - slack {
                shaded += 1;
            }
            let edge = |way: f64| {
                (1..=2 * REACH).find_map(|half| {
                    #[allow(clippy::cast_precision_loss)]
                    let out = half as f64 / 2.0;
                    let at = off + way * out;
                    (of(x + nx * at, y + ny * at) < level - step).then_some(out)
                })
            };
            if let (Some(left), Some(right)) = (edge(-1.0), edge(1.0)) {
                edged += 1;
                thick.push(left + right);
                #[allow(clippy::cast_precision_loss)]
                middles.push((ENDS + at as f64 + 0.5, off + (right - left) / 2.0));
            }
        }
        let usual = if thick.is_empty() {
            0.0
        } else {
            middle(&mut thick.clone())
        };
        let is_usual = |thick: f64| (thick - usual).abs() <= 1.2 + 0.2 * usual;
        let even = thick.iter().filter(|t| is_usual(**t)).count();
        // Where something white hangs into it, its middle is not known.
        let middles: Vec<Spot> = (middles.into_iter().zip(&thick))
            .filter(|(_, thick)| is_usual(**thick))
            .map(|(middle, _)| middle)
            .collect();
        #[allow(clippy::cast_precision_loss)]
        let share = |n: usize| n as f64 / steps as f64;
        Line {
            from,
            to,
            level,
            shade: share(shaded),
            edged: share(edged),
            thick: usual,
            even: share(even),
            off: through(&middles, long),
        }
    }

    /// The best line that cuts `sides`, one that goes across and one that goes
    /// down.
    fn lines(&self, shade: Shade, sides: &Sides) -> [Option<Line>; 2] {
        // Every other pixel of the sides is near enough to find a line by, and
        // the ones next to it are tried when it is found.
        let edge = around(sides, 2.0);
        let mut could: [Vec<(f64, Spot, Spot)>; 2] = [Vec::new(), Vec::new()];
        for (one, (side, a)) in edge.iter().enumerate() {
            for (other, b) in &edge[one + 1..] {
                if side == other {
                    continue;
                }
                if let Some(how) = self.could_be(shade, *a, *b) {
                    let down = (b.1 - a.1).abs() > (b.0 - a.0).abs();
                    could[usize::from(down)].push((how, *a, *b));
                }
            }
        }
        could.map(|mut could| {
            could.sort_by(|one, other| other.0.total_cmp(&one.0));
            let large = |a: Spot, b: Spot| {
                let (first, second) = cut(sides, a, b);
                large(&first, self) && large(&second, self)
            };
            let best = (could.iter())
                .filter(|(_, a, b)| large(*a, *b))
                .take(TRIED)
                .map(|(_, a, b)| self.line(shade, *a, *b))
                .reduce(|had, line| {
                    if line.score() > had.score() {
                        line
                    } else {
                        had
                    }
                })?;
            let ways = [(0.0, 0.0), (1.0, 0.0), (-1.0, 0.0), (0.0, 1.0), (0.0, -1.0)];
            let mut found = best;
            for (ax, ay) in ways {
                for (bx, by) in ways {
                    let (a, b) = (
                        self.inside((best.from.0 + ax, best.from.1 + ay)),
                        self.inside((best.to.0 + bx, best.to.1 + by)),
                    );
                    let line = self.line(shade, a, b);
                    if line.score() > found.score() {
                        found = line;
                    }
                }
            }
            Some(found)
        })
    }

    /// The nearest place in the picture.
    #[allow(clippy::cast_precision_loss)]
    fn inside(&self, (x, y): Spot) -> Spot {
        (
            x.clamp(0.0, self.grey.width as f64 - 1.0),
            y.clamp(0.0, self.grey.height as f64 - 1.0),
        )
    }

    /// The panels of the whole picture, and whether that is sure without
    /// anybody saying that it is a page.
    fn page(&self, sides: &Sides) -> (Page, bool) {
        let shades = [Shade::White, Shade::Black].map(|shade| (shade, self.lines(shade, sides)));
        for how in [How::Alone, How::Told] {
            for (shade, lines) in &shades {
                // Rows first: a page of rows and columns is read row by row.
                let sure = |line: &&Line| shade.sure(line, how);
                if let Some(line) = lines.iter().flatten().find(sure) {
                    let page = self.split((*shade, line), line, sides, &mut (MOST - 1));
                    return (page, how == How::Alone);
                }
            }
        }
        (Page::One, true)
    }

    /// The panels in a part of a page whose gutters are like `first`.
    fn part(&self, first: (Shade, &Line), sides: &Sides, left: &mut usize) -> Page {
        if *left == 0 {
            return Page::One;
        }
        let lines = self.lines(first.0, sides);
        let another = |line: &&Line| first.0.sure(line, How::Another) && line.is_like(first.1);
        match lines.iter().flatten().find(another) {
            Some(line) => self.split(first, line, sides, left),
            None => Page::One,
        }
    }

    /// A part of a page, with a line across it.
    fn split(&self, kind: (Shade, &Line), line: &Line, sides: &Sides, left: &mut usize) -> Page {
        *left -= 1;
        let across = line.across();
        let (from, to) = line.middle();
        let (first, second) = in_order(cut(sides, from, to), across);
        Page::Cut {
            line: (from, to),
            across,
            first: Box::new(self.part(kind, &first, left)),
            second: Box::new(self.part(kind, &second, left)),
        }
    }
}

/// Two parts, the one over the other first, or the one to the left of it.
fn in_order((one, other): (Sides, Sides), across: bool) -> (Sides, Sides) {
    let place = |sides: &Sides| {
        let (x, y) = centre(sides);
        if across { y } else { x }
    };
    if place(&one) <= place(&other) {
        (one, other)
    } else {
        (other, one)
    }
}

/// The straight line nearest to `places`: how high it is at 0 and at `long`.
/// Nowhere near enough of them, and it is level at nothing.
fn through(places: &[Spot], long: f64) -> (f64, f64) {
    #[allow(clippy::cast_precision_loss)]
    let many = places.len() as f64;
    if many < long / 3.0 {
        return (0.0, 0.0);
    }
    let (x, y) = (places.iter()).fold((0.0, 0.0), |sum, p| (sum.0 + p.0, sum.1 + p.1));
    let (x, y) = (x / many, y / many);
    let (up, across) = places.iter().fold((0.0, 0.0), |sum, p| {
        (sum.0 + (p.0 - x) * (p.1 - y), sum.1 + (p.0 - x).powi(2))
    });
    let lean = if across > 0.0 { up / across } else { 0.0 };
    (y - lean * x, y + lean * (long - x))
}

/// The middle one.
fn middle(values: &mut [f64]) -> f64 {
    let at = values.len() / 2;
    *values.select_nth_unstable_by(at, f64::total_cmp).1
}

/// Places along the sides, `apart` pixels apart, each with the side it is on.
fn around(sides: &Sides, apart: f64) -> Vec<(usize, Spot)> {
    let mut all = Vec::new();
    for (at, from) in sides.iter().enumerate() {
        let to = sides[(at + 1) % sides.len()];
        let (dx, dy) = (to.0 - from.0, to.1 - from.1);
        let long = dx.abs().max(dy.abs());
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let steps = (long / apart) as usize;
        for step in 0..steps {
            #[allow(clippy::cast_precision_loss)]
            let along = (step as f64 + 0.5) * apart / long;
            all.push((at, (from.0 + dx * along, from.1 + dy * along)));
        }
    }
    all
}

/// The two parts of `sides` on either side of a line.
fn cut(sides: &Sides, a: Spot, b: Spot) -> (Sides, Sides) {
    let side = |p: Spot| (b.0 - a.0) * (p.1 - a.1) - (b.1 - a.1) * (p.0 - a.0);
    let (mut one, mut other) = (Vec::new(), Vec::new());
    for (at, from) in sides.iter().enumerate() {
        let to = sides[(at + 1) % sides.len()];
        let (s, t) = (side(*from), side(to));
        if s >= 0.0 {
            one.push(*from);
        }
        if s <= 0.0 {
            other.push(*from);
        }
        if (s > 0.0 && t < 0.0) || (s < 0.0 && t > 0.0) {
            let along = s / (s - t);
            let on = (
                from.0 + (to.0 - from.0) * along,
                from.1 + (to.1 - from.1) * along,
            );
            one.push(on);
            other.push(on);
        }
    }
    (one, other)
}

/// Twice its area.
pub(crate) fn twice(sides: &Sides) -> f64 {
    (sides.iter().enumerate())
        .map(|(at, a)| {
            let b = sides[(at + 1) % sides.len()];
            a.0 * b.1 - b.0 * a.1
        })
        .sum::<f64>()
        .abs()
}

/// The middle of its corners.
pub(crate) fn centre(sides: &Sides) -> Spot {
    #[allow(clippy::cast_precision_loss)]
    let many = sides.len().max(1) as f64;
    let (x, y) = (sides.iter()).fold((0.0, 0.0), |sum, p| (sum.0 + p.0, sum.1 + p.1));
    (x / many, y / many)
}

/// Whether a part is large enough to be a panel, and not a sliver.
fn large(sides: &Sides, picture: &Picture) -> bool {
    if sides.len() < 3 {
        return false;
    }
    #[allow(clippy::cast_precision_loss)]
    let (wide, high) = (picture.grey.width as f64, picture.grey.height as f64);
    let area = twice(sides) / 2.0;
    let longest = (sides.iter())
        .flat_map(|a| {
            sides
                .iter()
                .map(move |b| (a.0 - b.0).powi(2) + (a.1 - b.1).powi(2))
        })
        .fold(0.0, f64::max)
        .sqrt();
    area >= LEAST_SHARE * wide * high && area / longest.max(1.0) >= LEAST_THICK * wide.min(high)
}

/// A panel, in shares of the picture.
#[derive(Debug, Clone, PartialEq)]
pub struct Panel {
    /// Its corners, in order round it. It is convex.
    pub corners: Vec<Spot>,
    /// The box round them.
    pub area: Area,
}

impl Panel {
    pub(crate) fn new(corners: Vec<Spot>) -> Panel {
        let points: Vec<Area> = (corners.iter())
            .map(|&(x, y)| Area {
                left: x,
                top: y,
                right: x,
                bottom: y,
            })
            .collect();
        let nothing = Area {
            left: 0.0,
            top: 0.0,
            right: 1.0,
            bottom: 1.0,
        };
        Panel {
            area: Area::around(&points).unwrap_or(nothing),
            corners,
        }
    }

    /// The same panel somewhere else: where the picture is on a canvas.
    #[must_use]
    pub fn moved(&self, to: impl Fn(Spot) -> Spot) -> Panel {
        Panel::new(self.corners.iter().copied().map(to).collect())
    }

    /// Its box where it is on a canvas, or `None` when a good part of it is off
    /// it.
    #[must_use]
    pub fn on_the_canvas(&self) -> Option<Area> {
        let Area {
            left,
            top,
            right,
            bottom,
        } = self.area;
        let there = Area {
            left: left.max(0.0),
            top: top.max(0.0),
            right: right.min(1.0),
            bottom: bottom.min(1.0),
        };
        let wide = (there.right - there.left).max(0.0) / (right - left).max(1e-9);
        let high = (there.bottom - there.top).max(0.0) / (bottom - top).max(1e-9);
        (wide * high > 0.85).then_some(there)
    }

    /// Whether a place in the picture is in it.
    #[must_use]
    pub fn holds(&self, (x, y): Spot) -> bool {
        let (mut over, mut under) = (false, false);
        for (at, a) in self.corners.iter().enumerate() {
            let b = self.corners[(at + 1) % self.corners.len()];
            let side = (b.0 - a.0) * (y - a.1) - (b.1 - a.1) * (x - a.0);
            over |= side > 0.0;
            under |= side < 0.0;
        }
        !(over && under)
    }
}

impl Page {
    /// The panels of `picture`, and whether that is sure without anybody saying
    /// that it is a page.
    #[must_use]
    pub fn of(picture: Grey) -> (Page, bool) {
        let Grey {
            width,
            height,
            luma,
        } = picture;
        if width < 60 || height < 60 || luma.len() != width * height {
            return (Page::One, true);
        }
        #[allow(clippy::cast_precision_loss)]
        let (right, bottom) = (width as f64 - 1.0, height as f64 - 1.0);
        let sides = vec![(0.0, 0.0), (right, 0.0), (right, bottom), (0.0, bottom)];
        let (page, sure) = Picture::new(picture).page(&sides);
        (page.scaled(1.0 / right, 1.0 / bottom), sure)
    }

    fn scaled(self, across: f64, down: f64) -> Page {
        let of = |(x, y): Spot| ((x * across).clamp(0.0, 1.0), (y * down).clamp(0.0, 1.0));
        match self {
            Page::One => Page::One,
            Page::Cut {
                line,
                across: over,
                first,
                second,
            } => Page::Cut {
                line: (of(line.0), of(line.1)),
                across: over,
                first: Box::new(first.scaled(across, down)),
                second: Box::new(second.scaled(across, down)),
            },
        }
    }

    /// How many panels there are.
    #[must_use]
    pub fn count(&self) -> usize {
        match self {
            Page::One => 1,
            Page::Cut { first, second, .. } => first.count() + second.count(),
        }
    }

    /// Whether it is panels one above another, and nothing beside anything.
    #[must_use]
    pub fn is_stacked(&self) -> bool {
        fn rows(page: &Page) -> bool {
            match page {
                Page::One => true,
                Page::Cut {
                    across,
                    first,
                    second,
                    ..
                } => *across && rows(first) && rows(second),
            }
        }
        self.count() > 1 && rows(self)
    }

    /// Its panels, in the order they are read in; and then the same page in fewer
    /// parts, for a line too short for every panel: its rows, whole, when they
    /// have more than one panel in them. Nothing for one drawing.
    #[must_use]
    pub fn parts(&self, reading: Reading) -> Vec<Vec<Panel>> {
        let whole = vec![(0.0, 0.0), (1.0, 0.0), (1.0, 1.0), (0.0, 1.0)];
        let mut parts = vec![(self, whole)];
        let mut found: Vec<Vec<Panel>> = Vec::new();
        loop {
            // Everything that is cut the way the first one is, down to the
            // panels that are not: a page of three rows is two cuts.
            let mut finer = Vec::new();
            for (page, sides) in &parts {
                match page {
                    Page::One => finer.push((*page, sides.clone())),
                    Page::Cut { across, .. } => {
                        page.along(*across, sides.clone(), reading, &mut finer);
                    }
                }
            }
            if finer.len() == parts.len() {
                found.reverse();
                return found;
            }
            let panels = finer.iter().map(|(_, sides)| Panel::new(sides.clone()));
            found.push(panels.collect());
            parts = finer;
        }
    }

    /// The parts of a page that is cut one way, in the order they are read in.
    fn along<'a>(
        &'a self,
        way: bool,
        sides: Sides,
        reading: Reading,
        out: &mut Vec<(&'a Page, Sides)>,
    ) {
        let Page::Cut {
            line,
            across,
            first,
            second,
        } = self
        else {
            return out.push((self, sides));
        };
        if *across != way {
            return out.push((self, sides));
        }
        let (one, other) = in_order(cut(&sides, line.0, line.1), way);
        if way || reading == Reading::LeftToRight {
            first.along(way, one, reading, out);
            second.along(way, other, reading, out);
        } else {
            second.along(way, other, reading, out);
            first.along(way, one, reading, out);
        }
    }

    /// The page as one word, for the cache: each cut, and then its two parts.
    #[must_use]
    pub fn word(&self) -> String {
        match self {
            Page::One => "one".to_owned(),
            Page::Cut {
                line: (a, b),
                across,
                first,
                second,
            } => format!(
                "{}/{}/{}/{}/{}|{}|{}",
                if *across { "rows" } else { "columns" },
                a.0,
                a.1,
                b.0,
                b.1,
                first.word(),
                second.word()
            ),
        }
    }

    /// A page written by [`Page::word`], or `None`.
    #[must_use]
    pub fn parse(word: &str) -> Option<Page> {
        fn next<'a>(words: &mut impl Iterator<Item = &'a str>, left: &mut usize) -> Option<Page> {
            let word = words.next()?;
            if word == "one" {
                return Some(Page::One);
            }
            *left = left.checked_sub(1)?;
            let mut fields = word.split('/');
            let across = match fields.next()? {
                "rows" => true,
                "columns" => false,
                _ => return None,
            };
            let mut share = || {
                let value: f64 = fields.next()?.parse().ok()?;
                (0.0..=1.0).contains(&value).then_some(value)
            };
            let line = ((share()?, share()?), (share()?, share()?));
            if fields.next().is_some() || line.0 == line.1 {
                return None;
            }
            Some(Page::Cut {
                line,
                across,
                first: Box::new(next(words, left)?),
                second: Box::new(next(words, left)?),
            })
        }
        let mut words = word.split('|');
        let page = next(&mut words, &mut (MOST - 1))?;
        words.next().is_none().then_some(page)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WIDE: usize = 640;
    const HIGH: usize = 480;

    /// How bright a drawing is at a place: patches of every grey but the ones
    /// gutters have, with ink round them and light in them.
    fn drawn(x: usize, y: usize) -> u8 {
        #[allow(clippy::cast_precision_loss)]
        let (x, y) = (x as f64, y as f64);
        let patch = (x / 61.0).sin() * (y / 47.0).cos() + (x / 23.0 + y / 31.0).sin() * 0.5;
        let ink = ((x * 0.9 + 14.0 * (y / 40.0).sin()) % 97.0) < 2.0;
        let light = (x - 150.0).hypot(y - 60.0) < 26.0;
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        match (ink, light) {
            (true, _) => 22,
            (_, true) => 236,
            _ => (105.0 + 38.0 * patch) as u8,
        }
    }

    /// A drawing with every pixel that `paint` answers for painted over.
    fn painted(paint: impl Fn(f64, f64) -> Option<u8>) -> Vec<u8> {
        let mut luma = Vec::with_capacity(WIDE * HIGH);
        for y in 0..HIGH {
            for x in 0..WIDE {
                #[allow(clippy::cast_precision_loss)]
                luma.push(paint(x as f64, y as f64).unwrap_or_else(|| drawn(x, y)));
            }
        }
        luma
    }

    /// Gutters `thick` pixels thick and `level` bright from one place to
    /// another, in shares of the picture.
    fn guttered(lines: &[(Spot, Spot)], thick: f64, level: u8) -> Vec<u8> {
        #[allow(clippy::cast_precision_loss)]
        let to = |(x, y): Spot| (x * WIDE as f64, y * HIGH as f64);
        painted(|x, y| {
            lines.iter().find_map(|(a, b)| {
                let (a, b) = (to(*a), to(*b));
                let (dx, dy) = (b.0 - a.0, b.1 - a.1);
                let long = dx.hypot(dy);
                let along = ((x - a.0) * dx + (y - a.1) * dy) / long;
                let off = ((x - a.0) * dy - (y - a.1) * dx).abs() / long;
                (off <= thick / 2.0 && (-thick..=long + thick).contains(&along)).then_some(level)
            })
        })
    }

    fn page(luma: &[u8]) -> (Page, bool) {
        let picture = Grey {
            width: WIDE,
            height: HIGH,
            luma,
        };
        Page::of(picture)
    }

    /// The middles of the panels, to a hundredth, in the order they are read.
    fn middles(page: &Page, reading: Reading) -> Vec<(i32, i32)> {
        #[allow(clippy::cast_possible_truncation)]
        let of = |panel: &Panel| {
            let (x, y) = centre(&panel.corners);
            ((100.0 * x).round() as i32, (100.0 * y).round() as i32)
        };
        page.parts(reading)
            .first()
            .map_or_else(Vec::new, |all| all.iter().map(of).collect())
    }

    type Lines = Vec<(Spot, Spot)>;
    type Middles = Vec<(i32, i32)>;

    /// Layouts, and the middle of every panel as they are read left to right.
    fn layouts() -> Vec<(&'static str, Lines, Middles)> {
        let across = |y: f64| ((0.0, y), (1.0, y));
        let down = |x: f64| ((x, 0.0), (x, 1.0));
        vec![
            ("two rows", vec![across(0.5)], vec![(50, 25), (50, 75)]),
            (
                "two side by side",
                vec![down(0.4)],
                vec![(20, 50), (70, 50)],
            ),
            (
                "one leaning",
                vec![((0.55, 0.0), (0.45, 1.0))],
                vec![(25, 50), (75, 50)],
            ),
            (
                "a slope",
                vec![((0.0, 0.6), (1.0, 0.4))],
                vec![(50, 25), (50, 75)],
            ),
            (
                "one beside two",
                vec![down(0.5), ((0.5, 0.5), (1.0, 0.5))],
                vec![(25, 50), (75, 25), (75, 75)],
            ),
            (
                "two beside one",
                vec![down(0.5), ((0.0, 0.4), (0.5, 0.4))],
                vec![(25, 20), (25, 70), (75, 50)],
            ),
            (
                "one over two",
                vec![across(0.5), ((0.4, 0.5), (0.4, 1.0))],
                vec![(50, 25), (20, 75), (70, 75)],
            ),
            (
                "four",
                vec![across(0.5), down(0.5)],
                vec![(25, 25), (75, 25), (25, 75), (75, 75)],
            ),
        ]
    }

    /// Mirrored, a page is the same page read the other way: the same panels
    /// come in the same order, on the other side.
    #[test]
    fn every_layout_is_found_and_read_in_either_direction() {
        for (thick, level) in [(6.0, 255), (4.0, 246), (4.0, 0)] {
            for (name, lines, wanted) in layouts() {
                let (found, sure) = page(&guttered(&lines, thick, level));
                let near = |found: Vec<(i32, i32)>, wanted: &[(i32, i32)]| {
                    let off = |(a, b): (&(i32, i32), &(i32, i32))| {
                        (a.0 - b.0).abs().max((a.1 - b.1).abs())
                    };
                    let close = found.iter().zip(wanted).all(|two| off(two) <= 2);
                    assert!(
                        found.len() == wanted.len() && close,
                        "{name}, {thick} of {level}: {found:?} for {wanted:?}"
                    );
                };
                near(middles(&found, Reading::LeftToRight), &wanted);
                assert!(sure, "{name}, {thick} of {level}");

                let over = |(x, y): Spot| (1.0 - x, y);
                let other: Lines = lines.iter().map(|(a, b)| (over(*a), over(*b))).collect();
                let (found, _) = page(&guttered(&other, thick, level));
                let wanted: Vec<_> = wanted.iter().map(|(x, y)| (100 - x, *y)).collect();
                near(middles(&found, Reading::RightToLeft), &wanted);
            }
        }
    }

    /// The line is in the middle of the gutter, along all of it, and so is every
    /// panel's edge.
    #[test]
    fn a_wide_gutter_is_parted_in_the_middle() {
        for thick in [5.0, 12.0, 24.0] {
            for (from, to) in [(0.5, 0.5), (0.4, 0.55), (0.62, 0.5)] {
                let lines = [((0.0, from), (1.0, to))];
                let (found, _) = page(&guttered(&lines, thick, 255));
                let Page::Cut { line: (a, b), .. } = found else {
                    panic!("{thick} from {from} to {to}");
                };
                let (a, b) = if a.0 < b.0 { (a, b) } else { (b, a) };
                #[allow(clippy::cast_precision_loss)]
                let off = (a.1 - from).abs().max((b.1 - to).abs()) * HIGH as f64;
                assert!(off < 1.2, "{thick} from {from} to {to}: {off}");
            }
        }
    }

    /// What is in one drawing and goes from edge to edge of it is no gutter.
    #[test]
    fn one_drawing_is_one_however_it_is_ruled() {
        let slope = |x: f64| 300.0 - 0.3 * x;
        type Paint = Box<dyn Fn(f64, f64) -> Option<u8>>;
        let drawings: Vec<(&str, Paint)> = vec![
            ("nothing", Box::new(|_, _| None)),
            // Bright over dark, and dark over bright.
            (
                "a horizon",
                Box::new(|_, y| Some(if y < 220.0 { 225 } else { 60 })),
            ),
            (
                "a wall",
                Box::new(|_, y| Some(if y < 300.0 { 40 } else { 250 })),
            ),
            // Dark, and not black; or black, and it ends or swells.
            (
                "a shelf",
                Box::new(|_, y| (238.0..244.0).contains(&y).then_some(48)),
            ),
            (
                "a table's edge",
                Box::new(|x, y| ((238.0..243.0).contains(&y) && x > 80.0).then_some(2)),
            ),
            (
                "a line of ink",
                Box::new(|x, y| {
                    let thick = 1.0 + 6.0 * (x / 90.0).sin().abs();
                    ((y - 240.0).abs() < thick && (x / 90.0).sin().abs() > 0.05).then_some(4)
                }),
            ),
            // The bars of a window, which stop at its frame.
            (
                "a window",
                Box::new(|x, y| {
                    let (inside, bar) = (
                        (150.0..490.0).contains(&x) && (60.0..420.0).contains(&y),
                        (x - 320.0).abs() < 4.0 || (y - 240.0).abs() < 4.0,
                    );
                    inside.then_some(if bar { 250 } else { 90 })
                }),
            ),
            // Light, which fades to its sides.
            (
                "a beam",
                Box::new(move |x, y| {
                    let off = (y - slope(x)).abs();
                    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                    let light = (250.0 - 3.6 * off) as u8;
                    (off < 40.0).then_some(light)
                }),
            ),
            // A border round all of it, and one picture on black.
            (
                "a border",
                Box::new(|x, y| {
                    let edge = x.min(y).min(639.0 - x).min(479.0 - y);
                    (edge < 9.0).then_some(255)
                }),
            ),
            (
                "bars over and under",
                Box::new(|_, y| (!(60.0..420.0).contains(&y)).then_some(0)),
            ),
            // A status window from side to side.
            (
                "a panel of text",
                Box::new(|_, y| (150.0..330.0).contains(&y).then_some(252)),
            ),
        ];
        for (name, paint) in drawings {
            let (found, _) = page(&painted(paint));
            assert_eq!(found, Page::One, "{name}");
        }
    }

    /// A gutter that something white hangs into for a while: that it is one is
    /// only certain to somebody who knows that this is a page.
    #[test]
    fn a_gutter_that_is_not_certain_needs_to_be_told() {
        let clean = guttered(&[((0.0, 0.5), (1.0, 0.5))], 6.0, 255);
        let mut covered = clean.clone();
        for y in HIGH / 2..HIGH / 2 + 11 {
            covered[y * WIDE + 300..][..45].fill(255);
        }
        let (whole, sure) = page(&clean);
        assert!(sure);
        assert_eq!(
            Artwork::Auto.reads(&whole, sure),
            Some(Reading::LeftToRight)
        );

        let (found, sure) = page(&covered);
        assert_eq!((found.count(), sure), (2, false));
        assert_eq!(Artwork::Auto.reads(&found, sure), None);
        assert_eq!(Artwork::Landscape.reads(&found, sure), None);
        assert_eq!(
            Artwork::Manhwa.reads(&found, sure),
            Some(Reading::LeftToRight)
        );
        assert_eq!(
            Artwork::Manga.reads(&found, sure),
            Some(Reading::RightToLeft)
        );
    }

    /// No choice makes a page of one drawing, and `landscape` leaves a certain
    /// page whole.
    #[test]
    fn what_the_pictures_are_is_chosen_by_name() {
        let two = page(&guttered(&[((0.0, 0.5), (1.0, 0.5))], 6.0, 255)).0;
        assert_eq!(Artwork::Landscape.reads(&two, true), None);
        for artwork in Artwork::ALL {
            assert_eq!(artwork.reads(&Page::One, true), None);
            assert_eq!(Artwork::parse(artwork.as_str()), Some(artwork));
            assert_eq!(
                Artwork::parse(&format!("  {artwork} ").to_uppercase()),
                Some(artwork)
            );
            assert!(!artwork.description().is_empty());
        }
        assert_eq!(Artwork::default(), Artwork::Auto);
        assert_eq!(Artwork::parse("comic"), None);
    }

    /// A page for a line too short for every panel is its rows, all of a row or
    /// none of it.
    #[test]
    fn a_page_is_rows_before_it_is_panels() {
        let lines = [
            ((0.0, 0.33), (1.0, 0.33)),
            ((0.0, 0.67), (1.0, 0.67)),
            ((0.33, 0.0), (0.33, 1.0)),
            ((0.67, 0.0), (0.67, 1.0)),
        ];
        let (nine, _) = page(&guttered(&lines, 5.0, 255));
        let parts = nine.parts(Reading::LeftToRight);
        let counts: Vec<usize> = parts.iter().map(Vec::len).collect();
        assert_eq!(counts, [9, 3]);
        assert!(!nine.is_stacked());
        for row in &parts[1] {
            assert!(row.area.left < 0.01 && row.area.right > 0.99, "{row:?}");
        }
        // Read from the right, the rows are the same and what is in them turned
        // round.
        let right = nine.parts(Reading::RightToLeft);
        assert_eq!(right[1], parts[1]);
        assert_eq!(right[0][0], parts[0][2]);

        let (rows, _) = page(&guttered(&lines[..2], 5.0, 255));
        assert_eq!(rows.parts(Reading::RightToLeft).len(), 1);
        assert!(rows.is_stacked());
        assert!(Page::One.parts(Reading::LeftToRight).is_empty());
    }

    /// What is kept of a page is the page, and anything else is nothing.
    #[test]
    fn a_page_is_the_same_when_it_is_read_back() {
        for (name, lines, _) in layouts() {
            let (found, _) = page(&guttered(&lines, 6.0, 255));
            let back = Page::parse(&found.word()).expect(name);
            assert_eq!(back.word(), found.word(), "{name}");
            assert_eq!(back.count(), found.count());
            let word = found.word();
            assert_eq!(
                Page::parse(&word[..word.len() - 3]),
                None,
                "{name} cut short"
            );
            assert_eq!(Page::parse(&format!("{word}|one")), None, "{name} and more");
        }
        assert_eq!(Page::parse(&Page::One.word()), Some(Page::One));
        for wrong in [
            "",
            "two",
            "rows",
            "rows/0/0/1|one|one",
            "rows/0/x/1/1|one|one",
        ] {
            assert_eq!(Page::parse(wrong), None, "{wrong:?}");
        }
    }

    /// Too small to have panels, or not the size it says it is, is one drawing
    /// and no panic.
    #[test]
    fn a_picture_with_nothing_in_it_is_one_drawing() {
        for (width, height, bytes) in [(0, 0, 0), (1, 1, 1), (59, 400, 59 * 400), (90, 90, 12)] {
            let luma = vec![255; bytes];
            let found = Page::of(Grey {
                width,
                height,
                luma: &luma,
            });
            assert_eq!(found, (Page::One, true));
        }
        for level in [0, 128, 255] {
            assert_eq!(page(&vec![level; WIDE * HIGH]).0, Page::One);
        }
    }

    /// Where a panel is on a canvas that cuts some of the picture off.
    #[test]
    fn a_panel_that_is_off_the_canvas_is_not_there() {
        let panel = Panel::new(vec![(0.0, 0.0), (0.5, 0.0), (0.5, 1.0), (0.0, 1.0)]);
        assert_eq!(panel.on_the_canvas(), Some(panel.area));
        let up = |by: f64| panel.moved(move |(x, y)| (x, y - by));
        let kept = up(0.1).on_the_canvas().expect("nearly all of it");
        assert!(kept.top.abs() < 1e-9 && (kept.bottom - 0.9).abs() < 1e-9);
        assert_eq!(up(0.4).on_the_canvas(), None);
        assert!(panel.holds((0.2, 0.5)) && !panel.holds((0.6, 0.5)));
    }
}
