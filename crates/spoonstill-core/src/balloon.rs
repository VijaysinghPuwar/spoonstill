//! Speech balloons in a picture, and boxes with narration in them (D-254).
//!
//! What somebody says in a comic is where a reader looks first, and a camera
//! that films the picture should go there. The kit's reader was taught thought
//! bubbles with a drawing in them and does not know a balloon with words; but a
//! balloon can be told from anything else by rule, as lettering can
//! ([`crate::lettering`]). It is a closed shape, nearly white all over, nearly
//! as full as the smallest bulging shape round it, with a dark line or a dark
//! picture round that, and in it a line of writing: low, wide, and full from its
//! one end to the other. A white face has marks in it too, and they are none of
//! these.
//!
//! In a film of 751 pictures it finds the balloon in 71 of the 75 that were
//! asked for one, and nothing in the 2,124 pictures of three films that have
//! none. On 140 panels of a printed comic, which it was not made on, it is wrong
//! once, about a face. Nothing here needs the kit, and the words are not read.
//!
//! Pure, and in whole numbers up to the last few shares, so the same pixels
//! give the same answer on every machine.

use crate::lettering::{Area, Grey};

/// What counts as white: a balloon is paper, and a picture's lights seldom are.
const WHITE: u8 = 232;
/// What counts as ink at its darkest.
const INK: u8 = 130;
/// How much of the picture a balloon takes: smaller cannot be read on a phone,
/// and larger is a white page or a white wall.
const SHARE: (f64, f64) = (0.004, 0.25);
/// How wide and how high it is at least, as shares of the picture's long edge.
const LEAST: (f64, f64) = (0.055, 0.030);
/// How much of its box it fills: an oval 0.79, a box all of it. A tail takes a
/// little away.
const FULL: f64 = 0.58;
/// How much of its hull it fills: balloons bulge, and a splash of light does not.
const BULGES: f64 = 0.84;
/// How much of it is writing.
const WRITTEN: (f64, f64) = (0.012, 0.40);
/// How much of its height a line may take, or it is a drawing in a thought.
const LINE: f64 = 0.46;
/// How far out from its edge the dark round it is looked for, in pixels.
const ROUND: usize = 5;
/// How dark that is at the most, on average.
const DARK_ROUND: usize = 125;

/// The balloons in a picture, the largest first.
///
/// Empty when `luma` is not `width * height` bytes.
#[must_use]
pub fn balloons(picture: Grey) -> Vec<Area> {
    let Grey {
        width,
        height,
        luma,
    } = picture;
    if width == 0 || height == 0 || luma.len() != width * height {
        return Vec::new();
    }
    let mut taken = vec![false; luma.len()];
    let mut found: Vec<(usize, Area)> = Vec::new();
    for start in 0..luma.len() {
        if taken[start] || luma[start] < WHITE {
            continue;
        }
        let light = Patch::grown(start, width, height, false, &mut taken, |at| {
            luma[at] >= WHITE
        });
        if let Some(size) = light.is_a_balloon(picture) {
            found.push((size, light.area(width, height)));
        }
    }
    found.sort_by(|a, b| {
        (b.0.cmp(&a.0))
            .then(a.1.top.total_cmp(&b.1.top))
            .then(a.1.left.total_cmp(&b.1.left))
    });
    found.into_iter().map(|(_, area)| area).collect()
}

/// Pixels that hang together.
struct Patch {
    pixels: Vec<usize>,
    left: usize,
    top: usize,
    right: usize,
    bottom: usize,
}

impl Patch {
    /// Everything that hangs together with `start` and is `wanted`, over the
    /// corners too when `corners`.
    fn grown(
        start: usize,
        width: usize,
        height: usize,
        corners: bool,
        taken: &mut [bool],
        wanted: impl Fn(usize) -> bool,
    ) -> Patch {
        let mut patch = Patch {
            pixels: vec![start],
            left: start % width,
            top: start / width,
            right: start % width,
            bottom: start / width,
        };
        taken[start] = true;
        let mut next = 0;
        while let Some(&at) = patch.pixels.get(next) {
            next += 1;
            let (x, y) = (at % width, at / width);
            patch.left = patch.left.min(x);
            patch.right = patch.right.max(x);
            patch.bottom = patch.bottom.max(y);
            patch.top = patch.top.min(y);
            for (other_x, other_y) in around(x, y, width, height, corners) {
                let other = other_y * width + other_x;
                if !taken[other] && wanted(other) {
                    taken[other] = true;
                    patch.pixels.push(other);
                }
            }
        }
        patch
    }

    fn wide(&self) -> usize {
        self.right - self.left + 1
    }

    fn high(&self) -> usize {
        self.bottom - self.top + 1
    }

    /// Where it is in the picture, with the line round it.
    #[allow(clippy::cast_precision_loss)]
    fn area(&self, width: usize, height: usize) -> Area {
        let share = |at: usize, of: usize| at as f64 / of as f64;
        Area {
            left: share(self.left.saturating_sub(2), width),
            top: share(self.top.saturating_sub(2), height),
            right: share((self.right + 3).min(width), width),
            bottom: share((self.bottom + 3).min(height), height),
        }
    }

    /// How many pixels a balloon this patch of white is, or `None`.
    fn is_a_balloon(&self, picture: Grey) -> Option<usize> {
        let (wide, high) = (self.wide(), self.high());
        let (all, long) = (
            picture.width * picture.height,
            picture.width.max(picture.height),
        );
        if wide < part(LEAST.0, long) || high < part(LEAST.1, long) {
            return None;
        }
        if self.pixels.len() < part(SHARE.0 * 0.6, all) || wide * high > part(SHARE.1 * 1.6, all) {
            return None;
        }
        let inside = self.filled(picture.width);
        let size: usize = inside.iter().filter(|at| **at != OUT).count();
        if size < part(SHARE.0, all) || size > part(SHARE.1, all) || size < part(FULL, wide * high)
        {
            return None;
        }
        let edges = Edges::of(&inside, wide, high);
        if size < part(BULGES, edges.hull()) || !self.is_dark_round(picture, &edges) {
            return None;
        }
        is_written(&inside, wide, high, size, |x, y| {
            picture.luma[(self.top + y) * picture.width + self.left + x]
        })
        .then_some(size)
    }

    /// Its box, pixel by pixel: what is white, what is out of it, and what is
    /// not white and has white all round it.
    fn filled(&self, width: usize) -> Vec<u8> {
        let (wide, high) = (self.wide(), self.high());
        let mut inside = vec![MARK; wide * high];
        for at in &self.pixels {
            inside[(at / width - self.top) * wide + at % width - self.left] = PAPER;
        }
        let mut seen: Vec<bool> = inside.iter().map(|at| *at == PAPER).collect();
        for y in 0..high {
            for x in 0..wide {
                let border = x == 0 || y == 0 || x + 1 == wide || y + 1 == high;
                let at = y * wide + x;
                if border && !seen[at] {
                    let out = Patch::grown(at, wide, high, true, &mut seen, |other| {
                        inside[other] == MARK
                    });
                    for pixel in out.pixels {
                        inside[pixel] = OUT;
                    }
                }
            }
        }
        inside
    }

    /// Whether a line, or a dark picture, goes round it: how dark it gets a few
    /// pixels out from its edge, all round.
    fn is_dark_round(&self, picture: Grey, edges: &Edges) -> bool {
        let darkest = |out: &mut dyn Iterator<Item = (usize, usize)>| {
            out.map(|(x, y)| usize::from(picture.luma[y * picture.width + x]))
                .min()
        };
        let mut found: Vec<usize> = Vec::new();
        for (y, ends) in edges.rows.iter().enumerate() {
            let Some((first, last)) = *ends else { continue };
            let (y, first, last) = (self.top + y, self.left + first, self.left + last);
            found.extend(darkest(
                &mut (first.saturating_sub(ROUND)..first).map(|x| (x, y)),
            ));
            found.extend(darkest(
                &mut (last + 1..(last + 1 + ROUND).min(picture.width)).map(|x| (x, y)),
            ));
        }
        for (x, ends) in edges.columns.iter().enumerate() {
            let Some((first, last)) = *ends else { continue };
            let (x, first, last) = (self.left + x, self.top + first, self.top + last);
            found.extend(darkest(
                &mut (first.saturating_sub(ROUND)..first).map(|y| (x, y)),
            ));
            found.extend(darkest(
                &mut (last + 1..(last + 1 + ROUND).min(picture.height)).map(|y| (x, y)),
            ));
        }
        // One that the picture's edge cuts off has less to go by, and one in a
        // corner still has half.
        let all = 2 * (edges.rows.len() + edges.columns.len());
        2 * found.len() >= all && found.iter().sum::<usize>() <= DARK_ROUND * found.len()
    }
}

/// What a pixel of a patch's box is.
const PAPER: u8 = 0;
const MARK: u8 = 1;
const OUT: u8 = 2;

/// A share of a count of pixels.
#[allow(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss
)]
fn part(share: f64, of: usize) -> usize {
    (share * of as f64).round() as usize
}

/// The four pixels beside one, or the eight round it.
fn around(
    x: usize,
    y: usize,
    width: usize,
    height: usize,
    corners: bool,
) -> impl Iterator<Item = (usize, usize)> {
    const STEPS: [(isize, isize); 8] = [
        (-1, 0),
        (1, 0),
        (0, -1),
        (0, 1),
        (-1, -1),
        (1, -1),
        (-1, 1),
        (1, 1),
    ];
    STEPS
        .into_iter()
        .take(if corners { 8 } else { 4 })
        .filter_map(move |(by_x, by_y)| {
            let (x, y) = (x.checked_add_signed(by_x)?, y.checked_add_signed(by_y)?);
            (x < width && y < height).then_some((x, y))
        })
}

/// Where a patch begins and ends in every row and every column of its box.
struct Edges {
    rows: Vec<Option<(usize, usize)>>,
    columns: Vec<Option<(usize, usize)>>,
}

impl Edges {
    fn of(inside: &[u8], wide: usize, high: usize) -> Edges {
        let mut rows = vec![None; high];
        let mut columns = vec![None; wide];
        let grow = |ends: &mut Option<(usize, usize)>, at: usize| {
            let (first, last) = ends.unwrap_or((at, at));
            *ends = Some((first.min(at), last.max(at)));
        };
        for (at, what) in inside.iter().enumerate() {
            if *what != OUT {
                grow(&mut rows[at / wide], at % wide);
                grow(&mut columns[at % wide], at / wide);
            }
        }
        Edges { rows, columns }
    }

    /// How many pixels the smallest bulging shape round it has.
    fn hull(&self) -> usize {
        // Pixels have corners: the four of the first and the last of a row.
        #[allow(clippy::cast_possible_wrap)]
        let mut points: Vec<(i64, i64)> = (self.rows.iter().enumerate())
            .filter_map(|(y, ends)| Some((y as i64, (*ends)?)))
            .flat_map(|(y, (first, last))| {
                let (first, last) = (first as i64, last as i64 + 1);
                [(first, y), (last, y), (first, y + 1), (last, y + 1)]
            })
            .collect();
        points.sort_unstable();
        points.dedup();
        let turns = |a: (i64, i64), b: (i64, i64), c: (i64, i64)| {
            (b.0 - a.0) * (c.1 - a.1) - (b.1 - a.1) * (c.0 - a.0)
        };
        let half = |points: &mut dyn Iterator<Item = (i64, i64)>| {
            let mut line: Vec<(i64, i64)> = Vec::new();
            for point in points {
                while let [.., a, b] = line[..]
                    && turns(a, b, point) <= 0
                {
                    line.pop();
                }
                line.push(point);
            }
            line.pop();
            line
        };
        let mut ring = half(&mut points.iter().copied());
        ring.extend(half(&mut points.iter().rev().copied()));
        let twice: i64 = (0..ring.len())
            .map(|k| {
                let (a, b) = (ring[k], ring[(k + 1) % ring.len()]);
                a.0 * b.1 - b.0 * a.1
            })
            .sum();
        usize::try_from(twice.abs() / 2).unwrap_or(usize::MAX)
    }
}

/// Whether what is in it is writing: dark at its darkest, and in lines. One is
/// enough in a balloon that is wide, and one that is not has two.
fn is_written(
    inside: &[u8],
    wide: usize,
    high: usize,
    size: usize,
    luma: impl Fn(usize, usize) -> u8,
) -> bool {
    let ink = |y: usize| {
        inside[y * wide..(y + 1) * wide]
            .iter()
            .map(|at| *at == MARK)
    };
    let much: Vec<usize> = (0..high).map(|y| ink(y).filter(|at| *at).count()).collect();
    if !(part(WRITTEN.0, size)..=part(WRITTEN.1, size)).contains(&much.iter().sum()) {
        return false;
    }
    // A tail of a letter or two between two lines does not join them.
    let least = (wide / 20).max(2);
    let mut lines = 0;
    let mut y = 0;
    while y < high {
        let top = y;
        while y < high && much[y] >= least {
            y += 1;
        }
        let line = top..y;
        y += 1;
        if line.len() < 3 {
            continue;
        }
        if line.len() > part(LINE, high) {
            return false;
        }
        let mut has = vec![false; wide];
        let mut darkest = u8::MAX;
        for row in line.clone() {
            for (x, _) in ink(row).enumerate().filter(|(_, at)| *at) {
                has[x] = true;
                darkest = darkest.min(luma(x, row));
            }
        }
        let first = has.iter().position(|at| *at).unwrap_or(0);
        let long = has.iter().rposition(|at| *at).unwrap_or(0) + 1 - first;
        let covered = has.iter().filter(|at| **at).count();
        let is_line = darkest <= INK
            && 10 * long >= 19 * line.len()
            && 100 * long >= 28 * wide
            && 100 * covered >= 74 * long;
        lines += usize::from(is_line);
    }
    lines >= if 10 * wide >= 11 * high { 1 } else { 2 }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lettering::made::Page;

    /// An oval with a dark line round it.
    fn oval(page: &mut Page, (x, y): (usize, usize), (wide, high): (usize, usize), inside: u8) {
        let (rx, ry) = (wide as f64 / 2.0, high as f64 / 2.0);
        for row in 0..high {
            for column in 0..wide {
                let far = |by: f64| {
                    let (dx, dy) = (column as f64 - rx + 0.5, row as f64 - ry + 0.5);
                    (dx / (rx - by)).powi(2) + (dy / (ry - by)).powi(2)
                };
                if far(0.0) <= 1.0 {
                    let level = if far(3.0) <= 1.0 { inside } else { 20 };
                    page.luma[(y + row) * page.width + x + column] = level;
                }
            }
        }
    }

    /// Each edge is where it was drawn, give or take the line round it.
    fn is_at(found: &Area, (x, y): (usize, usize), (wide, high): (usize, usize), page: &Page) {
        let of = |at: usize, all: usize| at as f64 / all as f64;
        for (found, drawn) in [
            (found.left, of(x, page.width)),
            (found.top, of(y, page.height)),
            (found.right, of(x + wide, page.width)),
            (found.bottom, of(y + high, page.height)),
        ] {
            assert!((found - drawn).abs() < 0.012, "{found} {drawn}");
        }
    }

    /// Two people talk, on a picture and on the white of a page.
    #[test]
    fn a_balloon_is_found_where_it_is() {
        for ground in [90, 255] {
            let mut page = Page::new(720, 405, ground);
            oval(&mut page, (60, 40), (230, 120), 250);
            page.write("LANTERNS", (103, 70), 3, 20);
            page.write("ROCKET", (120, 105), 3, 20);
            oval(&mut page, (420, 250), (170, 90), 250);
            page.write("ACORNS", (452, 284), 3, 20);
            let found = balloons(page.grey());
            assert_eq!(found.len(), 2, "on {ground}: {found:?}");
            // The largest first.
            is_at(&found[0], (60, 40), (230, 120), &page);
            is_at(&found[1], (420, 250), (170, 90), &page);
        }
    }

    /// Narration is in a box, and one at the picture's edge has no line there.
    #[test]
    fn a_box_of_narration_and_one_that_is_cut_off_are_found() {
        let mut page = Page::new(720, 405, 70);
        page.fill((40, 300), (280, 70), 10);
        page.fill((43, 303), (274, 64), 250);
        page.write("DAKAR CENTRE", (60, 325), 3, 20);
        oval(&mut page, (480, 0), (200, 100), 250);
        page.fill((480, 0), (200, 12), 250);
        page.write("LOCKED", (525, 45), 3, 20);
        let found = balloons(page.grey());
        assert_eq!(found.len(), 2, "{found:?}");
        assert!(found.iter().any(|area| area.top < 0.01));
    }

    /// What is white and is not a balloon: an empty one, a face, a window with a
    /// frame, a page with a caption on it, and a drawing in a thought.
    #[test]
    fn what_is_only_white_is_not_a_balloon() {
        let mut empty = Page::new(720, 405, 90);
        oval(&mut empty, (60, 40), (230, 120), 250);

        let mut face = Page::new(720, 405, 90);
        oval(&mut face, (260, 60), (190, 230), 245);
        for eye in [305, 375] {
            face.fill((eye, 150), (32, 14), 20);
        }
        face.fill((340, 230), (30, 5), 60);

        let mut window = Page::new(720, 405, 90);
        window.fill((200, 80), (220, 200), 20);
        for (x, y) in [(206, 86), (312, 86), (206, 182), (312, 182)] {
            window.fill((x, y), (102, 92), 250);
        }

        let mut page = Page::new(720, 405, 255);
        page.write("DOOR LOCKED", (200, 180), 4, 20);

        let mut drawing = Page::new(720, 405, 90);
        oval(&mut drawing, (200, 60), (300, 220), 250);
        drawing.fill((290, 110), (120, 120), 40);

        for (what, page) in [
            ("empty", empty),
            ("a face", face),
            ("a window", window),
            ("a page", page),
            ("a drawing", drawing),
        ] {
            let found = balloons(page.grey());
            assert!(found.is_empty(), "{what}: {found:?}");
        }
    }

    #[test]
    fn a_picture_that_is_not_one_has_none() {
        let luma = [250; 12];
        for (width, height) in [(0, 0), (0, 12), (4, 4), (12, 2)] {
            let grey = Grey {
                width,
                height,
                luma: &luma,
            };
            assert_eq!(balloons(grey), []);
        }
    }
}
