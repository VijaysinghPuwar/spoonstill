//! A scene's captions as a small video of their own (D-250).
//!
//! Captions are pictures that each stay up until the next one: one for a cue,
//! or several for every word in a look timed by the word. FFmpeg was given
//! them as raw pixels, with the moment of each spelled out in the command — an
//! input and a filter for every cue, or one sum with a term for every picture.
//! It refuses a sum of a hundred terms, so nine seconds of narration in
//! `reveal` could be a scene no computer could render. Here the moments are in
//! the file with the pictures, and the command is the same whatever a scene
//! says and however long it takes to say it.
//!
//! The format is QuickTime Animation, 32 bits a pixel, in a `.mov`. It is
//! lossless and see-through, a picture in it is only what changed since the
//! one before, it can count time in the film's own frames, and every FFmpeg
//! reads it. It is also plain enough to write in a page.

use std::fs::File;
use std::io::{self, BufWriter, Seek, SeekFrom, Write};
use std::path::Path;

/// Red, green, blue, and how solid.
type Pixel = [u8; 4];

/// The most pixels one code may copy, repeat or step over.
const COPIED: usize = 127;
const REPEATED: usize = 128;
const SKIPPED: usize = 254;

/// The end of a row.
const END: u8 = 0xFF;

/// Where the pictures begin, after the name of the format and the header of
/// the part that holds them, and where in that header its length is.
const PICTURES_AT: u32 = 36;
const LENGTH_AT: u64 = 28;

/// Pictures of one size, written in the order they are shown.
pub(crate) struct Strip {
    file: BufWriter<File>,
    width: usize,
    height: usize,
    fps: u32,
    /// The picture that is up, which the next is written against.
    up: Vec<u8>,
    /// The frame each picture is up from, and its length in the file.
    pictures: Vec<(u64, u32)>,
    /// One picture as it is written, kept for its memory.
    coded: Vec<u8>,
}

impl Strip {
    pub(crate) fn create(
        path: &Path,
        (width, height): (usize, usize),
        fps: u32,
    ) -> io::Result<Strip> {
        let mut file = BufWriter::new(File::create(path)?);
        let quicktime = u32::from_be_bytes(*b"qt  ");
        file.write_all(&atom(b"ftyp", &[words([quicktime, 0x200, quicktime])]))?;
        // A length of 1 says the real one follows in eight bytes, which are
        // filled in at the end.
        file.write_all(&words([1, u32::from_be_bytes(*b"mdat"), 0, 0]))?;
        Ok(Strip {
            file,
            width,
            height,
            fps,
            up: vec![0; width * height * 4],
            pictures: Vec::new(),
            coded: Vec::new(),
        })
    }

    /// Put `picture` — `width` by `height` pixels of RGBA — up from frame
    /// `from`. The first goes up at frame 0 and every later one after the one
    /// before it. One that is no different from what is up changes nothing.
    pub(crate) fn show(&mut self, from: u64, picture: &[u8]) -> io::Result<()> {
        let row = self.width * 4;
        let first = self.pictures.is_empty();
        let mut rows = picture.chunks_exact(row).zip(self.up.chunks_exact(row));
        let differ = |(now, was): (&[u8], &[u8])| now != was;
        let (top, bottom) = if first {
            (0, self.height)
        } else {
            let Some(top) = rows.clone().position(differ) else {
                return Ok(());
            };
            let last = rows.rposition(differ).unwrap_or(top);
            (top, last + 1)
        };

        // Its own length, that only some rows follow, and which.
        self.coded.clear();
        self.coded.extend([0; 4]);
        for value in [8, top, 0, bottom - top, 0] {
            self.coded.extend(short(value));
        }
        for (now, was) in picture
            .chunks_exact(row)
            .zip(self.up.chunks_exact(row))
            .skip(top)
            .take(bottom - top)
        {
            let was = (!first).then_some(was.as_chunks::<4>().0);
            code_row(&mut self.coded, was, now.as_chunks::<4>().0);
        }
        let length = whole(self.coded.len());
        self.coded[..4].copy_from_slice(&length.to_be_bytes());
        self.file.write_all(&self.coded)?;
        self.pictures.push((from, length));
        let changed = top * row..bottom * row;
        self.up[changed.clone()].copy_from_slice(&picture[changed]);
        Ok(())
    }

    /// Write down where every picture is and when it is up.
    pub(crate) fn finish(mut self) -> io::Result<()> {
        let index = self.index();
        self.file.write_all(&index)?;
        let pictures: u64 = self.pictures.iter().map(|(_, own)| u64::from(*own)).sum();
        self.file.seek(SeekFrom::Start(LENGTH_AT))?;
        self.file.write_all(&(16 + pictures).to_be_bytes())?;
        self.file.flush()
    }

    fn index(&self) -> Vec<u8> {
        let count = whole(self.pictures.len());
        // Each is up until the next, and the last for one frame, which is as
        // long as it is written to be: `overlay` holds what it was last given.
        let mut lasts: Vec<u32> = self
            .pictures
            .windows(2)
            .map(|pair| u32::try_from(pair[1].0 - pair[0].0).unwrap_or(u32::MAX))
            .collect();
        lasts.push(1);
        let length = lasts
            .iter()
            .fold(0_u32, |sum, own| sum.saturating_add(*own));
        let times: Vec<&[u32]> = lasts.chunk_by(|one, next| one == next).collect();
        let upright = [0x1_0000, 0, 0, 0, 0x1_0000, 0, 0, 0, 0x4000_0000];
        let (width, height) = (whole(self.width), whole(self.height));

        let sample = atom(
            b"rle ",
            &[
                words([0, 1, 0, 0, 0, 0, width << 16 | height]),
                words([0x48_0000, 0x48_0000, 0]),
                short(1).to_vec(),
                vec![0; 32],
                [short(32), [0xFF; 2]].concat(),
            ],
        );
        let table = atom(
            b"stbl",
            &[
                atom(b"stsd", &[words([0, 1]), sample]),
                atom(
                    b"stts",
                    &[
                        words([0, whole(times.len())]),
                        words(times.iter().flat_map(|run| [whole(run.len()), run[0]])),
                    ],
                ),
                atom(b"stss", &[words([0, 1, 1])]),
                atom(b"stsc", &[words([0, 1, 1, count, 1])]),
                atom(
                    b"stsz",
                    &[
                        words([0, 0, count]),
                        words(self.pictures.iter().map(|(_, own)| *own)),
                    ],
                ),
                atom(b"co64", &[words([0, 1, 0, PICTURES_AT])]),
            ],
        );
        let here = atom(b"url ", &[words([1])]);
        let video = atom(
            b"minf",
            &[
                atom(b"vmhd", &[words([1, 0, 0])]),
                atom(b"dinf", &[atom(b"dref", &[words([0, 1]), here])]),
                table,
            ],
        );
        let kind = [*b"mhlr", *b"vide"].map(u32::from_be_bytes);
        let media = atom(
            b"mdia",
            &[
                atom(b"mdhd", &[words([0, 0, 0, self.fps, length, 0])]),
                atom(b"hdlr", &[words([0, kind[0], kind[1], 0, 0, 0]), vec![0]]),
                video,
            ],
        );
        let track = atom(
            b"trak",
            &[
                atom(
                    b"tkhd",
                    &[
                        words([3, 0, 0, 1, 0, length, 0, 0, 0, 0]),
                        words(upright),
                        words([width << 16, height << 16]),
                    ],
                ),
                media,
            ],
        );
        let movie = atom(
            b"mvhd",
            &[
                words([0, 0, 0, self.fps, length, 0x1_0000, 0x100_0000, 0, 0]),
                words(upright),
                words([0, 0, 0, 0, 0, 0, 2]),
            ],
        );
        atom(b"moov", &[movie, track])
    }
}

/// One row: how far to step before anything changes, then pixels to copy, a
/// pixel to repeat, or further to step, until the end of it.
///
/// `was` is the row it replaces, where there is one.
fn code_row(coded: &mut Vec<u8>, was: Option<&[Pixel]>, now: &[Pixel]) {
    let kept = |at: usize| was.is_some_and(|was| was[at] == now[at]);
    let kept_from = |at: usize| (at..now.len()).take_while(|&at| kept(at)).count();
    let alike_from = |at: usize| {
        let same = |pixel: &&Pixel| **pixel == now[at];
        now[at..].iter().take(REPEATED).take_while(same).count()
    };
    let solid_first = |[r, g, b, a]: Pixel| [a, r, g, b];

    let mut at = kept_from(0);
    if at == now.len() {
        step(coded, 0);
        coded.push(END);
        return;
    }
    step(coded, at);
    while at < now.len() {
        let (kept_on, alike) = (kept_from(at), alike_from(at));
        if kept_on == now.len() - at {
            break;
        }
        if kept_on > 0 && kept_on >= alike {
            coded.push(0);
            step(coded, kept_on);
            at += kept_on;
        } else if alike > 1 {
            // Minus two to minus a hundred and twenty-eight.
            coded.push(low_byte(256 - alike));
            coded.extend(solid_first(now[at]));
            at += alike;
        } else {
            let own = |next: &usize| {
                !kept(*next) && now.get(next + 1).is_none_or(|after| *after != now[*next])
            };
            let more = (at + 1..now.len()).take(COPIED - 1).take_while(own);
            let copied = 1 + more.count();
            coded.push(low_byte(copied));
            coded.extend(now[at..at + copied].iter().copied().flat_map(solid_first));
            at += copied;
        }
    }
    coded.push(END);
}

/// Step over `pixels`: one more than the number, and a zero between two steps.
fn step(coded: &mut Vec<u8>, mut pixels: usize) {
    while pixels > SKIPPED {
        coded.extend([low_byte(SKIPPED + 1), 0]);
        pixels -= SKIPPED;
    }
    coded.push(low_byte(pixels + 1));
}

/// A part of the file: its length, its name, and what is in it.
fn atom(name: &[u8; 4], parts: &[Vec<u8>]) -> Vec<u8> {
    let length = 8 + parts.iter().map(Vec::len).sum::<usize>();
    let mut own = Vec::with_capacity(length);
    own.extend(whole(length).to_be_bytes());
    own.extend(name);
    own.extend(parts.iter().flatten());
    own
}

fn words(values: impl IntoIterator<Item = u32>) -> Vec<u8> {
    values.into_iter().flat_map(u32::to_be_bytes).collect()
}

/// A size or a count as the file writes it. Nothing here comes near the most
/// it can say: a picture is at most a frame, which is at most 4K, and a scene
/// at most an hour.
fn whole(value: usize) -> u32 {
    u32::try_from(value).unwrap_or(u32::MAX)
}

fn short(value: usize) -> [u8; 2] {
    u16::try_from(value).unwrap_or(u16::MAX).to_be_bytes()
}

fn low_byte(value: usize) -> u8 {
    value.to_le_bytes()[0]
}

/// Every picture of a strip as FFmpeg reads it back, and the frame it is up
/// from.
#[cfg(test)]
pub(crate) fn read_back(path: &Path, (width, height): (usize, usize)) -> Vec<(u64, Vec<u8>)> {
    use crate::command::{FfmpegCommand, Finished};
    use crate::tools::Tools;

    let run = |command: &FfmpegCommand| {
        let done = command.spawn().and_then(crate::FfmpegChild::wait);
        let done = done.and_then(Finished::ok).expect("it runs");
        assert_eq!(done.stderr, "", "without a word of complaint");
        done.stdout
    };
    let tools = Tools::from_env();
    let raw = path.with_extension("rgba");
    let mut pictures = FfmpegCommand::new(tools.ffmpeg());
    pictures
        .args(["-hide_banner", "-v", "warning", "-y", "-f", "mov"])
        .input(path)
        .args(["-fps_mode", "passthrough", "-pix_fmt", "rgba"])
        // Raw pictures cannot hold the file's own notes, and since 9.1 FFmpeg
        // says so for each it drops unless it was asked for none.
        .args(["-map_metadata", "-1", "-f", "rawvideo"])
        .arg(&raw);
    run(&pictures);
    let mut times = FfmpegCommand::new(tools.ffprobe());
    times
        .args(["-v", "warning", "-show_entries", "packet=pts"])
        .args(["-of", "csv=p=0"])
        .arg(path);
    let times = String::from_utf8(run(&times)).expect("text");
    let times = times.lines().map(|line| {
        let own = line.trim_matches(',').parse();
        own.expect("a whole number of frames")
    });
    let bytes = std::fs::read(&raw).expect("the pictures");
    let _ = std::fs::remove_file(&raw);
    let size = width * height * 4;
    assert_eq!(bytes.len(), times.clone().count() * size);
    times.zip(bytes.chunks(size).map(<[u8]>::to_vec)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const WIDE: usize = 700;
    const HIGH: usize = 24;

    /// Every way a row can differ from the one before it: nothing in it, noise
    /// from end to end, runs and steps longer than one code can say, a pixel
    /// on its own at either end, and a row that is a copy.
    fn pictures() -> Vec<Vec<u8>> {
        let mut state = 0x2545_F491_4F6C_DD1D_u64;
        let mut any = move |below: usize| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            usize::try_from(state >> 33).expect("31 bits") % below
        };
        let mut picture = vec![0_u8; WIDE * HIGH * 4];
        let mut all = vec![picture.clone()];
        for turn in 0..60 {
            for change in 0..1 + any(9) {
                let y = any(HIGH);
                let from = [0, any(WIDE), WIDE - 1][any(3)];
                let most = WIDE - from;
                let length = [1, 2, 127, 128, 129, 254, 255, 509, most][any(9)].min(most);
                let colour = [any(256), any(256), any(256), any(256)].map(|v| v as u8);
                let row = &mut picture[(y * WIDE + from) * 4..][..length * 4];
                for pixel in row.chunks_exact_mut(4) {
                    if (turn + change) % 2 == 0 {
                        pixel.copy_from_slice(&colour);
                    } else {
                        pixel.fill_with(|| any(256) as u8);
                    }
                }
            }
            all.push(picture.clone());
        }
        all
    }

    /// D-250. What is written is what FFmpeg reads: every picture to the bit,
    /// its alpha with it, at the frame it was put up on — and a picture put up
    /// twice is one that stays up.
    #[test]
    fn every_picture_comes_back_as_it_was_on_the_frame_it_was_put_up() {
        let dir = std::env::temp_dir().join(format!("spoonstill-strip-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("a folder of its own");
        let path = dir.join("captions.mov");
        let mut strip = Strip::create(&path, (WIDE, HIGH), 30).expect("a file");
        let mut up: Vec<(u64, Vec<u8>)> = Vec::new();
        for (index, picture) in pictures().into_iter().enumerate() {
            // Steps of one, two and three frames, and one of forty.
            let from = up.last().map_or(0, |(last, _)| {
                last + if index == 30 {
                    40
                } else {
                    1 + index as u64 % 3
                }
            });
            strip.show(from, &picture).expect("written");
            strip.show(from + 1, &picture).expect("nothing to write");
            up.push((from, picture));
        }
        strip.finish().expect("finished");

        let back = read_back(&path, (WIDE, HIGH));
        let frames = |all: &[(u64, Vec<u8>)]| all.iter().map(|(from, _)| *from).collect::<Vec<_>>();
        assert_eq!(frames(&back), frames(&up));
        for (index, (own, wanted)) in back.iter().zip(&up).enumerate() {
            assert!(own == wanted, "picture {index} came back changed");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// D-250. A picture costs what it changes: the word that moves on, not the
    /// line it is in.
    #[test]
    fn a_picture_costs_what_it_changes() {
        let path =
            std::env::temp_dir().join(format!("spoonstill-strip-{}.mov", std::process::id()));
        let mut strip = Strip::create(&path, (WIDE, HIGH), 30).expect("a file");
        let mut picture = vec![200_u8; WIDE * HIGH * 4];
        strip.show(0, &picture).expect("written");
        for pixel in 300..310 {
            picture[(5 * WIDE + pixel) * 4] = pixel as u8;
        }
        strip.show(1, &picture).expect("written");
        let sizes: Vec<u32> = strip.pictures.iter().map(|(_, own)| *own).collect();
        strip.finish().expect("finished");
        let raw = (WIDE * HIGH * 4) as u32;
        assert!(
            sizes[0] * 50 < raw,
            "one colour all over: {sizes:?} of {raw}"
        );
        assert!(sizes[1] < 70, "ten pixels of one row: {sizes:?}");
        let _ = std::fs::remove_file(&path);
    }
}
