//! The images a window has ready to draw.

use std::{collections::HashMap, sync::Arc};

use anyhow::{Context, Result};
use gpui::{RenderImage, Window};
use image::{Frame, RgbaImage};
use rextile_vt::{
    grid::Grid,
    picture::{Picture, Pixels},
};

/// An image's number, and what tells its pixels from the ones it had before.
type Key = (u32, u64);

/// Images on the graphics card, from when they are first on screen until they aren't.
#[derive(Default)]
pub struct Gallery(HashMap<Key, Arc<RenderImage>>);

impl Gallery {
    /// Have ready the images of `pictures`, and no others.
    pub fn hang(&mut self, pictures: &[Picture], grid: &Grid, window: &mut Window) -> Result<()> {
        let gone = self
            .0
            .extract_if(|key, _| !pictures.iter().any(|picture| key == &of(picture)));
        for (_, image) in gone {
            window.drop_image(image)?;
        }

        for picture in pictures {
            if self.0.contains_key(&of(picture)) {
                continue;
            }
            let Some(pixels) = grid.pixels(picture)? else {
                continue;
            };
            self.0.insert(of(picture), Arc::new(image(pixels)?));
        }
        Ok(())
    }

    pub fn image(&self, picture: &Picture) -> Option<Arc<RenderImage>> {
        self.0.get(&of(picture)).cloned()
    }
}

fn of(picture: &Picture) -> Key {
    (picture.image, picture.generation)
}

fn image(pixels: Pixels) -> Result<RenderImage> {
    // By its type it has red first, but gpui wants blue first in it.
    let buffer = RgbaImage::from_raw(pixels.width, pixels.height, pixels.bgra)
        .context("a picture lacks pixels")?;
    Ok(RenderImage::new(vec![Frame::new(buffer)]))
}
