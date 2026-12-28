//! One picture of a recording, small.

use anyhow::{Context, Result};
use ffmpeg_next::format::Pixel;
use ffmpeg_next::frame;
use ffmpeg_next::software::scaling;
use gpui::{Image, ImageFormat};
use recorder::Piece;

use crate::decoder::Decoder;
use crate::moment::Moment;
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
    let (width, height) = SIZE;
    let from = (picture.format(), picture.width(), picture.height());
    let flags = scaling::Flags::BILINEAR;
    let mut scaler = scaling::Context::get(from.0, from.1, from.2, Pixel::BGR24, width, height, flags)?;
    let mut scaled = frame::Video::empty();
    scaler.run(&picture, &mut scaled)?;
    let row = width as usize * 3;
    let rows = scaled.data(0).chunks(scaled.stride(0)).take(height as usize).map(|line| &line[..row]);
    Ok(Image::from_bytes(ImageFormat::Bmp, bitmap(width, height, rows)))
}

/// A BMP file of rows with three bytes for each point, from the top.
fn bitmap<'a>(width: u32, height: u32, rows: impl Iterator<Item = &'a [u8]>) -> Vec<u8> {
    const HEADER: u32 = 54;
    let padding = (4 - width as usize * 3 % 4) % 4;
    let size = (width * 3 + padding as u32) * height;
    let mut file = b"BM".to_vec();
    for number in [HEADER + size, 0, HEADER, 40, width, height.wrapping_neg(), 1 | 24 << 16, 0, size, 0, 0, 0, 0] {
        file.extend(number.to_le_bytes());
    }
    for row in rows {
        file.extend(row);
        file.extend(std::iter::repeat_n(0, padding));
    }
    file
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_bitmap_has_the_size_that_it_names() {
        let row = [1; 9];
        let file = bitmap(3, 2, [&row[..], &row[..]].into_iter());
        assert_eq!(file.len(), 54 + 2 * 12);
        assert_eq!(file[2..6], (file.len() as u32).to_le_bytes());
    }
}
