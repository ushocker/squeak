//! Just enough OpenPGP (RFC 4880) to open a passphrase-protected message:
//! AES-128 with an iterated, salted SHA-256 key and an integrity check.

use std::io::Read;

use aes::Aes128;
use aes::cipher::{BlockCipherEncrypt, KeyInit};
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use sha1::Sha1;
use sha2::{Digest, Sha256};

const TAG_SESSION_KEY: u8 = 3;
const TAG_COMPRESSED: u8 = 8;
const TAG_LITERAL: u8 = 11;
const TAG_ENCRYPTED: u8 = 18;
const BLOCK: usize = 16;
const MAX_PLAINTEXT: u64 = 64 << 20;

type Result<T> = std::result::Result<T, String>;

pub fn decrypt_armored(armored: &[u8], passphrase: &[u8]) -> Result<String> {
    let message = dearmor(armored)?;
    let mut rest = &message[..];
    let mut key = None;
    while !rest.is_empty() {
        let (tag, body) = next_packet(&mut rest)?;
        match (tag, key) {
            (TAG_SESSION_KEY, _) => key = Some(derive_key(&body, passphrase)?),
            (TAG_ENCRYPTED, Some(key)) => return literal_text(&decrypt(&body, &key)?),
            _ => {}
        }
    }
    Err("no encrypted data".into())
}

fn dearmor(armored: &[u8]) -> Result<Vec<u8>> {
    let text = std::str::from_utf8(armored).map_err(|_| "not text")?;
    let body: String = text
        .lines()
        .map(str::trim)
        .skip_while(|l| !l.starts_with("-----BEGIN"))
        .skip(1)
        // Headers look like "Key: value"; the checksum line starts with '='.
        .filter(|l| !l.contains(':'))
        .take_while(|l| !l.starts_with('=') && !l.starts_with("-----END"))
        .collect();
    STANDARD.decode(body).map_err(|e| e.to_string())
}

fn take<'a>(data: &mut &'a [u8], len: usize) -> Result<&'a [u8]> {
    let (head, tail) = data.split_at_checked(len).ok_or("truncated packet")?;
    *data = tail;
    Ok(head)
}

fn next_packet(data: &mut &[u8]) -> Result<(u8, Vec<u8>)> {
    let tag = take(data, 1)?[0];
    if tag & 0xc0 == 0x80 {
        // Old-style header: the low bits say how the length is stored.
        let len = match tag & 3 {
            3 => data.len(),
            size => take(data, 1 << size)?.iter().fold(0, |n, &b| n << 8 | usize::from(b)),
        };
        return Ok(((tag >> 2) & 15, take(data, len)?.to_vec()));
    }
    if tag & 0xc0 != 0xc0 {
        return Err("not an OpenPGP packet".into());
    }
    let mut body = Vec::new();
    loop {
        let first = take(data, 1)?[0];
        let (len, partial) = match first {
            0..192 => (usize::from(first), false),
            192..224 => (((usize::from(first) - 192) << 8) + usize::from(take(data, 1)?[0]) + 192, false),
            224..255 => (1 << (first & 0x1f), true),
            255 => (u32::from_be_bytes(take(data, 4)?.try_into().unwrap()) as usize, false),
        };
        body.extend(take(data, len)?);
        if !partial {
            return Ok((tag & 0x3f, body));
        }
    }
}

fn derive_key(body: &[u8], passphrase: &[u8]) -> Result<[u8; 16]> {
    // Version 4, AES-128, iterated and salted, SHA-256, salt, count.
    let Some(([4, 7, 3, 8, salt @ .., count], wrapped)) = body.split_at_checked(13) else {
        return Err("unsupported key packet".into());
    };
    let count = (16 + usize::from(count & 15)) << ((count >> 4) + 6);
    let seed = [salt, passphrase].concat();
    let bytes: Vec<u8> = seed.iter().copied().cycle().take(count.max(seed.len())).collect();
    let key = Sha256::digest(bytes)[..16].try_into().unwrap();
    if wrapped.is_empty() {
        return Ok(key);
    }
    // The passphrase protects a random session key, stored after its cipher ID.
    match cfb(wrapped, &key).split_first() {
        Some((7, session)) => session.try_into().map_err(|_| "unsupported session key".into()),
        _ => Err("wrong passphrase".into()),
    }
}

/// AES-128 in CFB mode with a zero IV.
fn cfb(data: &[u8], key: &[u8; 16]) -> Vec<u8> {
    let cipher = Aes128::new(key.into());
    let mut previous = [0u8; BLOCK];
    let mut plain = Vec::with_capacity(data.len());
    for chunk in data.chunks(BLOCK) {
        let mut stream = previous.into();
        cipher.encrypt_block(&mut stream);
        plain.extend(chunk.iter().zip(stream.iter()).map(|(a, b)| a ^ b));
        previous[..chunk.len()].copy_from_slice(chunk);
    }
    plain
}

/// Decrypts the message body and checks its prefix and SHA-1 digest.
fn decrypt(body: &[u8], key: &[u8; 16]) -> Result<Vec<u8>> {
    let [1, data @ ..] = body else { return Err("unsupported encryption".into()) };
    let plain = cfb(data, key);
    // 18 bytes of prefix, the message, then a 22-byte integrity packet.
    if plain.len() < 40 || plain[14..16] != plain[16..18] {
        return Err("wrong passphrase".into());
    }
    let (signed, digest) = plain.split_at(plain.len() - 20);
    if Sha1::digest(signed)[..] != *digest {
        return Err("corrupted data".into());
    }
    Ok(signed[BLOCK + 2..signed.len() - 2].to_vec())
}

fn literal_text(mut data: &[u8]) -> Result<String> {
    let (tag, body) = next_packet(&mut data)?;
    match tag {
        TAG_COMPRESSED => literal_text(&inflate(&body)?),
        TAG_LITERAL => {
            let mut rest = &body[..];
            take(&mut rest, 1)?; // format
            let name = take(&mut rest, 1)?[0];
            take(&mut rest, usize::from(name) + 4)?; // file name and date
            String::from_utf8(rest.to_vec()).map_err(|_| "not text".into())
        }
        _ => Err("unexpected packet".into()),
    }
}

fn inflate(body: &[u8]) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    let result = match body {
        [0, rest @ ..] => rest.take(MAX_PLAINTEXT).read_to_end(&mut out),
        [1, rest @ ..] => flate2::read::DeflateDecoder::new(rest).take(MAX_PLAINTEXT).read_to_end(&mut out),
        [2, rest @ ..] => flate2::read::ZlibDecoder::new(rest).take(MAX_PLAINTEXT).read_to_end(&mut out),
        _ => return Err("unsupported compression".into()),
    };
    result.map(|_| out).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    // Made with: gpg --symmetric --cipher-algo AES128 --s2k-digest-algo SHA256
    const MESSAGE: &str = include_str!("testdata/hello.asc");

    #[test]
    fn opens_a_gpg_message() {
        assert_eq!(decrypt_armored(MESSAGE.as_bytes(), b"squeak").unwrap(), "hello mouse\n");
    }

    #[test]
    fn unwraps_a_session_key() {
        // Wrap a known key the way OpenPGP does, using CFB encryption.
        let header = [&[4, 7, 3, 8][..], b"saltsalt", &[0x60]].concat();
        let outer = derive_key(&header, b"pw").unwrap();
        let plain = [&[7][..], &[9; 16]].concat();
        let cipher = Aes128::new((&outer).into());
        let mut wrapped = Vec::new();
        let mut previous = [0u8; BLOCK];
        for chunk in plain.chunks(BLOCK) {
            let mut stream = previous.into();
            cipher.encrypt_block(&mut stream);
            let start = wrapped.len();
            wrapped.extend(chunk.iter().zip(stream.iter()).map(|(a, b)| a ^ b));
            previous[..chunk.len()].copy_from_slice(&wrapped[start..]);
        }
        let packet = [header, wrapped].concat();
        assert_eq!(derive_key(&packet, b"pw").unwrap(), [9; 16]);
    }

    #[test]
    fn rejects_wrong_passphrase_and_garbage() {
        assert!(decrypt_armored(MESSAGE.as_bytes(), b"nope").is_err());
        assert!(decrypt_armored(b"", b"x").is_err());
        assert!(decrypt_armored(b"-----BEGIN X-----\n\n////\n", b"x").is_err());
    }
}
