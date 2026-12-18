//! The data stream's binary handshake: HELLO or RESUME from us, WELCOME or REJECT back.

use std::time::Duration;

use anyhow::{Result, bail};

const HELLO: u8 = 0x01;
const RESUME: u8 = 0x02;
const WELCOME: u8 = 0x81;
const REJECT: u8 = 0x82;

const WELCOME_LEN: usize = 32;
const REJECT_LEN: usize = 2;
const TOKEN_LEN: usize = 16;

/// A `data.connect` ticket, decoded.
pub type Ticket = [u8; TOKEN_LEN];

/// Resumes a dropped stream. Each WELCOME brings a new one.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Token(pub [u8; TOKEN_LEN]);

#[derive(Debug, PartialEq)]
pub struct Welcome {
    pub token: Token,
    /// How long the server keeps a dropped stream for a resume.
    pub keep: Duration,
    /// Marks Rex's own messages in the stream.
    pub nonce: u64,
}

/// Why the server refused a handshake.
#[derive(Debug, PartialEq)]
pub enum Reject {
    /// The ticket or token is unknown, expired, used or someone else's.
    Unknown,
    /// We already hold this block's stream.
    AlreadyConnected,
    /// The block closed, or a RESUME counted too few bytes.
    Unavailable,
    Limit,
    /// Malformed or late, or a RESUME counted too many bytes.
    Malformed,
    ServerFailed,
    WrongSubprotocol,
    Other(u8),
}

#[derive(Debug, PartialEq)]
pub enum Answer {
    Welcome(Welcome),
    Reject(Reject),
}

pub fn hello(ticket: &Ticket) -> Vec<u8> {
    [&[HELLO][..], ticket].concat()
}

/// Continue a stream after `received` stream bytes.
pub fn resume(token: &Token, received: u64) -> Vec<u8> {
    [&[RESUME][..], &token.0, &received.to_le_bytes()].concat()
}

/// The server's answer to a HELLO or RESUME.
pub fn answer(message: &[u8]) -> Result<Answer> {
    match (message.first(), message.len()) {
        (Some(&WELCOME), WELCOME_LEN) => Ok(Answer::Welcome(welcome(message))),
        (Some(&REJECT), REJECT_LEN) => Ok(Answer::Reject(reject(message[1]))),
        _ => bail!("unexpected handshake answer of {} bytes", message.len()),
    }
}

/// Layout: tag, token, 3 zero bytes, keep in ms (u32 LE), nonce (u64 LE).
fn welcome(message: &[u8]) -> Welcome {
    const TOKEN: std::ops::Range<usize> = 1..1 + TOKEN_LEN;
    const KEEP_MS: std::ops::Range<usize> = 20..24;
    const NONCE: std::ops::Range<usize> = 24..WELCOME_LEN;

    let keep_ms = u32::from_le_bytes(message[KEEP_MS].try_into().expect("4 bytes"));
    Welcome {
        token: Token(message[TOKEN].try_into().expect("16 bytes")),
        keep: Duration::from_millis(keep_ms.into()),
        nonce: u64::from_le_bytes(message[NONCE].try_into().expect("8 bytes")),
    }
}

fn reject(reason: u8) -> Reject {
    match reason {
        0x01 => Reject::Unknown,
        0x02 => Reject::AlreadyConnected,
        0x03 => Reject::Unavailable,
        0x04 => Reject::Limit,
        0x05 => Reject::Malformed,
        0x06 => Reject::ServerFailed,
        0x07 => Reject::WrongSubprotocol,
        other => Reject::Other(other),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hegel::generators::{binary, integers};

    #[test]
    fn hello_is_tag_then_ticket() {
        let ticket = [7; TOKEN_LEN];
        assert_eq!(hello(&ticket), [&[HELLO][..], &ticket].concat());
    }

    #[test]
    fn resume_is_tag_token_then_count() {
        let token = Token([9; TOKEN_LEN]);
        let count = 0x0102_0304_0506_0708u64;
        let expected = [&[RESUME][..], &token.0, &[8, 7, 6, 5, 4, 3, 2, 1]].concat();
        assert_eq!(resume(&token, count), expected);
    }

    /// A WELCOME laid out as the protocol guide describes reads back as its fields.
    #[hegel::test]
    fn answer_reads_welcome(tc: hegel::TestCase) {
        let token: Vec<u8> = tc.draw(binary().min_size(TOKEN_LEN).max_size(TOKEN_LEN));
        let keep_ms = tc.draw(integers::<u32>());
        let nonce = tc.draw(integers::<u64>().min_value(1));
        let message = [
            &[WELCOME][..],
            &token,
            &[0, 0, 0],
            &keep_ms.to_le_bytes(),
            &nonce.to_le_bytes(),
        ]
        .concat();

        let expected = Welcome {
            token: Token(token.try_into().unwrap()),
            keep: Duration::from_millis(keep_ms.into()),
            nonce,
        };
        assert_eq!(answer(&message).unwrap(), Answer::Welcome(expected));
    }

    #[test]
    fn answer_reads_reject_reasons() {
        let reasons = [
            (0x01, Reject::Unknown),
            (0x02, Reject::AlreadyConnected),
            (0x03, Reject::Unavailable),
            (0x04, Reject::Limit),
            (0x05, Reject::Malformed),
            (0x06, Reject::ServerFailed),
            (0x07, Reject::WrongSubprotocol),
            (0x99, Reject::Other(0x99)),
        ];
        for (code, reason) in reasons {
            assert_eq!(answer(&[REJECT, code]).unwrap(), Answer::Reject(reason));
        }
    }

    /// Anything but a 32-byte WELCOME or a 2-byte REJECT is an error.
    #[hegel::test]
    fn answer_refuses_other_messages(tc: hegel::TestCase) {
        let message = tc.draw(binary().max_size(40));
        let welcome = message.len() == WELCOME_LEN && message[0] == WELCOME;
        let reject = message.len() == REJECT_LEN && message[0] == REJECT;
        tc.assume(!welcome && !reject);

        assert!(answer(&message).is_err());
    }
}
