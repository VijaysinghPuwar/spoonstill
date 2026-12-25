//! Whether a picture has words drawn into it (D-249).
//!
//! A status window, a sign or a letter held up to the camera has to be read, so
//! the camera keeps still over it. The kit's picture reader was already asked
//! for this and sees little of it: on 80 pictures with sixteen lettered ones it
//! named one. By rule it is not hard. Letters are the only marks in a drawing
//! that stand close together in a straight row, all of one height, drawn with
//! one width of stroke — window panes come nearest, and they are too full, too
//! unlike or too few.
//!
//! So: marks lighter or darker than what is round them, joined into rows by the
//! nearest neighbour to the right, and a row counted when it is as even as
//! lettering is. Any alphabet with separate letters will do and the words are
//! never read. Nothing here needs the kit, and a picture it is unsure of simply
//! moves like any other.
//!
//! Pure, and in whole numbers up to the last few fractions, so the same pixels
//! give the same answer on every machine.

/// The long edge a picture is read at. Lettering big enough to be read on a
/// phone is ten pixels high or more here.
pub const LONG_EDGE: u32 = 720;

/// How many letters make a picture lettered: a word or two. Seven happen by
/// chance in a leaded window.
const LETTERED: usize = 8;

/// How far round a pixel its surroundings go, each way.
const ROUND: usize = 10;
/// How much lighter or darker than its surroundings a mark is, of 255. Each is
/// a reading of its own: faint lettering is only there at the first, and small
/// bold letters that touch at the first come apart at the others.
const STANDS_OUT: [i64; 3] = [16, 40, 60];
/// The heights a letter comes in, in pixels.
const HEIGHTS: std::ops::RangeInclusive<usize> = 6..=70;

/// A picture in grey, a byte a pixel, row by row.
#[derive(Debug, Clone, Copy)]
pub struct Grey<'a> {
    /// Pixels across.
    pub width: usize,
    /// Pixels down.
    pub height: usize,
    /// `width * height` levels.
    pub luma: &'a [u8],
}

/// A box in a picture or on a frame, as shares of it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Area {
    /// Its left edge.
    pub left: f64,
    /// Its top.
    pub top: f64,
    /// Its right edge.
    pub right: f64,
    /// Its bottom.
    pub bottom: f64,
}

impl Area {
    /// Whether the two share any of the frame.
    #[must_use]
    pub fn touches(&self, other: &Area) -> bool {
        self.left < other.right
            && other.left < self.right
            && self.top < other.bottom
            && other.top < self.bottom
    }
}

/// One row of lettering.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Row {
    /// How many letters stand in it.
    pub letters: usize,
    /// Where in the picture it is.
    pub area: Area,
}

impl Row {
    /// The row as one line of the cache, to the last digit: what is read back
    /// has to be what was found. A caption's place is worked out from it, and
    /// a scene whose caption moved by a hair is drawn again.
    #[must_use]
    pub fn line(&self) -> String {
        let Area {
            left,
            top,
            right,
            bottom,
        } = self.area;
        format!("{}\t{left}\t{top}\t{right}\t{bottom}", self.letters)
    }

    /// A line written by [`Row::line`], or `None`.
    #[must_use]
    pub fn parse(line: &str) -> Option<Row> {
        let mut fields = line.split('\t');
        let letters = fields.next()?.parse().ok()?;
        let mut share = || {
            let value: f64 = fields.next()?.parse().ok()?;
            (0.0..=1.0).contains(&value).then_some(value)
        };
        let (left, top, right, bottom) = (share()?, share()?, share()?, share()?);
        (left < right && top < bottom && fields.next().is_none()).then_some(Row {
            letters,
            area: Area {
                left,
                top,
                right,
                bottom,
            },
        })
    }
}

/// Whether these rows are writing a viewer would stop to read.
#[must_use]
pub fn is_lettered(rows: &[Row]) -> bool {
    letters(rows) >= LETTERED
}

/// The rows of lettering in a picture, light on dark and dark on light.
///
/// Empty when `luma` is not `width * height` bytes.
#[must_use]
pub fn rows(picture: Grey) -> Vec<Row> {
    let Grey {
        width,
        height,
        luma,
    } = picture;
    if width == 0 || height == 0 || luma.len() != width * height {
        return Vec::new();
    }
    let round = surroundings(picture);
    #[allow(clippy::cast_possible_wrap)]
    let across = (2 * ROUND as i64 + 1) * (2 * ROUND as i64 + 1);
    let read = |least: i64| -> Vec<Row> {
        [1, -1]
            .into_iter()
            .flat_map(|side| {
                let stands_out: Vec<bool> = luma
                    .iter()
                    .zip(&round)
                    .map(|(own, sum)| side * (i64::from(*own) * across - sum) > least * across)
                    .collect();
                rows_of(&marks(&stands_out, width), width, height)
            })
            .collect()
    };
    // The reading that makes out the most, and the faintest of equals.
    STANDS_OUT
        .map(read)
        .into_iter()
        .rev()
        .max_by_key(|rows| letters(rows))
        .unwrap_or_default()
}

fn letters(rows: &[Row]) -> usize {
    rows.iter().map(|row| row.letters).sum()
}

/// The sum of the levels round every pixel, the picture's edge repeated.
fn surroundings(picture: Grey) -> Vec<i64> {
    let Grey {
        width,
        height,
        luma,
    } = picture;
    let along = |line: &dyn Fn(usize) -> i64, length: usize, out: &mut dyn FnMut(usize, i64)| {
        let at = |i: usize| line(i.saturating_sub(ROUND).min(length - 1));
        let mut sum: i64 = (0..=2 * ROUND).map(at).sum();
        for i in 0..length {
            out(i, sum);
            sum += at(i + 2 * ROUND + 1) - at(i);
        }
    };
    let mut across = vec![0i64; width * height];
    for (from, to) in luma.chunks(width).zip(across.chunks_mut(width)) {
        along(&|x| i64::from(from[x]), width, &mut |x, sum| to[x] = sum);
    }
    let mut both = vec![0i64; width * height];
    for x in 0..width {
        along(&|y| across[y * width + x], height, &mut |y, sum| {
            both[y * width + x] = sum;
        });
    }
    both
}

/// One connected mark: its box, how many pixels it covers, and how many runs of
/// pixels it is made of.
#[derive(Debug, Clone, Copy)]
struct Mark {
    left: usize,
    top: usize,
    right: usize,
    bottom: usize,
    area: usize,
    runs: usize,
}

impl Mark {
    fn width(&self) -> f64 {
        real(self.right - self.left)
    }
    fn height(&self) -> f64 {
        real(self.bottom - self.top)
    }
    fn fill(&self) -> f64 {
        real(self.area) / (self.width() * self.height())
    }
    /// The width of its stroke: the pixels in a run, on average.
    fn stroke(&self) -> f64 {
        real(self.area) / real(self.runs)
    }
    fn middle(&self) -> (f64, f64) {
        (
            real(self.left + self.right) / 2.0,
            real(self.top + self.bottom) / 2.0,
        )
    }
    /// Whether a letter could have this shape.
    fn is_a_letter(&self) -> bool {
        let (w, h) = (self.width(), self.height());
        HEIGHTS.contains(&(self.bottom - self.top))
            && w <= 1.7 * h
            && self.area >= 6
            && self.fill() >= 0.18
            // An I fills its box. Anything as full and wider is a pane.
            && (self.fill() <= 0.82 || w <= 0.45 * h)
            && self.stroke() <= 0.55 * h
    }
}

#[allow(clippy::cast_precision_loss)]
fn real(n: usize) -> f64 {
    n as f64
}

/// The marks in a picture of what stands out, touching corners and all, that a
/// letter could be, from left to right.
fn marks(stands_out: &[bool], width: usize) -> Vec<Mark> {
    fn root(parents: &mut [usize], mut of: usize) -> usize {
        while parents[of] != of {
            parents[of] = parents[parents[of]];
            of = parents[of];
        }
        of
    }
    let mut parents: Vec<usize> = Vec::new();
    let mut whole: Vec<Mark> = Vec::new();
    let mut above: Vec<(usize, usize, usize)> = Vec::new();
    for (y, line) in stands_out.chunks(width).enumerate() {
        let mut here = Vec::new();
        let mut first = 0;
        let mut x = 0;
        while x < width {
            if !line[x] {
                x += 1;
                continue;
            }
            let left = x;
            while x < width && line[x] {
                x += 1;
            }
            let own = whole.len();
            parents.push(own);
            whole.push(Mark {
                left,
                top: y,
                right: x,
                bottom: y + 1,
                area: x - left,
                runs: 1,
            });
            while first < above.len() && above[first].1 < left {
                first += 1;
            }
            for &(from, _, other) in above[first..].iter().take_while(|run| run.0 <= x) {
                debug_assert!(from <= x);
                let (a, b) = (root(&mut parents, own), root(&mut parents, other));
                if a != b {
                    parents[a] = b;
                    let (joining, into) = (whole[a], &mut whole[b]);
                    into.left = into.left.min(joining.left);
                    into.top = into.top.min(joining.top);
                    into.right = into.right.max(joining.right);
                    into.bottom = into.bottom.max(joining.bottom);
                    into.area += joining.area;
                    into.runs += joining.runs;
                }
            }
            here.push((left, x, own));
        }
        above = here;
    }
    let mut kept: Vec<Mark> = (0..whole.len())
        .filter(|&at| parents[at] == at)
        .map(|at| whole[at])
        .filter(Mark::is_a_letter)
        .collect();
    kept.sort_by_key(|mark| (mark.left, mark.top, mark.right, mark.bottom));
    kept
}

/// The rows these marks stand in that are as even as lettering, in a picture
/// of this size.
fn rows_of(marks: &[Mark], width: usize, height: usize) -> Vec<Row> {
    let mut found = Vec::new();
    let mut used = vec![false; marks.len()];
    straight_rows(marks, &mut used, &mut |row| {
        let kept = is_lettering(row);
        if kept {
            found.push(row.to_vec());
        }
        kept
    });
    // The rest of a sign, once it is sure to be one.
    while found.iter().map(Vec::len).sum::<usize>() >= LETTERED {
        let before = found.len();
        straight_rows(marks, &mut used, &mut |row| {
            let kept = is_like_lettering(row) && found.iter().any(|line| are_lines(line, row));
            if kept {
                found.push(row.to_vec());
            }
            kept
        });
        if found.len() == before {
            break;
        }
    }
    found
        .iter()
        .map(|row| {
            let own = extent(row);
            Row {
                letters: row.len(),
                area: Area {
                    left: real(own.left) / real(width),
                    top: real(own.top) / real(height),
                    right: real(own.right) / real(width),
                    bottom: real(own.bottom) / real(height),
                },
            }
        })
        .collect()
}

/// Every straight row of the marks that are not `used`, each mark in one of
/// them. Those in a row that is `wanted` are used from then on.
fn straight_rows(marks: &[Mark], used: &mut [bool], wanted: &mut dyn FnMut(&[Mark]) -> bool) {
    let mut taken = used.to_vec();
    for start in 0..marks.len() {
        if taken[start] {
            continue;
        }
        let mut row = vec![start];
        while let Some(next) = to_the_right_of(&row, marks, &taken) {
            row.push(next);
        }
        let Some(kept) = straightened(&row, marks) else {
            continue;
        };
        let letters: Vec<Mark> = kept.iter().map(|at| marks[*at]).collect();
        let wanted = wanted(&letters);
        for at in kept {
            taken[at] = true;
            used[at] = wanted;
        }
    }
}

/// The box round a row, as one mark.
fn extent(row: &[Mark]) -> Mark {
    let mut whole = row[0];
    for mark in row {
        whole.left = whole.left.min(mark.left);
        whole.top = whole.top.min(mark.top);
        whole.right = whole.right.max(mark.right);
        whole.bottom = whole.bottom.max(mark.bottom);
    }
    whole
}

/// Whether two rows are lines of one text: one over the other, no farther
/// apart than lines are, in type of about one size.
fn are_lines(a: &[Mark], b: &[Mark]) -> bool {
    let tall = |row: &[Mark]| middle_of(row.iter().map(Mark::height));
    let (big, small) = (tall(a).max(tall(b)), tall(a).min(tall(b)));
    let (a, b) = (extent(a), extent(b));
    let apart = real(a.top.max(b.top)) - real(a.bottom.min(b.bottom));
    a.left < b.right && b.left < a.right && apart <= 2.0 * big && small >= 0.4 * big
}

/// The mark that comes after the last one in `row`: near, of about its height,
/// and where the row so far says it should be.
fn to_the_right_of(row: &[usize], marks: &[Mark], taken: &[bool]) -> Option<usize> {
    let last = *row.last()?;
    let own = marks[last];
    let (x, y) = own.middle();
    let slope = (row.len() >= 2).then(|| slope_of(row, marks).0);
    let mut best: Option<(f64, usize)> = None;
    for (at, mark) in marks.iter().enumerate().skip(last + 1) {
        let gap = real(mark.left) - real(own.right);
        if gap > real(*HEIGHTS.end()) {
            break;
        }
        let tallest = own.height().max(mark.height());
        let ratio = mark.height() / own.height();
        if taken[at]
            || gap > tallest
            || gap < -0.35 * own.height().min(mark.height())
            || real(mark.left) < real(own.left) + 0.3 * own.width()
            || !(0.7..=1.43).contains(&ratio)
        {
            continue;
        }
        let (dx, dy) = (mark.middle().0 - x, mark.middle().1 - y);
        let own_slope = dy / dx.max(1.0);
        if dy.abs() > 0.42 * tallest * (dx / tallest).max(1.0)
            || slope.is_some_and(|slope| (own_slope - slope).abs() > 0.35)
        {
            continue;
        }
        let cost = gap.max(0.0) + (dy - slope.unwrap_or(0.0) * dx).abs();
        if best.is_none_or(|(least, _)| cost < least) {
            best = Some((cost, at));
        }
    }
    best.map(|(_, at)| at)
}

/// The straight line through the middles of a row: its slope, and its height at
/// zero.
fn slope_of(row: &[usize], marks: &[Mark]) -> (f64, f64) {
    let n = real(row.len());
    let (mut sx, mut sy, mut sxx, mut sxy) = (0.0, 0.0, 0.0, 0.0);
    for at in row {
        let (x, y) = marks[*at].middle();
        sx += x;
        sy += y;
        sxx += x * x;
        sxy += x * y;
    }
    let spread = n * sxx - sx * sx;
    if spread.abs() < 1e-9 {
        return (0.0, sy / n);
    }
    let slope = (n * sxy - sx * sy) / spread;
    (slope, (sy - slope * sx) / n)
}

/// The row without the marks that only happened to be next to it, or `None`
/// when too little is left to be a word.
fn straightened(row: &[usize], marks: &[Mark]) -> Option<Vec<usize>> {
    let mut kept = row.to_vec();
    loop {
        if kept.len() < 5 {
            return None;
        }
        let tall = middle_of(kept.iter().map(|at| marks[*at].height()));
        let (slope, zero) = slope_of(&kept, marks);
        let off = |at: &usize| {
            let mark = &marks[*at];
            let (x, y) = mark.middle();
            ((y - (slope * x + zero)).abs() / tall).max((mark.height() - tall).abs() / tall)
        };
        let (at, worst) = kept
            .iter()
            .enumerate()
            .map(|(i, mark)| (i, off(mark)))
            .fold((0, 0.0), |a, b| if b.1 > a.1 { b } else { a });
        if worst <= 0.28 {
            return Some(kept);
        }
        kept.remove(at);
    }
}

fn middle_of(values: impl Iterator<Item = f64>) -> f64 {
    let mut values: Vec<f64> = values.collect();
    values.sort_by(f64::total_cmp);
    let half = values.len() / 2;
    match values.len() {
        0 => 0.0,
        n if n % 2 == 1 => values[half],
        _ => f64::midpoint(values[half - 1], values[half]),
    }
}

/// The mean of some numbers and how far from it they lie.
fn spread_of(values: &[f64]) -> (f64, f64) {
    let n = real(values.len()).max(1.0);
    let mean = values.iter().sum::<f64>() / n;
    let square = values.iter().map(|v| (v - mean) * (v - mean)).sum::<f64>() / n;
    (mean, square.sqrt())
}

/// Whether a straight row of marks is as even as letters are. The more of them
/// there are, the less it can be chance and the less even they need to be.
fn is_lettering(row: &[Mark]) -> bool {
    is_as_even_as(
        row,
        match row.len() {
            12.. => (0.18, 0.055, 0.35),
            8..=11 => (0.13, 0.032, 0.32),
            5..=7 => (0.075, 0.028, 0.22),
            _ => return false,
        },
    )
}

/// The same of a row beside one that is lettering, which makes it far less
/// likely to be chance. A plus sign among six capitals is enough to fail the
/// other.
fn is_like_lettering(row: &[Mark]) -> bool {
    is_as_even_as(row, (0.18, 0.055, 0.35))
}

/// Whether the marks in a row are alike: how far their heights may be from one
/// another, how far off a straight line they may be, and how far their strokes
/// may differ.
fn is_as_even_as(row: &[Mark], (heights_off, off_line, strokes_off): (f64, f64, f64)) -> bool {
    let heights: Vec<f64> = row.iter().map(Mark::height).collect();
    let tall = middle_of(heights.iter().copied());
    let uneven = spread_of(&heights).1 / tall;
    let strokes: Vec<f64> = row.iter().map(Mark::stroke).collect();
    let (stroke, off) = spread_of(&strokes);
    let strokes = off / stroke;
    // I, l and 1 fill their boxes and say nothing of the rest.
    let mut fills: Vec<f64> = row
        .iter()
        .filter(|mark| mark.width() > 0.4 * mark.height())
        .map(Mark::fill)
        .collect();
    if fills.len() < 3 {
        fills = row.iter().map(Mark::fill).collect();
    }
    let (fill, fills) = spread_of(&fills);
    let all: Vec<usize> = (0..row.len()).collect();
    let (slope, zero) = slope_of(&all, row);
    let bent = row
        .iter()
        .map(|mark| {
            let (x, y) = mark.middle();
            (y - (slope * x + zero)).abs()
        })
        .sum::<f64>()
        / real(row.len())
        / tall;
    let right = row.iter().map(|mark| mark.right).max().unwrap_or(0);
    let left = row.iter().map(|mark| mark.left).min().unwrap_or(0);
    let long = real(right - left) / tall;

    let fullest = if row.len() >= 12 { 0.66 } else { 0.62 };
    (0.33..=fullest).contains(&fill)
        && fills <= 0.125
        && slope.abs() <= 0.5
        && long >= 3.0
        && uneven <= heights_off
        && bent <= off_line
        && strokes <= strokes_off
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Eleven capitals, five dots by seven.
    const FONT: &str = "\
A .###. #...# #...# ##### #...# #...# #...#
C .###. #...# #.... #.... #.... #...# .###.
D ####. #...# #...# #...# #...# #...# ####.
E ##### #.... #.... ####. #.... #.... #####
K #...# #..#. #.#.. ##... #.#.. #..#. #...#
L #.... #.... #.... #.... #.... #.... #####
N #...# ##..# #.#.# #.#.# #..## #...# #...#
O .###. #...# #...# #...# #...# #...# .###.
R ####. #...# #...# ####. #.#.. #..#. #...#
S .#### #.... #.... .###. ....# ....# ####.
T ##### ..#.. ..#.. ..#.. ..#.. ..#.. ..#..";

    struct Page {
        width: usize,
        height: usize,
        luma: Vec<u8>,
    }

    impl Page {
        fn new(width: usize, height: usize, level: u8) -> Page {
            Page {
                width,
                height,
                luma: vec![level; width * height],
            }
        }

        fn grey(&self) -> Grey<'_> {
            Grey {
                width: self.width,
                height: self.height,
                luma: &self.luma,
            }
        }

        fn fill(&mut self, (x, y): (usize, usize), (w, h): (usize, usize), level: u8) {
            for row in y..(y + h).min(self.height) {
                self.luma[row * self.width + x..row * self.width + (x + w).min(self.width)]
                    .fill(level);
            }
        }

        /// Write a line with dots `dot` pixels across.
        fn write(&mut self, text: &str, (x, y): (usize, usize), dot: usize, level: u8) {
            for (at, letter) in text.chars().enumerate() {
                let Some(shape) = FONT.lines().find(|line| line.starts_with(letter)) else {
                    continue;
                };
                for (row, dots) in shape[2..].split(' ').enumerate() {
                    for (column, _) in dots.chars().enumerate().filter(|(_, c)| *c == '#') {
                        let left = x + (at * 6 + column) * dot;
                        self.fill((left, y + row * dot), (dot, dot), level);
                    }
                }
            }
        }

        fn is_lettered(&self) -> bool {
            is_lettered(&rows(self.grey()))
        }
    }

    #[test]
    fn a_sign_is_found_where_it_is_light_or_dark_and_large_or_small() {
        for (dot, ground, ink) in [(2, 40, 220), (2, 230, 30), (4, 60, 200), (2, 120, 160)] {
            let mut page = Page::new(720, 480, ground);
            page.write("DOOR LOCKED", (200, 300), dot, ink);
            let found = rows(page.grey());
            assert!(is_lettered(&found), "{dot} {ground} {ink}: {found:?}");
            let (left, top, right, bottom) = found.iter().fold(
                (1.0_f64, 1.0_f64, 0.0_f64, 0.0_f64),
                |(left, top, right, bottom), row| {
                    (
                        left.min(row.area.left),
                        top.min(row.area.top),
                        right.max(row.area.right),
                        bottom.max(row.area.bottom),
                    )
                },
            );
            let near = |found: f64, pixels: usize, of: usize| {
                assert!(
                    (found - real(pixels) / real(of)).abs() < 0.01,
                    "{found} {pixels}"
                );
            };
            near(left, 200, 720);
            near(right, 200 + (10 * 6 + 5) * dot, 720);
            near(top, 300, 480);
            near(bottom, 300 + 7 * dot, 480);
        }
    }

    /// A line with a plus sign in it is not even enough to be taken for one by
    /// itself. Under a line that is, it is the rest of the sign, and captions
    /// that did not know of it lay over it.
    #[test]
    fn the_second_line_of_a_sign_is_found_beside_the_first() {
        let sign = |first: &str, second_at: (usize, usize)| {
            let mut page = Page::new(720, 480, 40);
            page.write(first, (200, 200), 3, 220);
            page.write("LOANS", second_at, 3, 220);
            // The plus: five dots by five, on the middle of the line.
            let (x, y) = (second_at.0 + 5 * 18, second_at.1 + 3);
            page.fill((x, y + 6), (15, 3), 220);
            page.fill((x + 6, y), (3, 15), 220);
            rows(page.grey())
        };
        let below = |found: &[Row]| found.iter().any(|row| row.area.top > 0.45);

        let found = sign("DOOR LOCKED", (230, 230));
        assert!(below(&found), "{found:?}");
        assert!(!below(&sign("", (230, 230))), "by itself it may be chance");
        assert!(!below(&sign("DOOR LOCKED", (230, 380))), "too far below");
        assert!(!below(&sign("DOOR LOCKED", (560, 230))), "not under it");
    }

    /// What a drawing is full of and nobody reads: a leaded window, a fence, a
    /// row of tiles, rain, a single short word on a jar.
    #[test]
    fn a_window_a_fence_and_rain_are_not_words() {
        let blank = Page::new(720, 480, 90);
        assert!(!blank.is_lettered());

        let mut window = Page::new(720, 480, 200);
        for row in 0..14 {
            for column in 0..20 {
                window.fill((60 + column * 30, 20 + row * 30), (26, 26), 70);
            }
        }
        assert!(!window.is_lettered());

        let mut fence = Page::new(720, 480, 150);
        for post in 0..60 {
            fence.fill((10 + post * 12, 100), (5, 60), 40);
        }
        fence.fill((0, 120), (720, 6), 40);
        assert!(!fence.is_lettered());

        let mut tiles = Page::new(720, 480, 210);
        for tile in 0..30 {
            tiles.fill((tile * 24, 200), (20, 14), 100);
        }
        assert!(!tiles.is_lettered());

        // Marks of every size at every height, from a fixed stream of numbers.
        let mut rain = Page::new(720, 480, 60);
        let mut n = 88_172_645_463_325_252_u64;
        let mut next = |most: usize| {
            n ^= n << 13;
            n ^= n >> 7;
            n ^= n << 17;
            #[allow(clippy::cast_possible_truncation)]
            {
                (n % most as u64) as usize
            }
        };
        for _ in 0..900 {
            let (x, y) = (next(700), next(440));
            let size = (1 + next(4), 6 + next(30));
            rain.fill((x, y), size, 170);
        }
        assert!(!rain.is_lettered());

        let mut jar = Page::new(720, 480, 180);
        jar.write("SALT", (300, 200), 3, 40);
        assert!(!jar.is_lettered(), "a word is not writing");
    }

    #[test]
    fn a_picture_that_is_not_one_has_no_words() {
        for (width, height, bytes) in [(0, 0, 0), (720, 480, 10), (3, 0, 0), (1, 1, 1)] {
            let luma = vec![7; bytes];
            let picture = Grey {
                width,
                height,
                luma: &luma,
            };
            assert_eq!(rows(picture), []);
        }
    }

    /// Exactly: a sign's place is a number of pixels out of 720, which four
    /// digits do not hold.
    #[test]
    fn a_row_survives_the_cache() {
        for (at, dot) in [(101, 2), (230, 3), (317, 4)] {
            let mut page = Page::new(720, 720, 40);
            page.write("DOOR LOCKED", (at, at), dot, 220);
            let found = rows(page.grey());
            assert!(!found.is_empty());
            for row in found {
                assert_eq!(Row::parse(&row.line()), Some(row), "{}", row.line());
            }
        }
        for damaged in [
            "",
            "11",
            "11\t0.1\t0.2\t0.3",
            "x\t0.1\t0.2\t0.3\t0.4",
            "11\t0.3\t0.2\t0.1\t0.4",
            "11\t0.1\t0.2\tNaN\t0.4",
            "11\t0.1\t0.2\t0.3\t0.4\t0.5",
        ] {
            assert_eq!(Row::parse(damaged), None, "{damaged}");
        }
    }
}
