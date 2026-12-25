//! How one scene gives way to the next, under the Recap camera (D-221, D-249).
//!
//! It cuts. The film opens out of black, a dissolve marks a passage of time or
//! a change of place, and every other scene simply begins — with no filter, no
//! frame of the scene before it, and nothing for the viewer to notice. Which
//! few scenes dissolve is [`crate::accent`]'s to say; this is what one is.
//!
//! Two earlier sets of effects are gone. Eleven of Recap Forge's were cut to
//! four because they read as effects (D-221), and the four — a zoom punch, a
//! whip, a dissolve and a dip to black, one of them on *every* cut — did too
//! once a film of five hundred scenes was watched through (D-249).
//!
//! A dissolve is drawn **at the start of the incoming scene** from the
//! outgoing scene's last frame, held, so every segment stays its own, the
//! scenes still render in parallel, and the film is still joined by copying.
//!
//! Pure. The FFmpeg text is built here, like the camera's, so what a segment
//! is asked to draw is fixed by its inputs and pinned by tests.

/// What a scene opens with, when it does not simply cut.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Transition {
    /// The film's first scene, out of black.
    FadeIn,
    /// A short crossfade from the scene before.
    Dissolve,
}

impl Transition {
    /// A short stable name, for logs and the segment key.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Transition::FadeIn => "fade-in",
            Transition::Dissolve => "dissolve",
        }
    }

    /// How long it lasts, before the scene's own length caps it. Long enough
    /// for a dissolve to be seen as one, and over before it is studied.
    #[must_use]
    pub const fn seconds(self) -> f64 {
        match self {
            Transition::FadeIn => 0.45,
            Transition::Dissolve => 0.40,
        }
    }

    /// Whether it is drawn from the previous scene's last frame. The fade is
    /// drawn on the incoming shot alone.
    #[must_use]
    pub const fn needs_previous(self) -> bool {
        matches!(self, Transition::Dissolve)
    }

    /// Its length in frames for a scene of `scene_frames`: never fewer than
    /// three and never more than a third of the scene (35%), so a short shot
    /// is still mostly itself.
    #[must_use]
    pub fn frames(self, fps: u32, scene_frames: u32) -> u32 {
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let wanted = (self.seconds() * f64::from(fps)).round().max(3.0) as u32;
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let room = ((f64::from(scene_frames) * 0.35).floor() as u32).max(3);
        wanted.min(room).min(scene_frames.saturating_sub(1)).max(1)
    }

    /// The filter text that draws it, from the labelled incoming shot `new`
    /// and — for a transition that [`needs_previous`](Self::needs_previous) —
    /// the held outgoing frame `old`, into the label `out`. Every label is
    /// given bare, without brackets.
    ///
    /// `None` when the previous frame is needed and not given: a scene whose
    /// predecessor could not be measured cuts rather than guessing.
    #[must_use]
    pub fn graph(
        self,
        frames: u32,
        fps: u32,
        new: &str,
        old: Option<&str>,
        out: &str,
    ) -> Option<String> {
        let frames = frames.max(1);
        let duration = f64::from(frames) / f64::from(fps);
        let body = match self {
            Transition::FadeIn => format!("[{new}]fade=t=in:s=0:n={frames}"),
            Transition::Dissolve => {
                let old = old?;
                format!("[{old}][{new}]xfade=transition=fade:duration={duration:.6}:offset=0")
            }
        };
        // `xfade` works in full-resolution colour and hands back 4:4:4, which
        // the encoder's High profile refuses: every cut ends where the camera
        // chain does, in 4:2:0.
        Some(format!("{body},format=yuv420p[{out}];"))
    }
}

/// The filter that holds the outgoing scene's last frame for a transition of
/// `frames`, from the `final_frame` chain ([`crate::motion::final_frame_filter`])
/// on input `input`, into `out`. One picture, repeated: no `-loop` on the
/// input (D-030), and a frame count that is the transition's own.
#[must_use]
pub fn held_frame(input: usize, final_frame: &str, frames: u32, fps: u32, out: &str) -> String {
    format!(
        "[{input}:v]{final_frame},loop=loop={frames}:size=1:start=0,setpts=N/({fps}*TB)[{out}];"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_short_scene_keeps_most_of_itself() {
        assert_eq!(Transition::Dissolve.frames(30, 300), 12);
        assert_eq!(Transition::Dissolve.frames(60, 300), 24);
        assert_eq!(Transition::FadeIn.frames(30, 20), 7);
        // Never fewer than three, and never the whole of a tiny scene.
        assert_eq!(Transition::Dissolve.frames(30, 4), 3);
        assert_eq!(Transition::Dissolve.frames(30, 2), 1);
    }

    #[test]
    fn a_dissolve_needs_the_frame_before_it_and_a_fade_does_not() {
        assert_eq!(Transition::Dissolve.graph(7, 30, "cam", None, "v"), None);
        assert_eq!(
            Transition::FadeIn
                .graph(13, 30, "cam", None, "v")
                .as_deref(),
            Some("[cam]fade=t=in:s=0:n=13,format=yuv420p[v];")
        );
        assert_eq!(
            Transition::Dissolve
                .graph(12, 30, "cam", Some("old"), "v")
                .as_deref(),
            Some("[old][cam]xfade=transition=fade:duration=0.400000:offset=0,format=yuv420p[v];")
        );
        assert!(Transition::Dissolve.needs_previous() && !Transition::FadeIn.needs_previous());
    }

    #[test]
    fn the_held_frame_is_one_picture_repeated_for_the_transition() {
        assert_eq!(
            held_frame(2, "scale=1:1", 8, 30, "old"),
            "[2:v]scale=1:1,loop=loop=8:size=1:start=0,setpts=N/(30*TB)[old];"
        );
    }
}
