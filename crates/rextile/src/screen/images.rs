//! Kitty images as VT, which Ghostty's formatter leaves out.

use std::borrow::Cow;
use std::collections::BTreeSet;
use std::io::Write;

use anyhow::Result;
use base64::{Engine, engine::general_purpose::STANDARD};
use ghostty_vt::{
    Terminal,
    kitty::graphics::{Image, ImageFormat, PlacementIteration, PlacementIterator},
    terminal::Mode,
};

use super::{RESTORE_CURSOR, SAVE_CURSOR};

/// Base64 that one Kitty graphics command may carry.
const CHUNK: usize = 4096;
const LEAVE_ORIGIN_MODE: &[u8] = b"\x1b[?6l";

/// Pixel formats of the Kitty graphics protocol.
const RGB: u8 = 24;
const RGBA: u8 = 32;

/// Send the active screen's images and place them where they are, over cells already painted.
///
/// Only placements that start on screen, and those that placeholder cells show.
pub fn write(terminal: &Terminal, out: &mut Vec<u8>) -> Result<()> {
    let graphics = terminal.kitty_graphics()?;
    let mut placements = PlacementIterator::new()?;
    let mut placements = placements.update(&graphics)?;
    let mut sent = BTreeSet::new();
    let mut placed = Vec::new();

    while let Some(placement) = placements.next() {
        let id = placement.image_id()?;
        let Some(image) = graphics.image(id) else {
            continue;
        };
        // Its pixels never arrived.
        if image.data()?.is_empty() {
            continue;
        }

        if !placement.is_virtual()? {
            let Some(at) = placement.viewport_pos(&image, terminal)? else {
                continue;
            };
            if at.row < 0 {
                continue;
            }
            move_to(at.col, at.row, &mut placed)?;
        }
        if sent.insert(id) {
            send(&image, out)?;
        }
        place(placement, &mut placed)?;
    }

    keeping_cursor(terminal, &placed, out)
}

/// Write `output`, which moves the cursor from the screen's top left, and put the cursor back.
fn keeping_cursor(terminal: &Terminal, output: &[u8], out: &mut Vec<u8>) -> Result<()> {
    if output.is_empty() {
        return Ok(());
    }

    // Moving the cursor back would end its wait to wrap, and count from the margins.
    if terminal.is_cursor_pending_wrap()? || terminal.mode(Mode::ORIGIN)? {
        out.extend_from_slice(SAVE_CURSOR);
        out.extend_from_slice(LEAVE_ORIGIN_MODE);
        out.extend_from_slice(output);
        out.extend_from_slice(RESTORE_CURSOR);
        return Ok(());
    }

    out.extend_from_slice(output);
    move_to(
        terminal.cursor_x()?.into(),
        terminal.cursor_y()?.into(),
        out,
    )
}

fn move_to(column: i32, row: i32, out: &mut Vec<u8>) -> Result<()> {
    write!(out, "\x1b[{};{}H", row + 1, column + 1)?;
    Ok(())
}

/// Send the image's pixels, without showing them.
fn send(image: &Image, out: &mut Vec<u8>) -> Result<()> {
    let (format, pixels) = sendable(image.format()?, image.data()?);
    let (id, width, height) = (image.id()?, image.width()?, image.height()?);
    write!(out, "\x1b_Ga=t,q=2,i={id},f={format},s={width},v={height},")?;

    let encoded = STANDARD.encode(pixels);
    let mut chunks = encoded.as_bytes().chunks(CHUNK).peekable();
    while let Some(chunk) = chunks.next() {
        let last = chunks.peek().is_none();
        write!(out, "m={};", u8::from(!last))?;
        out.extend_from_slice(chunk);
        out.extend_from_slice(b"\x1b\\");
        if !last {
            out.extend_from_slice(b"\x1b_Gq=2,");
        }
    }
    Ok(())
}

/// The pixels in a format the protocol has, which excludes grayscale. Ghostty keeps no PNG.
fn sendable(format: ImageFormat, pixels: &[u8]) -> (u8, Cow<'_, [u8]>) {
    match format {
        ImageFormat::Gray => {
            let rgb = pixels.iter().flat_map(|&gray| [gray; 3]).collect();
            (RGB, Cow::Owned(rgb))
        }
        ImageFormat::GrayAlpha => {
            let (pairs, _) = pixels.as_chunks::<2>();
            let expand = |&[gray, alpha]: &[u8; 2]| [gray, gray, gray, alpha];
            let rgba = pairs.iter().flat_map(expand).collect();
            (RGBA, Cow::Owned(rgba))
        }
        ImageFormat::Rgb => (RGB, Cow::Borrowed(pixels)),
        _ => (RGBA, Cow::Borrowed(pixels)),
    }
}

/// Place the image at the cursor, which stays, or have placeholder cells show it.
fn place(placement: &PlacementIteration, out: &mut Vec<u8>) -> Result<()> {
    write!(
        out,
        "\x1b_Ga=p,q=2,C=1,U={},i={},p={},c={},r={},x={},y={},w={},h={},X={},Y={},z={}\x1b\\",
        u8::from(placement.is_virtual()?),
        placement.image_id()?,
        placement.placement_id()?,
        placement.columns()?,
        placement.rows()?,
        placement.source_x()?,
        placement.source_y()?,
        placement.source_width()?,
        placement.source_height()?,
        placement.x_offset()?,
        placement.y_offset()?,
        placement.z()?,
    )?;
    Ok(())
}
