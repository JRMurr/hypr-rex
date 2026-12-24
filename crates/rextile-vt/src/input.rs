//! What is typed or pasted, as programs take it.

use anyhow::Result;
use ghostty_vt::paste;

/// `text` as a paste, for a program that asks for pastes to be marked.
pub fn marked(text: &str) -> Result<Vec<u8>> {
    let mut data = text.as_bytes().to_vec();
    let mut out = vec![0; data.len() + MARKS];
    let len = paste::encode(&mut data, true, &mut out)?;
    out.truncate(len);
    Ok(out)
}

/// The length of what goes around a paste.
const MARKS: usize = "\x1b[200~\x1b[201~".len();

/// Turns stdin bytes into text, holding back a character split across reads.
#[derive(Default)]
pub struct Utf8Chunks {
    held: Vec<u8>,
}

impl Utf8Chunks {
    /// The text `bytes` completes. Invalid bytes become U+FFFD, as in `from_utf8_lossy`.
    pub fn push(&mut self, bytes: &[u8]) -> String {
        self.held.extend_from_slice(bytes);
        let mut text = String::new();
        let mut rest = self.held.as_slice();

        loop {
            match std::str::from_utf8(rest) {
                Ok(valid) => {
                    text.push_str(valid);
                    rest = &[];
                    break;
                }
                Err(err) => {
                    let (valid, after) = rest.split_at(err.valid_up_to());
                    text.push_str(std::str::from_utf8(valid).expect("checked valid"));

                    // A character still arriving: hold it.
                    let Some(invalid) = err.error_len() else {
                        rest = after;
                        break;
                    };
                    text.push(char::REPLACEMENT_CHARACTER);
                    rest = &after[invalid..];
                }
            }
        }

        self.held = rest.to_vec();
        text
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hegel::generators::{binary, integers, text, vecs};

    /// Cut anywhere, a byte stream decodes as it would in one piece, once a byte that can't
    /// continue a character settles the end.
    #[hegel::test]
    fn push_decodes_like_one_piece(tc: hegel::TestCase) {
        const SETTLES: &[u8] = b"!";

        let bytes = if tc.draw(hegel::generators::booleans()) {
            tc.draw(text().max_size(20)).into_bytes()
        } else {
            tc.draw(binary().max_size(30))
        };
        let stream = [bytes.as_slice(), SETTLES].concat();

        let mut cuts: Vec<usize> =
            tc.draw(vecs(integers::<usize>().max_value(stream.len())).max_size(8));
        cuts.extend([0, stream.len()]);
        cuts.sort();

        let mut chunks = Utf8Chunks::default();
        let decoded: String = cuts
            .windows(2)
            .map(|w| chunks.push(&stream[w[0]..w[1]]))
            .collect();
        assert_eq!(decoded, String::from_utf8_lossy(&stream));
    }
}
