//! Minimal reader for solid-LZMA NSIS 3 installers, which is how GG ships.
//!
//! After the executable stub comes a small "first header" and then one LZMA
//! stream holding `[len][script header]` followed by `[len][file]` blocks. The
//! script's "extract file" instructions map file names to block offsets.

use std::collections::BTreeMap;
use std::fs::File;
use std::io::{BufReader, Read, Seek, SeekFrom};
use std::path::Path;

use lzma_rust2::LzmaReader;

use super::{ExtractError, RawFiles};

const SIGNATURE: &[u8] = b"\xef\xbe\xad\xdeNullsoftInst";
/// The stub is tiny; the signature never sits far into the file.
const SEARCH_LIMIT: u64 = 4 << 20;
const MAX_HEADER: usize = 64 << 20;
const MAX_FILE: usize = 128 << 20;
const MAX_DICT: u32 = 256 << 20;

const ENTRY_SIZE: usize = 28;
const OP_EXTRACT_FILE: u32 = 20;
const BLOCK_ENTRIES: usize = 2;
const BLOCK_STRINGS: usize = 3;

fn bad(msg: impl ToString) -> ExtractError {
    ExtractError::BadInstaller(msg.to_string())
}

pub fn read(path: &Path) -> Result<RawFiles, ExtractError> {
    let io = |source| ExtractError::Io { path: path.to_owned(), source };
    let mut file = File::open(path).map_err(io)?;
    let mut head = Vec::new();
    file.by_ref().take(SEARCH_LIMIT).read_to_end(&mut head).map_err(io)?;
    let sig = head.windows(SIGNATURE.len()).position(|w| w == SIGNATURE).ok_or_else(|| bad("no NSIS header"))?;

    // Signature, header length, archive length, then the LZMA properties.
    let props = sig + SIGNATURE.len() + 8;
    let header_len = u32_at(&head, props - 8).ok_or_else(|| bad("truncated"))? as usize;
    let lzma_props = *head.get(props).ok_or_else(|| bad("truncated"))?;
    let dict = u32_at(&head, props + 1).ok_or_else(|| bad("truncated"))?;
    if header_len > MAX_HEADER || dict > MAX_DICT {
        return Err(bad("unreasonable sizes"));
    }
    file.seek(SeekFrom::Start(props as u64 + 5)).map_err(io)?;
    let stream = LzmaReader::new_with_props(BufReader::new(file), u64::MAX, lzma_props, dict, None).map_err(bad)?;
    read_stream(stream, header_len)
}

fn read_stream(mut stream: impl Read, header_len: usize) -> Result<RawFiles, ExtractError> {
    if read_len(&mut stream)? != header_len {
        return Err(bad("unsupported compression layout"));
    }
    let header = read_block(&mut stream, header_len)?;
    let wanted = file_table(&header).ok_or_else(|| bad("unreadable script header"))?;

    // The stream only goes forward, so visit the files in storage order.
    let mut raw = RawFiles::default();
    let mut pos = 0u64;
    for (offset, name) in wanted {
        let Some(gap) = offset.checked_sub(pos) else { return Err(bad("overlapping files")) };
        let skipped = std::io::copy(&mut stream.by_ref().take(gap), &mut std::io::sink()).map_err(bad)?;
        if skipped != gap {
            return Err(bad("truncated"));
        }
        let len = read_len(&mut stream)?;
        if len > MAX_FILE {
            return Err(bad("unreasonable file size"));
        }
        raw.add(&name, read_block(&mut stream, len)?);
        pos = offset + 4 + len as u64;
    }
    Ok(raw)
}

/// Offsets and names of the files we care about.
fn file_table(header: &[u8]) -> Option<BTreeMap<u64, String>> {
    // Flags, then (offset, count) per block.
    let block = |i: usize| Some((u32_at(header, 4 + i * 8)? as usize, u32_at(header, 8 + i * 8)? as usize));
    let (entries, count) = block(BLOCK_ENTRIES)?;
    let (strings, _) = block(BLOCK_STRINGS)?;
    let mut files = BTreeMap::new();
    for i in 0..count {
        let entry = entries.checked_add(i.checked_mul(ENTRY_SIZE)?)?;
        if u32_at(header, entry)? != OP_EXTRACT_FILE {
            continue;
        }
        let name = utf16_at(header, strings.checked_add(u32_at(header, entry + 8)? as usize * 2)?)?;
        let name = name.rsplit('\\').next().unwrap_or_default();
        if RawFiles::wants(name) {
            files.insert(u64::from(u32_at(header, entry + 12)?), name.to_owned());
        }
    }
    Some(files)
}

fn u32_at(data: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(data.get(at..at.checked_add(4)?)?.try_into().ok()?))
}

fn utf16_at(data: &[u8], at: usize) -> Option<String> {
    let units = data.get(at..)?.as_chunks().0.iter().map(|&c| u16::from_le_bytes(c));
    Some(char::decode_utf16(units.take_while(|&u| u != 0)).map(|c| c.unwrap_or('\u{fffd}')).collect())
}

fn read_len(stream: &mut impl Read) -> Result<usize, ExtractError> {
    let mut len = [0; 4];
    stream.read_exact(&mut len).map_err(bad)?;
    // The top bit marks individually compressed blocks, which solid archives lack.
    let len = u32::from_le_bytes(len);
    if len >> 31 != 0 { Err(bad("unsupported compression layout")) } else { Ok(len as usize) }
}

fn read_block(stream: &mut impl Read, len: usize) -> Result<Vec<u8>, ExtractError> {
    let mut data = vec![0; len];
    stream.read_exact(&mut data).map_err(bad)?;
    Ok(data)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn script(files: &[(&str, u32)]) -> Vec<u8> {
        let entries_at = 4 + 8 * 8;
        let strings_at = entries_at + files.len() * ENTRY_SIZE;
        let mut strings: Vec<u16> = vec![0];
        let mut entries = Vec::new();
        for (name, offset) in files {
            for v in [OP_EXTRACT_FILE, 0, strings.len() as u32, *offset, 0, 0, 0] {
                entries.extend(v.to_le_bytes());
            }
            strings.extend(name.encode_utf16().chain([0]));
        }
        let mut header = vec![0; entries_at];
        header[4 + 16..][..4].copy_from_slice(&(entries_at as u32).to_le_bytes());
        header[8 + 16..][..4].copy_from_slice(&(files.len() as u32).to_le_bytes());
        header[4 + 24..][..4].copy_from_slice(&(strings_at as u32).to_le_bytes());
        header.extend(entries);
        header.extend(strings.iter().flat_map(|u| u.to_le_bytes()));
        header
    }

    fn block(data: &[u8]) -> Vec<u8> {
        [&(data.len() as u32).to_le_bytes(), data].concat()
    }

    #[test]
    fn picks_wanted_files_out_of_the_stream() {
        let header = script(&[("SteelSeriesEngine.exe", 16), ("readme.txt", 0), ("demo.edevice", 9)]);
        let stream = [block(&header), block(b"hello"), block(b"abc"), block(b"MZ")].concat();
        let raw = read_stream(&stream[..], header.len()).unwrap();
        assert_eq!(raw.engine.as_deref(), Some(&b"MZ"[..]));
        assert_eq!(raw.specs["demo"], b"abc");
        assert_eq!(raw.specs.len(), 1);
    }

    #[test]
    fn truncated_stream_is_an_error() {
        let header = script(&[("demo.edevice", 500)]);
        assert!(read_stream(&block(&header)[..], header.len()).is_err());
    }
}
