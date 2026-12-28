//! Everything one scene's frames are drawn from (D-225, D-254): its own shot,
//! the transition into it with the scene before still going on under it, and
//! the vignette over both.

use std::io::Write;
use std::sync::Arc;
use std::time::Duration;

use spoonstill_core::story::CLOSING;

use crate::cut::{self, Cut};
use crate::draw::{Drawer, Scratch, Vignette};

/// How much of a frame is handed to FFmpeg at a time (D-254).
///
/// Windows keeps what is waiting in a pipe in memory that cannot be paged out,
/// and all of it when the write is a whole frame: 12.4 MB for each 4K scene
/// being drawn, 100 MB for eight, measured. With the machine's memory in use
/// such a write is refused, and the scene with it. In pieces it is a hundredth
/// of that and no slower.
const PIECE: usize = 128 * 1024;

/// How long a write the machine had no memory for waits before it is tried
/// again, and how often: ten seconds in all.
const WAIT: Duration = Duration::from_millis(100);
const WAITS: u32 = 100;

/// What became of one scene's frames.
pub(crate) struct Sent {
    /// How many whole frames went.
    pub(crate) frames: u32,
    /// Why no more did, when it was the sink that refused.
    pub(crate) refused: Option<std::io::Error>,
}

/// One scene, ready to be written out a frame at a time.
pub(crate) struct Reel {
    own: Drawer,
    /// Gone once its frames are drawn, and the picture it holds with it.
    cut: Option<Cut>,
    /// The Recap camera's lens; the Story camera has none.
    vignette: Option<Arc<Vignette>>,
    /// Whether it ends in black (D-259).
    closes: bool,
    frames: u32,
    fps: u32,
}

impl Reel {
    pub(crate) fn new(own: Drawer, cut: Option<Cut>, frames: u32, fps: u32) -> Reel {
        let (w, h) = own.size();
        Reel {
            own,
            cut,
            vignette: Some(Vignette::for_size(w, h)),
            closes: false,
            frames,
            fps,
        }
    }

    /// The same as the Story camera has it (D-259): with nothing over the
    /// picture, and ending in black if it `closes`.
    pub(crate) fn told(self, closes: bool) -> Reel {
        Reel {
            vignette: None,
            closes,
            ..self
        }
    }

    /// What it is drawn from, for the log.
    pub(crate) fn describe(&self) -> String {
        self.own.describe()
    }

    /// Bytes in one frame, `yuv420p`.
    pub(crate) fn frame_len(&self) -> usize {
        let (w, h) = self.own.size();
        w * h * 3 / 2
    }

    /// Draw frame `i`. They are drawn in order: a transition whose frames have
    /// passed is let go of.
    pub(crate) fn draw(&mut self, i: u32, out: &mut [u8], scratch: &mut Scratch) {
        let seconds = f64::from(i) / f64::from(self.fps);
        if self.cut.as_ref().is_some_and(|cut| i >= cut.frames()) {
            self.cut = None;
        }
        match &mut self.cut {
            Some(cut) => cut.draw(i, seconds, &self.own, out, scratch),
            None => self.own.frame(seconds, out, scratch),
        }
        if let Some(vignette) = &self.vignette {
            vignette.over(out);
        }
        let size = self.own.size();
        let white = self.own.white(seconds);
        if white > 0.0 {
            #[allow(clippy::cast_possible_truncation)]
            cut::whiten(size, out, (1.0 - white) as f32);
        }
        if self.closes {
            // The last frame is black, and what is before it on its way there.
            let left = f64::from(self.frames - 1 - i) / f64::from(self.fps) / CLOSING;
            if left < 1.0 {
                #[allow(clippy::cast_possible_truncation)]
                cut::dim(size, out, 1.0, left as f32);
            }
        }
    }

    /// Write every frame to `sink`, stopping early when `stop` says so or the
    /// sink refuses.
    pub(crate) fn stream(&mut self, sink: &mut dyn Write, stop: &dyn Fn() -> bool) -> Sent {
        let mut frame = vec![0u8; self.frame_len()];
        let mut scratch = Scratch::default();
        for i in 0..self.frames {
            let went = |refused| Sent { frames: i, refused };
            if stop() {
                return went(None);
            }
            self.draw(i, &mut frame, &mut scratch);
            if let Err(error) = give(sink, &frame, stop) {
                return went(Some(error));
            }
        }
        let _ = sink.flush();
        Sent {
            frames: self.frames,
            refused: None,
        }
    }
}

/// Write one frame, a piece at a time, and wait out a machine that has no
/// memory for a piece just now.
fn give(
    sink: &mut dyn Write,
    mut frame: &[u8],
    stop: &dyn Fn() -> bool,
) -> Result<(), std::io::Error> {
    let mut waits = 0;
    while !frame.is_empty() {
        match sink.write(&frame[..frame.len().min(PIECE)]) {
            Ok(0) => return Err(std::io::ErrorKind::WriteZero.into()),
            Ok(taken) => frame = &frame[taken..],
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
            Err(error) if short_of_memory(&error) && waits < WAITS && !stop() => {
                waits += 1;
                std::thread::sleep(WAIT);
            }
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

/// Whether the machine had no memory for it, which passes, rather than nobody
/// reading, which does not.
fn short_of_memory(error: &std::io::Error) -> bool {
    /// `ERROR_NO_SYSTEM_RESOURCES`, `ERROR_WORKING_SET_QUOTA`,
    /// `ERROR_COMMITMENT_LIMIT` and `ERROR_NOT_ENOUGH_QUOTA`.
    const WINDOWS: [i32; 4] = [1450, 1453, 1455, 1816];
    error.kind() == std::io::ErrorKind::OutOfMemory
        || (cfg!(windows)
            && error
                .raw_os_error()
                .is_some_and(|code| WINDOWS.contains(&code)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::draw::made::{drawer, picture, shot};
    use spoonstill_core::transition::Transition;
    use spoonstill_core::window::Window;

    const SIZE: (usize, usize) = (64, 36);

    fn shown(luma: u8) -> Drawer {
        let push = shot(Window::WHOLE, Window::close(1.4, (0.4, 0.5)), 1.0);
        drawer(
            picture(
                SIZE,
                |x, y| luma + ((x * 5 + y * 3) % 40) as u8,
                |_, _| (120, 140),
            ),
            SIZE,
            push,
        )
    }

    fn reel(frames: u32) -> Reel {
        let own = shown(120);
        let cut = Cut::new(Transition::Dissolve, 6, Some(shown(40)), &own, 1);
        Reel::new(own, cut, frames, 30)
    }

    /// Its transition, then its own shot, the vignette over both; and what it
    /// draws after the transition is what a scene with none draws there.
    #[test]
    fn a_scene_is_its_transition_and_then_its_own_shot() {
        let (mut with, mut without) = (reel(20), Reel::new(shown(120), None, 20, 30));
        let mut scratch = Scratch::default();
        let (mut a, mut b) = (vec![0; with.frame_len()], vec![0; with.frame_len()]);
        for i in 0..20 {
            with.draw(i, &mut a, &mut scratch);
            without.draw(i, &mut b, &mut scratch);
            assert_eq!(a == b, i >= 6, "frame {i}");
            assert_eq!(
                with.cut.is_some(),
                i < 6,
                "the scene before is let go of at {i}"
            );
            assert!(a[0] < a[18 * 64 + 32], "darker in the corner");
        }
    }

    /// Takes `room` writes, or what is left of one, and then says `why`.
    struct Takes {
        room: usize,
        why: fn() -> std::io::Error,
        film: Vec<u8>,
    }

    impl Write for Takes {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            if self.room == 0 {
                return Err((self.why)());
            }
            self.room -= 1;
            self.film.extend_from_slice(bytes);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    /// Exactly its frames are written, and none once it is told to stop or
    /// nobody is listening, which is said.
    #[test]
    fn every_frame_is_written_until_it_is_stopped() {
        let mut film = Vec::new();
        let mut whole = reel(20);
        let sent = whole.stream(&mut film, &|| false);
        assert!((sent.frames, sent.refused.is_none()) == (20, true));
        assert_eq!(film.len(), 20 * whole.frame_len());

        let asked = std::cell::Cell::new(0);
        let stop = || {
            asked.set(asked.get() + 1);
            asked.get() > 8
        };
        let mut film = Vec::new();
        let sent = reel(20).stream(&mut film, &stop);
        assert!((sent.frames, sent.refused.is_none()) == (8, true));
        assert_eq!(film.len(), 8 * whole.frame_len());

        // A sink that takes three frames and closes.
        let mut closes = Takes {
            room: 3,
            why: || std::io::ErrorKind::BrokenPipe.into(),
            film: Vec::new(),
        };
        let sent = reel(20).stream(&mut closes, &|| false);
        assert_eq!(sent.frames, 3);
        assert_eq!(
            sent.refused.map(|why| why.kind()),
            Some(std::io::ErrorKind::BrokenPipe)
        );
    }

    /// D-254. A frame goes in pieces, whole and in order, and one the machine
    /// had no memory for is offered again, until the render is stopped.
    #[test]
    fn a_frame_goes_in_pieces_and_a_short_machine_is_waited_for() {
        struct Short {
            refusals: u32,
            largest: usize,
            film: Vec<u8>,
        }
        impl Write for Short {
            fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
                self.largest = self.largest.max(bytes.len());
                if self.refusals > 0 && self.film.len() >= PIECE {
                    self.refusals -= 1;
                    return Err(std::io::ErrorKind::OutOfMemory.into());
                }
                // Some of what it was offered, as a pipe may.
                let taken = bytes.len().min(PIECE - 7);
                self.film.extend_from_slice(&bytes[..taken]);
                Ok(taken)
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let frame: Vec<u8> = (0..PIECE * 3 + 11).map(|i| (i % 251) as u8).collect();
        let short = |refusals| Short {
            refusals,
            largest: 0,
            film: Vec::new(),
        };
        let mut sink = short(3);
        give(&mut sink, &frame, &|| false).expect("it had memory again");
        assert!(sink.film == frame, "not the frame it was given");
        assert_eq!(sink.largest, PIECE);
        // A stopped render does not wait for memory.
        assert!(give(&mut short(u32::MAX), &frame, &|| true).is_err());
    }

    /// D-259. The Story camera's lens darkens no corner; a scene that closes is
    /// as it was until its last moments, and black in its last frame.
    #[test]
    fn a_story_scene_has_no_vignette_and_can_end_in_black() {
        let story = |closes| Reel::new(shown(120), None, 30, 30).told(closes);
        let (mut open, mut closes) = (story(false), story(true));
        let mut recap = Reel::new(shown(120), None, 30, 30);
        let mut scratch = Scratch::default();
        let mut frame = |reel: &mut Reel, i| {
            let mut out = vec![0; reel.frame_len()];
            reel.draw(i, &mut out, &mut scratch);
            out
        };
        let mean = |frame: &[u8]| {
            let luma = &frame[..64 * 36];
            luma.iter().map(|px| f64::from(*px)).sum::<f64>() / f64::from(64 * 36)
        };
        assert!(mean(&frame(&mut recap, 0)) < mean(&frame(&mut open, 0)));
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let black = (CLOSING * 30.0) as u32;
        let mut last = f64::INFINITY;
        for i in 0..30 {
            let (a, b) = (frame(&mut open, i), frame(&mut closes, i));
            assert_eq!(a == b, i + black < 30, "frame {i}");
            if i + black >= 30 {
                assert!(mean(&b) < last, "frame {i} is darker than the one before");
                last = mean(&b);
            }
        }
        assert!((last - 16.0).abs() < 0.01, "{last}");
    }

    /// D-259. A flash is a white frame that is gone in a few; a picture that
    /// lands begins smaller and is then where it would have been.
    #[test]
    fn a_beat_is_drawn_and_then_gone() {
        use spoonstill_core::shock::Jolt;
        use spoonstill_core::story::Beat;
        let with = |jolt| {
            let beat = Beat {
                jolt,
                at: 0.0,
                because: "",
            };
            Reel::new(shown(120).with_beat(Some(beat)), None, 30, 30).told(false)
        };
        let mut plain = Reel::new(shown(120), None, 30, 30).told(false);
        let mut scratch = Scratch::default();
        for (jolt, over) in [
            (Jolt::Flash, 5),
            (Jolt::Land, 7),
            (Jolt::Bounce, 12),
            (Jolt::Shake, 27),
        ] {
            let mut reel = with(jolt);
            let (mut a, mut b) = (vec![0; reel.frame_len()], vec![0; reel.frame_len()]);
            for i in 0..30 {
                reel.draw(i, &mut a, &mut scratch);
                plain.draw(i, &mut b, &mut scratch);
                if i > over {
                    assert_eq!(a, b, "{jolt:?} is over by frame {i}");
                }
                if i == 1 {
                    assert_ne!(a, b, "{jolt:?}");
                }
                if jolt == Jolt::Flash && i == 0 {
                    assert!(a[..64 * 36].iter().all(|px| *px > 215));
                }
            }
        }
    }
}
