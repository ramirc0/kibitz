//! One picture of a recording, small.

use std::io::Cursor;

use anyhow::{Context, Result};
use ffmpeg_next::format::Pixel;
use gpui::{Image, ImageFormat};
use recorder::Piece;

use crate::decoder::Decoder;
use crate::moment::Moment;
use crate::picture::image_of;
use crate::segment::Segment;

/// The width and height of a still.
const SIZE: (u32, u32) = (356, 200);

/// The first picture of a piece.
///
/// # Errors
///
/// Fails if the piece cannot be read or decoded.
pub fn still(piece: &Piece<Moment>) -> Result<Image> {
    let segment = Segment::read(piece.read()?, piece.key, piece.seconds)?;
    let mut decoder = Decoder::on_the_cpu(&segment.video.parameters)?;
    let mut packets = segment.video.packets.iter();
    let picture = loop {
        if let Some(picture) = decoder.next_frame()? {
            break picture;
        }
        decoder.feed(packets.next().context("no picture")?)?;
    };
    let mut file = Cursor::new(Vec::new());
    image_of(&picture, SIZE, Pixel::RGBA)?.write_to(&mut file, image::ImageFormat::Bmp)?;
    Ok(Image::from_bytes(ImageFormat::Bmp, file.into_inner()))
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use recorder::{Rewind, RewindLimits};

    use super::*;

    #[test]
    fn a_still_has_the_colors_of_the_recording() {
        let folder = std::env::temp_dir().join(format!("still-{}", std::process::id()));
        let mut rewind = Rewind::open(&folder, Arc::new(RewindLimits::new(0, 60.0))).expect("a folder");
        rewind.put(Moment(0), include_bytes!("../tests/files/red.ts"), 6.0).expect("room for the clip");
        let still = still(rewind.pieces().next().expect("the clip")).expect("a still");
        let image = image::load_from_memory(&still.bytes).expect("an image").into_rgba8();
        assert_eq!(image.dimensions(), SIZE);
        // The clip shows #c02020.
        let pixel = image.get_pixel(0, 0).0;
        assert!(pixel.iter().zip([192, 32, 32, 255]).all(|(is, should)| is.abs_diff(should) <= 3), "{pixel:?}");
    }
}
