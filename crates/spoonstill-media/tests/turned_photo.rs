//! A photograph that carries "turn me" is measured the way it is drawn (D-240).
//!
//! A phone writes a portrait photograph as a landscape one with an EXIF
//! orientation. FFmpeg turns it while decoding, and `ffprobe`'s stream entry
//! still says the size before turning. A rule that asks what shape a picture
//! is needs the size after.

mod common;

use std::path::{Path, PathBuf};

use spoonstill_media::command::FfmpegCommand;
use spoonstill_media::probe::{DEFAULT_PROBE_TIMEOUT, probe_still};

/// A 400x200 JPEG carrying EXIF orientation `orientation`.
fn photograph(dir: &Path, orientation: u8) -> PathBuf {
    let plain = dir.join("plain.jpg");
    if !plain.exists() {
        ffmpeg(&["-f", "lavfi", "-i", "testsrc2=s=400x200:d=1"], &plain);
    }
    let bytes = std::fs::read(&plain).expect("the plain photograph");
    assert_eq!(bytes[..2], [0xff, 0xd8], "a JPEG starts with its marker");
    let mut turned = bytes[..2].to_vec();
    // An APP1 segment holding one little-endian TIFF directory of one entry:
    // tag 0x0112, a SHORT, count 1.
    turned.extend_from_slice(b"\xff\xe1\x00\x22Exif\0\0II\x2a\0\x08\0\0\0\x01\0");
    turned.extend_from_slice(b"\x12\x01\x03\0\x01\0\0\0");
    turned.extend_from_slice(&[orientation, 0, 0, 0, 0, 0, 0, 0]);
    turned.extend_from_slice(&bytes[2..]);
    let path = dir.join(format!("orientation-{orientation}.jpg"));
    std::fs::write(&path, turned).expect("write the photograph");
    path
}

fn ffmpeg(input: &[&str], out: &Path) {
    let mut command = FfmpegCommand::new(common::tools().ffmpeg());
    command.args(["-v", "error", "-y"]).args(input);
    command.args(["-frames:v", "1"]).arg(out);
    command
        .spawn()
        .and_then(|child| child.wait_until(common::RENDER_TIMEOUT))
        .and_then(spoonstill_media::command::Finished::ok)
        .expect("ffmpeg");
}

#[test]
fn a_photograph_is_measured_the_way_up_ffmpeg_draws_it() {
    let dir = common::out_dir("turned-photo");
    let size = |path: &Path| {
        let measured = probe_still(&common::tools(), path, DEFAULT_PROBE_TIMEOUT)
            .and_then(|p| p.source_geometry())
            .expect("a photograph");
        (measured.width(), measured.height())
    };
    let mut upright = 0;
    for orientation in 1..=8 {
        let photo = photograph(&dir, orientation);
        // What a filter graph is handed: decoded by FFmpeg, written plainly.
        let drawn = dir.join(format!("drawn-{orientation}.png"));
        ffmpeg(&["-i", photo.to_str().expect("a plain path")], &drawn);
        assert_eq!(size(&photo), size(&drawn), "orientation {orientation}");
        upright += u32::from(size(&photo) == (200, 400));
    }
    // Four of the eight orientations lie on their side, so a machine whose
    // FFmpeg turned nothing would not be testing anything.
    assert_eq!(upright, 4);
}
