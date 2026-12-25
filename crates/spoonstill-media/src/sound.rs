//! The film's sound, encoded as one track (D-251).
//!
//! Sound is stored in packets of 1024 samples and a scene is a whole number
//! of *frames*, 1600 samples each at 30 fps, so a scene encoded on its own
//! never fills its last packet; and every encode starts with a packet of
//! silence. Scenes joined packet by packet therefore carry up to two packets
//! each that are not in the film. The file says how long each packet really
//! is, and a player that reads that keeps time. One that plays packets end to
//! end does not: measured on sixty made-up scenes, Chrome was 1.70 s behind
//! the picture by the last of them, showing the wrong scene, and so was the
//! sound FFmpeg itself extracts to a WAV.
//!
//! So the join leaves the scenes' own sound behind and takes this instead:
//! every narration on the film's own sample grid, encoded once, every packet
//! full.
//!
//! One encoder would take most of a minute over a long film, so the track is
//! made in pieces side by side. Two pieces meet in the quietest moment near
//! their boundary, each begins a little early and ends a little late so that
//! its encoder has heard what came before, and where they meet depends on the
//! sound alone: the file is the same however many are made at once.

use std::collections::BTreeMap;
use std::io::{BufReader, Read, Seek, SeekFrom, Write};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc;
use std::time::Duration;

use spoonstill_core::diagnostics::{Diagnostics, Event};
use spoonstill_core::{SAMPLE_RATE, samples_for_frames};

use crate::atomic::{Partial, ensure_parent};
use crate::audio;
use crate::command::FfmpegCommand;
use crate::error::MediaError;
use crate::profile::{AUDIO_BITRATE, AUDIO_CODEC, CHANNELS};
use crate::scene::Cancel;
use crate::tools::Tools;

/// The samples in one AAC packet.
pub const PACKET: u64 = 1024;

/// The packets in one piece: 44 seconds of film.
const PIECE: u64 = 2048;

/// How far either side of a boundary the quietest moment is looked for, in
/// packets. Six seconds in all, which holds a breath in any narration.
const REACH: u64 = 140;

/// The packets a piece is encoded early, and thrown away. An encoder decides
/// by what it has already heard; with none, the seam loses 44 dB, and past
/// sixteen nothing more is gained.
const RUN_IN: u64 = 16;

/// The packets a piece is encoded late, and thrown away.
const RUN_OUT: u64 = 4;

/// Bytes in one sample of every channel: 16-bit, as `audio` writes them.
const SAMPLE_BYTES: u64 = 2 * CHANNELS as u64;

/// Bytes in a packet's header.
const HEADER: usize = 7;

/// Ceiling for one piece. It takes under a second.
const PIECE_TIMEOUT: Duration = Duration::from_secs(300);

/// One scene's share of the film's sound.
#[derive(Debug, Clone)]
pub struct Part {
    /// Its normalized narration.
    pub narration: PathBuf,
    /// How many frames the scene is on screen. A narration shorter than that
    /// is followed by silence, as in the scene itself (D-022).
    pub frames: u32,
}

/// A film's whole sound, encoded.
#[derive(Debug, Clone)]
pub struct Sound {
    /// The track, as AAC packets with a header each.
    pub path: PathBuf,
    /// How many there are.
    pub packets: u64,
    /// Whether it was there already.
    pub reused: bool,
}

/// Encode the sound of a film into `dest`, or use the track already there.
///
/// `dest` is named after its contents by the caller, so a file by that name
/// with the right number of packets in it is that film's sound.
///
/// # Errors
///
/// [`MediaError::UnusableInput`] for a narration that is not what `audio`
/// writes, [`MediaError::Cancelled`] when the run is stopped, and whatever the
/// process boundary or the disk reports.
pub fn track(
    tools: &Tools,
    parts: &[Part],
    fps: u32,
    dest: &Path,
    cancel: &Cancel,
    log: &dyn Diagnostics,
) -> Result<Sound, MediaError> {
    let film = Film::new(parts, fps);
    let packets = film.packets();
    if packets_in(dest).is_some_and(|there| there == packets) {
        return Ok(Sound {
            path: dest.to_path_buf(),
            packets,
            reused: true,
        });
    }

    ensure_parent(dest)?;
    let temporary = Partial::beside(dest);
    film.encode(tools, PIECE, temporary.path(), cancel)?;
    if packets_in(temporary.path()) != Some(packets) {
        return Err(MediaError::UnusableInput {
            path: dest.to_path_buf(),
            detail: format!("the film's sound did not come out as {packets} packets"),
        });
    }
    temporary.move_into_place(dest)?;
    log.record(
        &Event::info("sound", "the film's sound encoded")
            .with("path", dest.display().to_string())
            .with("scenes", parts.len().to_string())
            .with("packets", packets.to_string()),
    );
    Ok(Sound {
        path: dest.to_path_buf(),
        packets,
        reused: false,
    })
}

/// Every narration, on the film's own sample grid.
struct Film<'a> {
    parts: &'a [Part],
    /// Where each scene starts, in samples, and then where the film ends.
    /// From the frames so far rather than scene by scene, so that a frame
    /// rate 48 kHz does not divide by cannot add its rounding up.
    starts: Vec<u64>,
}

impl<'a> Film<'a> {
    fn new(parts: &'a [Part], fps: u32) -> Self {
        let mut frames = 0u32;
        let mut starts = vec![0];
        for part in parts {
            frames = frames.saturating_add(part.frames);
            starts.push(samples_for_frames(frames, fps));
        }
        Self { parts, starts }
    }

    fn samples(&self) -> u64 {
        self.starts[self.parts.len()]
    }

    /// The packets that hold it: one of silence, which every encode begins
    /// with, and then enough for every sample.
    fn packets(&self) -> u64 {
        self.samples().div_ceil(PACKET) + 1
    }

    /// Hand over the samples in `range`, in order, a block at a time.
    fn read(
        &self,
        range: Range<u64>,
        each: &mut dyn FnMut(&[u8]) -> bool,
    ) -> Result<(), MediaError> {
        let mut block = vec![0u8; 64 * 1024];
        let first = self.starts.partition_point(|start| *start <= range.start) - 1;
        for (part, bounds) in self.parts.iter().zip(self.starts.windows(2)).skip(first) {
            if bounds[0] >= range.end {
                break;
            }
            let from = range.start.max(bounds[0]) - bounds[0];
            let mut left = (range.end.min(bounds[1]) - bounds[0] - from) * SAMPLE_BYTES;
            let (mut file, held) = narration(&part.narration)?;
            let unreadable = |source| MediaError::Io {
                doing: "reading a narration into the film's sound",
                path: part.narration.clone(),
                source,
            };
            let mut there = held.saturating_sub(from) * SAMPLE_BYTES;
            if there > 0 {
                #[allow(clippy::cast_possible_wrap)]
                file.seek(SeekFrom::Current((from * SAMPLE_BYTES) as i64))
                    .map_err(unreadable)?;
            }
            while left > 0 {
                #[allow(clippy::cast_possible_truncation)]
                let size = left.min(block.len() as u64) as usize;
                #[allow(clippy::cast_possible_truncation)]
                let spoken = there.min(size as u64) as usize;
                file.read_exact(&mut block[..spoken]).map_err(unreadable)?;
                block[spoken..size].fill(0);
                if !each(&block[..size]) {
                    return Ok(());
                }
                there -= spoken as u64;
                left -= size as u64;
            }
        }
        Ok(())
    }

    /// Where the pieces begin, in packets, and then where the last one ends.
    fn seams(&self, piece: u64) -> Result<Vec<u64>, MediaError> {
        let packets = self.packets();
        let mut seams = vec![0];
        let mut near = piece;
        // A last piece shorter than half of one joins the one before it.
        while near + piece / 2 < packets {
            seams.push(self.quietest(near, REACH.min(piece / 4))?);
            near += piece;
        }
        seams.push(packets);
        Ok(seams)
    }

    /// The packet nearest `near` whose start falls in the quietest moment.
    ///
    /// The 1024 samples before a packet's own are drawn by it and by the one
    /// before it together. Where those two come from different encoders the
    /// sum is a little less exact, which in a pause nobody can hear.
    fn quietest(&self, near: u64, reach: u64) -> Result<u64, MediaError> {
        let from = near - reach;
        let mut loudness = vec![0u64; usize::try_from(2 * reach).unwrap_or(0)];
        let mut at = 0u64;
        self.read(
            (from * PACKET)..((near + reach) * PACKET).min(self.samples()),
            &mut |block| {
                for sample in block.chunks_exact(2) {
                    let span = at / (PACKET * u64::from(CHANNELS));
                    let level = i64::from(i16::from_le_bytes([sample[0], sample[1]]));
                    if let Some(sum) = usize::try_from(span)
                        .ok()
                        .and_then(|span| loudness.get_mut(span))
                    {
                        *sum += level.unsigned_abs().pow(2);
                    }
                    at += 1;
                }
                true
            },
        )?;
        let quietest = (0u64..)
            .zip(&loudness)
            .min_by_key(|(span, sum)| (**sum, span.abs_diff(reach)))
            .map_or(reach, |(span, _)| span);
        Ok(from + quietest + 1)
    }

    /// Encode the whole film into `path`, several pieces at once.
    fn encode(
        &self,
        tools: &Tools,
        piece: u64,
        path: &Path,
        cancel: &Cancel,
    ) -> Result<(), MediaError> {
        let seams = self.seams(piece)?;
        let pieces = seams.len() as u64 - 1;
        let workers = std::thread::available_parallelism()
            .map_or(1, |n| n.get() as u64)
            .min(pieces);
        let written = |source| MediaError::Io {
            doing: "writing the film's sound",
            path: path.to_path_buf(),
            source,
        };
        let mut file = std::fs::File::create(path).map_err(written)?;

        let next = AtomicU64::new(0);
        let over = AtomicBool::new(false);
        std::thread::scope(|scope| {
            let (done, made) = mpsc::channel();
            for _ in 0..workers {
                let (done, next, over, seams) = (done.clone(), &next, &over, &seams);
                scope.spawn(move || {
                    while !over.load(Ordering::Relaxed) {
                        let piece = next.fetch_add(1, Ordering::Relaxed);
                        let Ok(at) = usize::try_from(piece) else {
                            return;
                        };
                        if piece >= pieces {
                            return;
                        }
                        let made = self.piece(tools, seams[at]..seams[at + 1], cancel);
                        if made.is_err() {
                            over.store(true, Ordering::Relaxed);
                        }
                        if done.send((piece, made)).is_err() {
                            return;
                        }
                    }
                });
            }
            drop(done);

            in_order(made, &mut file).map_err(|failed| {
                over.store(true, Ordering::Relaxed);
                match failed {
                    Unwritten::Piece(error) => error,
                    Unwritten::Disk(source) => written(source),
                }
            })
        })
    }

    /// Encode the packets in `range`.
    fn piece(
        &self,
        tools: &Tools,
        range: Range<u64>,
        cancel: &Cancel,
    ) -> Result<Vec<u8>, MediaError> {
        let early = range.start.min(RUN_IN);
        let from = (range.start - early) * PACKET;
        let to = ((range.end + RUN_OUT) * PACKET).min(self.samples());

        let mut command = FfmpegCommand::new(tools.ffmpeg());
        command
            .args(["-hide_banner", "-nostats", "-loglevel", "warning"])
            .args(["-f", "s16le", "-ar", &SAMPLE_RATE.to_string()])
            .args(["-ac", &CHANNELS.to_string(), "-i", "pipe:0"])
            .args(["-c:a", AUDIO_CODEC, "-b:a", AUDIO_BITRATE])
            .args(["-f", "adts", "pipe:1"]);
        let mut child = command.spawn()?;
        let stdin = child.take_stdin();
        // Fed from beside: an FFmpeg that no longer reads can still be stopped,
        // and still runs out of time. Killing it is what ends the writing.
        let (fed, finished) = std::thread::scope(|scope| {
            let feeder = scope.spawn(move || {
                let Some(mut stdin) = stdin else {
                    return Ok(());
                };
                // A pipe that closes early is an FFmpeg that stopped, and its
                // own words about why are worth more than ours.
                self.read(from..to, &mut |block| {
                    !cancel.is_requested() && stdin.write_all(block).is_ok()
                })
            });
            let finished = child.wait_until_cancellable_with(PIECE_TIMEOUT, cancel, Duration::ZERO);
            let fed = feeder.join();
            (
                fed.unwrap_or_else(|panic| std::panic::resume_unwind(panic)),
                finished,
            )
        });
        fed?;
        let finished = finished?.ok()?;

        let mut ends = vec![0];
        let mut end = 0;
        while let Some(size) = finished.stdout.get(end..).and_then(packet_size) {
            end += size;
            ends.push(end);
        }
        let bounds = usize::try_from(early)
            .ok()
            .zip(usize::try_from(early + range.end - range.start).ok())
            .and_then(|(first, last)| Some(*ends.get(first)?..*ends.get(last)?));
        bounds
            .and_then(|bounds| finished.stdout.get(bounds))
            .map(<[u8]>::to_vec)
            .ok_or_else(|| MediaError::UnusableInput {
                path: tools.ffmpeg().to_path_buf(),
                detail: format!(
                    "gave {} packets of sound where {} were asked for",
                    ends.len() - 1,
                    early + range.end - range.start
                ),
            })
    }
}

/// Why the pieces did not all reach the file.
enum Unwritten {
    Piece(MediaError),
    Disk(std::io::Error),
}

/// Write the pieces in the film's order, whatever order they are finished in.
fn in_order(
    made: mpsc::Receiver<(u64, Result<Vec<u8>, MediaError>)>,
    file: &mut std::fs::File,
) -> Result<(), Unwritten> {
    let mut early = BTreeMap::new();
    let mut due = 0;
    for (piece, packets) in made {
        early.insert(piece, packets.map_err(Unwritten::Piece)?);
        while let Some(packets) = early.remove(&due) {
            file.write_all(&packets).map_err(Unwritten::Disk)?;
            due += 1;
        }
    }
    Ok(())
}

/// Open a normalized narration at its first sample, with how many it holds.
fn narration(path: &Path) -> Result<(std::fs::File, u64), MediaError> {
    let unusable = |detail| MediaError::UnusableInput {
        path: path.to_path_buf(),
        detail,
    };
    let (file, samples) = audio::open_samples(path).map_err(unusable)?;
    if (samples.bits, u32::from(samples.channels), samples.rate) != (16, CHANNELS, SAMPLE_RATE) {
        return Err(unusable(format!(
            "is {}-bit audio on {} channels at {} Hz, and a film's sound is 16-bit \
             on {CHANNELS} at {SAMPLE_RATE} Hz",
            samples.bits, samples.channels, samples.rate
        )));
    }
    Ok((file, samples.bytes / SAMPLE_BYTES))
}

/// The size of a packet, its header included, as the header gives it.
fn packet_size(head: &[u8]) -> Option<usize> {
    let head = head.get(..HEADER)?;
    let size =
        usize::from(head[3] & 3) << 11 | usize::from(head[4]) << 3 | usize::from(head[5]) >> 5;
    (head[0] == 0xFF && head[1] & 0xF6 == 0xF0 && size > HEADER).then_some(size)
}

/// How many packets a track holds, or nothing if it is not whole.
///
/// Walks from header to header: a file that was cut short, or that lost a
/// block in the middle, stops making sense before its end.
fn packets_in(path: &Path) -> Option<u64> {
    let file = std::fs::File::open(path).ok()?;
    let mut left = file.metadata().ok()?.len();
    let mut file = BufReader::with_capacity(256 * 1024, file);
    let mut head = [0u8; HEADER];
    let mut packets = 0;
    while left > 0 {
        file.read_exact(&mut head).ok()?;
        let size = packet_size(&head)?;
        left = left.checked_sub(size as u64)?;
        file.seek_relative(i64::try_from(size - HEADER).ok()?)
            .ok()?;
        packets += 1;
    }
    Some(packets)
}

#[cfg(test)]
mod tests {
    use super::*;
    use spoonstill_core::diagnostics::Noop;

    /// A folder of its own, gone when the test is.
    struct Folder(PathBuf);

    impl Folder {
        fn new(name: &str) -> Self {
            let path = std::env::temp_dir()
                .join(format!("spoonstill-sound-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&path);
            std::fs::create_dir_all(&path).unwrap();
            Self(path)
        }

        /// A narration as `audio` writes them, the same on both channels.
        fn narration(&self, name: &str, samples: &[i16]) -> PathBuf {
            let path = self.0.join(name);
            let data: Vec<u8> = samples
                .iter()
                .flat_map(|sample| [sample.to_le_bytes(), sample.to_le_bytes()].concat())
                .collect();
            let size = u32::try_from(data.len()).unwrap();
            let mut file = Vec::from(*b"RIFF");
            file.extend((size + 36).to_le_bytes());
            file.extend(b"WAVEfmt \x10\0\0\0\x01\0\x02\0");
            file.extend(SAMPLE_RATE.to_le_bytes());
            file.extend((SAMPLE_RATE * 4).to_le_bytes());
            file.extend(b"\x04\0\x10\0data");
            file.extend(size.to_le_bytes());
            file.extend(data);
            std::fs::write(&path, file).unwrap();
            path
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// Something like a voice: four syllables a second at 140 Hz with its
    /// overtones, and a breath of near silence every `phrase` seconds.
    fn speech(seconds: f64, phrase: f64) -> Vec<i16> {
        let mut noise = 0x2545_F491_4F6C_DD1Du64;
        (0..(seconds * 48_000.0) as u64)
            .map(|n| {
                noise ^= noise << 13;
                noise ^= noise >> 7;
                noise ^= noise << 17;
                let hiss = (noise % 9) as f64 - 4.0;
                let at = n as f64 / 48_000.0;
                if at % phrase > phrase - 0.3 {
                    return hiss as i16;
                }
                let turn = at * 140.0 * std::f64::consts::TAU;
                let voice: f64 = (1..12)
                    .map(|k| (turn * f64::from(k)).sin() / f64::from(k))
                    .sum();
                let syllable = (at * 4.0 * std::f64::consts::PI).sin().abs();
                (voice * syllable * 7_000.0 + hiss * 40.0) as i16
            })
            .collect()
    }

    fn read(film: &Film<'_>, range: Range<u64>) -> Vec<i16> {
        let mut samples = Vec::new();
        film.read(range, &mut |block| {
            samples.extend(
                block
                    .chunks_exact(4)
                    .map(|both| i16::from_le_bytes([both[0], both[1]])),
            );
            true
        })
        .unwrap();
        samples
    }

    /// The error in each packet's worth of samples, as a loudness in dBFS,
    /// once a track is decoded and laid over what went into it.
    fn errors(tools: &Tools, track: &Path, film: &Film<'_>) -> Vec<f64> {
        let mut command = FfmpegCommand::new(tools.ffmpeg());
        command
            .args(["-v", "error", "-f", "aac"])
            .input(track)
            .args(["-ac", "1", "-f", "s16le", "pipe:1"]);
        let decoded = command
            .spawn()
            .unwrap()
            .wait()
            .unwrap()
            .ok()
            .unwrap()
            .stdout;
        let heard: Vec<f64> = decoded
            .chunks_exact(2)
            .skip(PACKET as usize)
            .map(|s| f64::from(i16::from_le_bytes([s[0], s[1]])))
            .collect();
        read(film, 0..film.samples())
            .chunks_exact(PACKET as usize)
            .zip(heard.chunks_exact(PACKET as usize))
            .map(|(wrote, heard)| {
                let sum: f64 = wrote
                    .iter()
                    .zip(heard)
                    .map(|(a, b)| (f64::from(*a) - b).powi(2))
                    .sum();
                10.0 * (sum / PACKET as f64 / 32_768.0f64.powi(2))
                    .max(1e-12)
                    .log10()
            })
            .collect()
    }

    #[test]
    fn every_scene_starts_on_its_own_first_frame() {
        let folder = Folder::new("grid");
        // One that fills its scene, one that does not, and one longer than its
        // scene, which is what a narration measured a sample long would be.
        let parts = [(4_000i16, 3u32), (1_600, 2), (2_000, 1)].map(|(samples, frames)| Part {
            narration: folder.narration(
                &format!("{samples}.wav"),
                &(1..=samples).collect::<Vec<_>>(),
            ),
            frames,
        });
        let film = Film::new(&parts, 30);
        let mut whole: Vec<i16> = (1..=4_000).collect();
        whole.extend([0; 800]);
        whole.extend(1..=1_600);
        whole.extend([0; 1_600]);
        whole.extend(1..=1_600);
        assert_eq!(film.samples(), whole.len() as u64);
        assert_eq!(
            film.packets(),
            1 + 10,
            "9600 samples are nine and a bit packets"
        );
        for range in [
            0..9_600,
            3_990..4_010,
            4_100..4_799,
            4_800..4_801,
            4_700..8_100,
            9_599..9_600,
        ] {
            assert_eq!(
                read(&film, range.clone()),
                whole[range.start as usize..range.end as usize],
                "samples {range:?}"
            );
        }
    }

    /// 48 000 does not divide by 29. Rounded scene by scene, a thousand scenes
    /// of seven frames would end 103 samples from where their pictures do.
    #[test]
    fn an_odd_frame_rate_does_not_add_up() {
        let parts = vec![
            Part {
                narration: PathBuf::new(),
                frames: 7,
            };
            1_000
        ];
        let film = Film::new(&parts, 29);
        for (scene, start) in film.starts.iter().enumerate() {
            let exact = scene as f64 * 7.0 * 48_000.0 / 29.0;
            assert!((*start as f64 - exact).abs() <= 0.5, "scene {scene}");
        }
    }

    #[test]
    fn pieces_meet_in_a_pause_and_nothing_is_lost_there() {
        let folder = Folder::new("pieces");
        let parts = [Part {
            narration: folder.narration("speech.wav", &speech(60.0, 2.5)),
            frames: 1_800,
        }];
        let film = Film::new(&parts, 30);
        let tools = Tools::from_env();
        let (one, many) = (folder.0.join("one.aac"), folder.0.join("many.aac"));
        film.encode(&tools, u64::MAX / 2, &one, &Cancel::new())
            .unwrap();
        film.encode(&tools, 512, &many, &Cancel::new()).unwrap();
        assert_eq!(packets_in(&one), Some(film.packets()));
        assert_eq!(packets_in(&many), Some(film.packets()));

        let seams = film.seams(512).unwrap();
        assert_eq!(seams.len(), 6, "sixty seconds are five pieces: {seams:?}");
        let (one, many) = (errors(&tools, &one, &film), errors(&tools, &many, &film));
        let usual = one.iter().copied().fold(f64::MIN, f64::max);
        for seam in &seams[1..5] {
            let at = *seam as usize - 1;
            let second = at as f64 * 1024.0 / 48_000.0;
            assert!(
                second % 2.5 > 2.2,
                "a seam at {second:.2} s is inside a phrase"
            );
            assert!(
                many[at] < usual - 20.0,
                "the seam at {second:.2} s is out by {:.1} dBFS; one encoder is out by up to {usual:.1}",
                many[at]
            );
        }
    }

    #[test]
    fn a_track_that_is_there_is_used_and_one_that_is_damaged_is_made_again() {
        let folder = Folder::new("reuse");
        let parts = [Part {
            narration: folder.narration("speech.wav", &speech(2.0, 1.0)),
            frames: 60,
        }];
        let dest = folder.0.join("cache").join("track.aac");
        let make = || track(&Tools::from_env(), &parts, 30, &dest, &Cancel::new(), &Noop).unwrap();

        let first = make();
        assert!(!first.reused);
        let whole = std::fs::read(&dest).unwrap();
        assert!(make().reused);

        let mut holed = whole.clone();
        holed[whole.len() / 2..whole.len() / 2 + 600].fill(0);
        let last = whole.windows(2).rposition(|w| w == [0xFF, 0xF1]).unwrap();
        for (damage, bytes) in [
            ("cut short by a byte", &whole[..whole.len() - 1]),
            ("cut at a packet", &whole[..last]),
            ("a block of nothing in it", &holed[..]),
            ("empty", &[]),
        ] {
            std::fs::write(&dest, bytes).unwrap();
            let again = make();
            assert!(!again.reused, "{damage}: used as it was");
            assert_eq!(std::fs::read(&dest).unwrap(), whole, "{damage}");
        }
        let left: Vec<_> = std::fs::read_dir(dest.parent().unwrap())
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        assert_eq!(left, ["track.aac"], "nothing half written is left behind");
    }

    #[test]
    fn a_stopped_run_leaves_no_track() {
        let folder = Folder::new("stopped");
        let parts = [Part {
            narration: folder.narration("speech.wav", &speech(2.0, 1.0)),
            frames: 60,
        }];
        let dest = folder.0.join("track.aac");
        let cancel = Cancel::new();
        cancel.request();
        let error = track(&Tools::from_env(), &parts, 30, &dest, &cancel, &Noop).unwrap_err();
        assert!(matches!(error, MediaError::Cancelled { .. }), "{error}");
        assert_eq!(std::fs::read_dir(&folder.0).unwrap().count(), 1);
    }
}
