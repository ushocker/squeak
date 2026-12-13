//! Finds the spec passphrase inside the user's own engine executable.
//!
//! The engine is a Go program, so its function table survives stripping. We
//! look up the callback that hands the passphrase to the OpenPGP reader; it
//! joins two string constants, and we read the same constants.

const CALLBACK: &[u8] = b"/fileencryption.DecryptDeviceFile.func1";
const PCLNTAB_MAGIC: &[u8] = &[0xf1, 0xff, 0xff, 0xff, 0, 0, 1, 8];
const MAX_CONSTANT: usize = 1024;

pub fn find_passphrase(exe: &[u8]) -> Result<Vec<u8>, String> {
    let image = Pe::parse(exe).ok_or("the engine is not a 64-bit Windows program")?;
    let (start, end) = find_function(&image).ok_or("decryption routine not found")?;
    let code = image.bytes(start, (end - start) as usize).ok_or("decryption routine out of range")?;
    read_constants(&image, start, code).ok_or_else(|| "unexpected decryption routine".into())
}

/// Follows `lea rax, [a]; mov ebx, len; lea rcx, [b]; mov rdi, rbx | mov edi, len`.
fn read_constants(image: &Pe, start: u64, code: &[u8]) -> Option<Vec<u8>> {
    let (mut first, mut second, mut first_len, mut second_len) = (None, None, None, None);
    let mut i = 0;
    while i + 7 <= code.len() {
        let target = |at: usize| {
            let rel = i32::from_le_bytes(code.get(at..at + 4)?.try_into().ok()?);
            (start + at as u64 + 4).checked_add_signed(rel.into())
        };
        let imm = |at: usize| Some(u32::from_le_bytes(code.get(at..at + 4)?.try_into().ok()?) as usize);
        i += match code[i..] {
            [0x48, 0x8d, 0x05, ..] => {
                first = first.or(target(i + 3));
                7
            }
            [0x48, 0x8d, 0x0d, ..] => {
                second = second.or(target(i + 3));
                7
            }
            [0xbb, ..] => {
                first_len = first_len.or(imm(i + 1));
                5
            }
            [0xbf, ..] => {
                second_len = second_len.or(imm(i + 1));
                5
            }
            [0x48, 0x89, 0xdf, ..] => {
                second_len = second_len.or(first_len);
                3
            }
            [0xe8, ..] => break, // the concatenation call
            _ => 1,
        };
    }
    let part = |at: Option<u64>, len: Option<usize>| {
        let len = len.filter(|l| (1..=MAX_CONSTANT).contains(l))?;
        image.bytes(at?, len)
    };
    Some([part(first, first_len)?, part(second, second_len)?].concat())
}

/// Address range of the passphrase callback, from Go's function table.
fn find_function(image: &Pe) -> Option<(u64, u64)> {
    let data = image.data;
    let mut from = 0;
    while let Some(hit) = find(&data[from..], PCLNTAB_MAGIC) {
        let table = &data[from + hit..];
        if let Some(range) = search_table(table) {
            return Some(range);
        }
        from += hit + 1;
    }
    None
}

fn search_table(table: &[u8]) -> Option<(u64, u64)> {
    let word = |i: usize| u64_at(table, 8 + i * 8);
    let (count, text, names, funcs) = (word(0)? as usize, word(2)?, word(3)? as usize, word(7)? as usize);
    let funcs = table.get(funcs..)?;
    let names = table.get(names..)?;
    for i in 0..count {
        let entry = u32_at(funcs, i.checked_mul(8)?)?;
        let info = u32_at(funcs, i * 8 + 4)? as usize;
        let name = names.get(u32_at(funcs, info + 4)? as usize..)?;
        let name = &name[..name.iter().take(512).position(|&b| b == 0).unwrap_or(0)];
        if name.ends_with(CALLBACK) {
            let next = u32_at(funcs, i * 8 + 8)?;
            return (next > entry).then(|| (text + u64::from(entry), text + u64::from(next)));
        }
    }
    None
}

struct Pe<'a> {
    data: &'a [u8],
    /// Virtual address, size in file, file offset.
    sections: Vec<(u64, usize, usize)>,
}

impl<'a> Pe<'a> {
    fn parse(data: &'a [u8]) -> Option<Self> {
        let pe = u32_at(data, 0x3c)? as usize;
        if data.get(pe..pe.checked_add(4)?)? != b"PE\0\0" || u16_at(data, pe + 24)? != 0x20b {
            return None;
        }
        let base = u64_at(data, pe + 48)?;
        let table = pe + 24 + u16_at(data, pe + 20)? as usize;
        let sections = (0..u16_at(data, pe + 6)? as usize)
            .map(|i| {
                let at = table + i * 40;
                Some((
                    base + u64::from(u32_at(data, at + 12)?),
                    u32_at(data, at + 16)? as usize,
                    u32_at(data, at + 20)? as usize,
                ))
            })
            .collect::<Option<_>>()?;
        Some(Pe { data, sections })
    }

    fn bytes(&self, address: u64, len: usize) -> Option<&'a [u8]> {
        self.sections.iter().find_map(|&(start, size, offset)| {
            let rel = usize::try_from(address.checked_sub(start)?).ok()?;
            let end = rel.checked_add(len)?;
            if end > size { None } else { self.data.get(offset + rel..offset + end) }
        })
    }
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

fn u16_at(data: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(data.get(at..at.checked_add(2)?)?.try_into().ok()?))
}

fn u32_at(data: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(data.get(at..at.checked_add(4)?)?.try_into().ok()?))
}

fn u64_at(data: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_le_bytes(data.get(at..at.checked_add(8)?)?.try_into().ok()?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_both_constants() {
        // Code at 0x1000, strings at 0x1040 and 0x1050.
        let mut data = vec![0u8; 0x80];
        data[0x40..0x43].copy_from_slice(b"abc");
        data[0x50..0x53].copy_from_slice(b"xyz");
        let mut code = vec![0x48, 0x8d, 0x05];
        code.extend((0x40i32 - 7).to_le_bytes());
        code.extend([0xbb, 3, 0, 0, 0, 0x48, 0x8d, 0x0d]);
        code.extend((0x50i32 - 19).to_le_bytes());
        code.extend([0x48, 0x89, 0xdf, 0xe8, 0, 0, 0, 0, 0, 0]);
        data[..code.len()].copy_from_slice(&code);
        let image = Pe { data: &data, sections: vec![(0x1000, 0x80, 0)] };
        assert_eq!(read_constants(&image, 0x1000, &code).unwrap(), b"abcxyz");
    }

    #[test]
    fn garbage_is_rejected() {
        assert!(find_passphrase(b"not an exe").is_err());
        assert!(find_passphrase(&[0; 4096]).is_err());
    }
}
