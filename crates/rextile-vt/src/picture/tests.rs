use std::time::Duration;

use base64::{Engine, engine::general_purpose::STANDARD};
use ghostty_vt::terminal::Options;
use hegel::generators::{integers, sampled_from, vecs};

use super::*;
use crate::grid::{Focus, Frame, Grid, RgbColor, Size, Theme};

const CELL: (u32, u32) = (8, 16);
const COLUMNS: u16 = 20;
const ROWS: u16 = 6;
const BLACK: RgbColor = RgbColor { r: 0, g: 0, b: 0 };
/// Base64 that one command may carry.
const CHUNK: usize = 4096;
const RGB: u8 = 24;
const RGBA: u8 = 32;
const PNG: u8 = 100;

fn grid(output: &[u8]) -> Grid {
    let options = Options {
        cols: COLUMNS,
        rows: ROWS,
        ..Options::default()
    };
    let theme = Theme {
        text: BLACK,
        background: BLACK,
        selection: BLACK,
    };
    let mut grid = Grid::new(Terminal::new(options).unwrap(), theme).unwrap();
    let size = Size {
        columns: COLUMNS,
        rows: ROWS,
        cell: CELL,
    };
    grid.resize(size).unwrap();
    grid.write(output);
    grid
}

fn frame(output: &[u8]) -> Frame {
    grid(output).frame(Focus::Here).unwrap().clone()
}

/// `vt` that sends an image, and does `action` with it.
fn send(action: &str, format: u8, (width, height): (u32, u32), data: &[u8]) -> Vec<u8> {
    let encoded = STANDARD.encode(data);
    let mut chunks = encoded.as_bytes().chunks(CHUNK).peekable();
    let mut vt = format!("\x1b_G{action},q=2,f={format},s={width},v={height},").into_bytes();
    while let Some(chunk) = chunks.next() {
        let more = u8::from(chunks.peek().is_some());
        vt.extend(format!("m={more};").bytes());
        vt.extend(chunk);
        vt.extend(b"\x1b\\");
        if more == 1 {
            vt.extend(b"\x1b_G");
        }
    }
    vt
}

fn only(grid: &mut Grid) -> Picture {
    let frame = grid.frame(Focus::Here).unwrap();
    let [picture] = frame.pictures[..] else {
        panic!("{:?}", frame.pictures);
    };
    picture
}

#[test]
fn a_picture_is_where_the_cursor_was() {
    let image = send("a=T,i=1", RGB, (16, 32), &[9; 16 * 32 * 3]);
    let mut grid = grid(&[b"a\r\nbc", &image[..]].concat());
    let picture = only(&mut grid);
    assert_eq!(picture.cell, (2, 1));
    assert_eq!(picture.size, (16, 32));
    assert_eq!(picture.piece, (16, 32));
    assert_eq!(picture.layer, Layer::AboveText);
}

#[test]
fn a_picture_scrolls_with_the_text() {
    let image = send("a=T,i=1", RGB, (8, 64), &[9; 8 * 64 * 3]);
    let mut grid = grid(&[&image[..], b"\r\n\n\n\n"].concat());
    let (_, row) = only(&mut grid).cell;
    assert!(row < 0, "at {row}");
}

/// As Rex's file viewer shows pictures: cells that name the image by their color.
#[test]
fn placeholders_show_a_picture_instead_of_text() {
    let image = send("a=T,U=1,c=2,r=2,i=7", RGB, (16, 32), &[9; 16 * 32 * 3]);
    let cells = "\x1b[38;5;7m\u{10eeee}\u{305}\u{305}\u{10eeee}\r\n\u{10eeee}\u{30d}\u{305}\u{10eeee}\x1b[m";
    let frame = frame(&[&image[..], cells.as_bytes()].concat());

    assert!(frame.rows.iter().all(|row| row.words.is_empty()));
    let area: u32 = frame.pictures.iter().map(|p| p.piece.0 * p.piece.1).sum();
    assert_eq!(area, 16 * 32, "{:?}", frame.pictures);
}

#[test]
fn pictures_are_in_drawing_order() {
    let image = send("a=t,i=1", RGB, (8, 16), &[9; 8 * 16 * 3]);
    let place = |z: i32| {
        format!(
            "\x1b_Ga=p,i=1,p={},z={z},q=2\x1b\\",
            z.unsigned_abs() % 97 + 1
        )
    };
    let output = [
        &image[..],
        place(5).as_bytes(),
        place(-3).as_bytes(),
        place(1).as_bytes(),
        place(i32::MIN + 1).as_bytes(),
    ]
    .concat();
    let layers = frame(&output)
        .pictures
        .iter()
        .map(|p| p.layer)
        .collect::<Vec<_>>();
    assert_eq!(
        layers,
        [
            Layer::BelowBackground,
            Layer::BelowText,
            Layer::AboveText,
            Layer::AboveText
        ]
    );
}

#[hegel::test]
fn pixels_come_out_as_sent(tc: hegel::TestCase) {
    let side = || integers::<u32>().min_value(1).max_value(60);
    let (width, height) = (tc.draw(side()), tc.draw(side()));
    let (format, channels) = tc.draw(sampled_from(vec![(RGB, 3), (RGBA, 4)]));
    let seed = tc.draw(vecs(integers::<u8>()).min_size(1).max_size(50));
    let len = (width * height) as usize * channels;
    let sent = seed.into_iter().cycle().take(len).collect::<Vec<_>>();

    let mut grid = grid(&send("a=T,i=1", format, (width, height), &sent));
    let picture = only(&mut grid);
    let pixels = grid.pixels(&picture).unwrap().unwrap();

    assert_eq!((pixels.width, pixels.height), (width, height));
    assert_eq!(pixels.bgra.len(), (width * height * 4) as usize);
    for (sent, shown) in sent.chunks(channels).zip(pixels.bgra.chunks(4)) {
        let alpha = sent.get(3).copied().unwrap_or(OPAQUE);
        assert_eq!(shown, [sent[2], sent[1], sent[0], alpha]);
    }
}

/// Of each kind of color a PNG can have.
#[test]
fn png_pictures_are_shown() {
    use png::ColorType::{Grayscale, GrayscaleAlpha, Indexed, Rgb, Rgba};
    for (color, data, expected) in [
        (Rgb, &[1, 2, 3][..], [3, 2, 1, 255]),
        (Rgba, &[1, 2, 3, 4], [3, 2, 1, 4]),
        (Grayscale, &[7], [7, 7, 7, 255]),
        (GrayscaleAlpha, &[7, 8], [7, 7, 7, 8]),
        (Indexed, &[0], [3, 2, 1, 255]),
    ] {
        let mut file = Vec::new();
        let mut encoder = png::Encoder::new(&mut file, 1, 1);
        encoder.set_color(color);
        if color == Indexed {
            encoder.set_palette(&[1, 2, 3][..]);
        }
        let mut writer = encoder.write_header().unwrap();
        writer.write_image_data(data).unwrap();
        writer.finish().unwrap();

        let mut grid = grid(&send("a=T,i=1", PNG, (1, 1), &file));
        let shown = grid.frame(Focus::Here).unwrap().pictures.clone();
        assert_eq!(shown.len(), 1, "{color:?}");
        let pixels = grid.pixels(&shown[0]).unwrap().unwrap();
        assert_eq!(pixels.bgra, expected, "{color:?}");
    }
}

/// It would take all memory.
#[test]
fn a_png_that_claims_to_be_huge_is_left_out() {
    let mut file = Vec::new();
    let mut encoder = png::Encoder::new(&mut file, 200_000, 200_000);
    encoder.set_color(png::ColorType::Rgba);
    let mut writer = encoder.write_header().unwrap();
    writer.write_chunk(png::chunk::IDAT, &[]).unwrap();
    drop(writer);
    assert!(decode(&file).unwrap_err().to_string().contains("too big"));
    assert_eq!(frame(&send("a=T,i=1", PNG, (1, 1), &file)).pictures, []);
}

#[hegel::test]
fn damaged_pngs_do_no_harm(tc: hegel::TestCase) {
    let mut file = Vec::new();
    let mut writer = png::Encoder::new(&mut file, 2, 2).write_header().unwrap();
    writer.write_image_data(&[1, 2, 3, 4]).unwrap();
    writer.finish().unwrap();

    let at = tc.draw(integers::<usize>().max_value(file.len() - 1));
    file[at] = tc.draw(integers::<u8>());
    file.truncate(tc.draw(integers::<usize>().max_value(file.len())));
    frame(&send("a=T,i=1", PNG, (2, 2), &file));
}

/// More than the 10 MB that Ghostty's library keeps by default, on either screen.
#[test]
fn a_big_picture_is_shown() {
    let (width, height) = (2560, 1440);
    let data = vec![9; (width * height * 4) as usize];
    let image = send("a=T,i=1", RGBA, (width, height), &data);
    for screen in ["", "\x1b[?1049h"] {
        only(&mut grid(&[screen.as_bytes(), &image].concat()));
    }
}

/// A program elsewhere must not have this machine's files read.
#[test]
fn files_of_this_machine_are_not_read() {
    let path = std::env::temp_dir().join(format!("tty-graphics-protocol-{}", std::process::id()));
    std::fs::write(&path, [9; 8 * 16 * 3]).unwrap();
    let name = STANDARD.encode(path.to_str().unwrap());
    let shown = ["f", "t"].map(|medium| {
        let vt = format!("\x1b_Ga=T,i=1,q=2,f=24,s=8,v=16,t={medium};{name}\x1b\\");
        frame(vt.as_bytes()).pictures
    });
    std::fs::remove_file(&path).unwrap();
    assert_eq!(shown, [vec![], vec![]]);
}

#[test]
fn an_animation_moves_on() {
    let still = send("a=T,i=1", RGB, (1, 1), &[1, 1, 1]);
    let next = send("a=f,i=1,z=40", RGB, (1, 1), &[2, 2, 2]);
    let run = b"\x1b_Ga=a,i=1,r=1,z=40,s=3,v=1,q=2\x1b\\";
    let mut grid = grid(&[&still[..], &next, run].concat());

    let first = only(&mut grid);
    let mut due = grid.play(Duration::ZERO).unwrap().expect("it plays");
    due = grid.play(due).unwrap().expect("it goes on");
    assert!(due > Duration::ZERO);
    let second = only(&mut grid);
    assert_ne!(first.generation, second.generation);
    assert_eq!(
        grid.pixels(&second).unwrap().unwrap().bgra,
        [2, 2, 2, OPAQUE]
    );
}
