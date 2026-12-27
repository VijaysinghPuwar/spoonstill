//! Looking at a picture for writing in it, for speech balloons, and for panels
//! (D-249, D-254).
//!
//! FFmpeg makes the picture small and grey, turned the way it will be drawn;
//! what is lettering and what is not is [`spoonstill_core::lettering`]'s to
//! say, what is a balloon [`spoonstill_core::balloon`]'s, and what is a gutter
//! [`spoonstill_core::gutter`]'s and [`spoonstill_core::panels`]'s.

use std::path::Path;
use std::time::Duration;

use spoonstill_core::geometry::SourceGeometry;
use spoonstill_core::lettering::{self, Area, Grey, LONG_EDGE, Row};
use spoonstill_core::panels::Page;
use spoonstill_core::{balloon, gutter, inset};

use crate::command::FfmpegCommand;
use crate::error::MediaError;
use crate::scene::Cancel;
use crate::tools::Tools;

/// How long FFmpeg may take over one picture.
const TIMEOUT: Duration = Duration::from_secs(60);

/// What there is in a picture. A picture that could not be looked at has none
/// of it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Seen {
    /// Its rows of lettering.
    pub rows: Vec<Row>,
    /// Its speech balloons, the largest first.
    pub balloons: Vec<Area>,
    /// Whether it is panels one above another.
    pub stacked: bool,
    /// Its panels, and whether that is sure without being told that it is a
    /// page (D-255).
    pub page: Page,
    /// See [`Seen::page`].
    pub sure: bool,
    /// The smaller pictures laid over it.
    pub insets: Vec<Area>,
}

/// Look at `image`, a still that measured `geometry`.
///
/// # Errors
///
/// [`MediaError`] when the picture cannot be decoded, and
/// [`MediaError::Cancelled`] when `cancel` was set first.
pub fn read(
    tools: &Tools,
    image: &Path,
    geometry: SourceGeometry,
    cancel: &Cancel,
) -> Result<Seen, MediaError> {
    let (width, height) = size(geometry);
    let mut command = FfmpegCommand::new(tools.ffmpeg());
    command
        .args(["-hide_banner", "-nostats", "-loglevel", "error"])
        .input(image)
        .arg("-vf")
        .arg(format!(
            "scale={width}:{height}:flags=area:out_range=full,format=gray"
        ))
        .args(["-frames:v", "1", "-f", "rawvideo", "-"]);
    let finished = command
        .spawn()?
        .wait_until_cancellable(TIMEOUT, cancel)?
        .ok()?;
    if finished.stdout.len() != width * height {
        return Err(MediaError::UnusableInput {
            path: image.to_path_buf(),
            detail: format!(
                "made small as {} bytes, not the {} of a {width}x{height} picture",
                finished.stdout.len(),
                width * height
            ),
        });
    }
    let picture = Grey {
        width,
        height,
        luma: &finished.stdout,
    };
    let (page, sure) = Page::of(picture);
    Ok(Seen {
        rows: lettering::rows(picture),
        balloons: balloon::balloons(picture),
        stacked: gutter::runs_across(picture),
        page,
        sure,
        insets: inset::insets(picture),
    })
}

/// The size it is read at: [`LONG_EDGE`] the long way, in the shape it is shown.
fn size(geometry: SourceGeometry) -> (usize, usize) {
    let (wide, tall) = (
        f64::from(geometry.display_width().max(1)),
        f64::from(geometry.display_height()),
    );
    let scale = f64::from(LONG_EDGE) / wide.max(tall);
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let pixels = |edge: f64| (edge * scale).round().max(1.0) as usize;
    (pixels(wide), pixels(tall))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_is_read_in_the_shape_it_is_shown_in() {
        let of = |w, h, num, den| size(SourceGeometry::new(w, h, num, den).expect("a size"));
        assert_eq!(of(1440, 1080, 1, 1), (720, 540));
        assert_eq!(of(900, 1600, 1, 1), (405, 720));
        // Stored half as wide as it is shown.
        assert_eq!(of(720, 1080, 2, 1), (720, 540));
        assert_eq!(of(9000, 1, 1, 1), (720, 1));
    }
}
