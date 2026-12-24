//! The pictures on a block's terminal, which programs send with Kitty's graphics protocol.

use std::io::Cursor;

use anyhow::{Result, ensure};
pub use ghostty_vt::render::ImageLayer as Layer;
use ghostty_vt::{
    Terminal,
    alloc::{Allocator, Bytes},
    kitty::graphics::{DecodePng, DecodedImage, ImageFormat, set_png_decoder},
    render::{ImageIterator, ImagePlacement, Snapshot},
};
use png::{ColorType, Transformations};

/// The character of a cell that shows a piece of a picture.
pub(crate) const PLACEHOLDER: char = '\u{10eeee}';

/// Of the pictures one screen keeps, in bytes. Ghostty's own.
const STORAGE: u64 = 320_000_000;

const OPAQUE: u8 = 0xff;

/// A piece of an image, and where it goes. Lengths are in pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Picture {
    pub image: u32,
    /// Changes with the image's pixels.
    pub generation: u64,
    pub layer: Layer,
    /// The column and row it starts in; negative where that has scrolled away.
    pub cell: (i32, i32),
    /// From that cell's top left.
    pub offset: (u32, u32),
    /// As drawn.
    pub size: (u32, u32),
    /// The piece's top left in the image.
    pub from: (u32, u32),
    /// The piece's size in the image.
    pub piece: (u32, u32),
}

impl From<ImagePlacement> for Picture {
    fn from(placement: ImagePlacement) -> Self {
        Self {
            image: placement.image_id,
            generation: placement.image_generation,
            layer: placement.layer,
            cell: (placement.viewport_col, placement.viewport_row),
            offset: (placement.cell_offset_x, placement.cell_offset_y),
            size: (placement.pixel_width, placement.pixel_height),
            from: (placement.source_x, placement.source_y),
            piece: (placement.source_width, placement.source_height),
        }
    }
}

/// A whole image.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pixels {
    pub width: u32,
    pub height: u32,
    /// Blue, green, red and alpha of each.
    pub bgra: Vec<u8>,
}

/// Have `terminal` keep pictures, PNG ones too. It is only ever to take them from what programs
/// write: they run elsewhere, and must not have it read files here.
pub(crate) fn allow(terminal: &mut Terminal) -> Result<()> {
    // Kept for each thread.
    set_png_decoder(Some(Box::new(Png)))?;
    terminal
        .set_kitty_image_storage_limit(STORAGE)?
        .set_kitty_image_from_file_allowed(false)?
        .set_kitty_image_from_shared_mem_allowed(false)?
        .set_kitty_image_temp_file_dir(None)?;
    Ok(())
}

/// Decodes PNG pictures. Ghostty's own decoder fails on gray ones, and makes room for whatever size
/// one claims to have.
struct Png;

impl DecodePng for Png {
    fn decode_png(&mut self, alloc: &Allocator, file: &[u8]) -> Option<DecodedImage> {
        let (width, height, rgba) = decode(file).ok()?;
        let mut data = Bytes::new_with_alloc(alloc, rgba.len()).ok()?;
        data.copy_from_slice(&rgba);
        Some(DecodedImage {
            width,
            height,
            data,
        })
    }
}

/// A PNG's width, height, and the red, green, blue and alpha of each pixel.
fn decode(file: &[u8]) -> Result<(u32, u32, Vec<u8>)> {
    let mut decoder = png::Decoder::new(Cursor::new(file));
    decoder.set_transformations(Transformations::ALPHA | Transformations::STRIP_16);
    let mut reader = decoder.read_info()?;
    let (width, height) = reader.info().size();
    let len = u64::from(width) * u64::from(height) * 4;
    ensure!(len <= STORAGE, "a picture of {width}x{height} is too big");

    let mut data = vec![0; reader.output_buffer_size().unwrap_or_default()];
    let info = reader.next_frame(&mut data)?;
    data.truncate(info.buffer_size());
    let rgba = match info.color_type {
        ColorType::GrayscaleAlpha => each(&data, |&[gray, alpha]| [gray, gray, gray, alpha]),
        _ => data,
    };
    Ok((width, height, rgba))
}

/// Reads which pictures are on screen.
pub(crate) struct Album(ImageIterator);

impl Album {
    pub fn new() -> Result<Self> {
        Ok(Self(ImageIterator::new()?))
    }

    /// In the order to draw them.
    pub fn pictures(&mut self, snapshot: &Snapshot) -> Result<Vec<Picture>> {
        let mut images = self.0.update(snapshot)?;
        let mut placements = Vec::new();
        while let Some(placement) = images.next() {
            placements.push(placement?);
        }
        placements.sort_by_key(|p| (p.layer, p.z, p.image_id, p.placement_id));
        Ok(placements.into_iter().map(Picture::from).collect())
    }
}

pub(crate) fn pixels(terminal: &Terminal, picture: &Picture) -> Result<Option<Pixels>> {
    let Some(image) = terminal.kitty_graphics()?.image(picture.image) else {
        return Ok(None);
    };
    let data = image.data()?;
    let bgra = match image.format()? {
        ImageFormat::Gray => each(data, |&[gray]| [gray, gray, gray, OPAQUE]),
        ImageFormat::GrayAlpha => each(data, |&[gray, alpha]| [gray, gray, gray, alpha]),
        ImageFormat::Rgb => each(data, |&[r, g, b]| [b, g, r, OPAQUE]),
        ImageFormat::Rgba => each(data, |&[r, g, b, a]| [b, g, r, a]),
        // Ghostty keeps PNG images as pixels.
        _ => return Ok(None),
    };
    Ok(Some(Pixels {
        width: image.width()?,
        height: image.height()?,
        bgra,
    }))
}

/// `to` of each of `data`'s pixels, which take `N` bytes.
fn each<const N: usize>(data: &[u8], to: impl Fn(&[u8; N]) -> [u8; 4]) -> Vec<u8> {
    let (pixels, _) = data.as_chunks::<N>();
    pixels.iter().flat_map(to).collect()
}

#[cfg(test)]
mod tests;
