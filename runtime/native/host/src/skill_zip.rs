//! Bounded policy preflight and streaming ZIP decoder for owner-selected packages.
//! The zip crate handles archive decoding and CRC; no extraction API is used.
use std::{
    fs::File,
    io::{self, Read, Seek, SeekFrom},
};
use zip::read::{ArchiveOffset, Config, ZipArchive};

use crate::error::{Error, Result};
const MAX_BYTES: u64 = 512 * 1024 * 1024;
const MAX_CENTRAL: u64 = 8 * 1024 * 1024;
const MAX_ENTRIES: usize = 4096;
const MAX_ARCHIVE: u64 = MAX_BYTES + MAX_CENTRAL + 1024 * 1024;
const INVALID: Error = Error::Project("Повреждённый или небезопасный ZIP навыка.");
const METHOD: Error = Error::Project("ZIP навыка поддерживает только Stored и Deflate.");
const SPECIAL: Error =
    Error::Project("ZIP содержит неподдерживаемые ссылки или специальные файлы.");
const ZIP64: Error = Error::Project("ZIP64 и многотомные ZIP навыков не поддерживаются.");

fn require(ok: bool, error: Error) -> Result<()> {
    if ok {
        Ok(())
    } else {
        Err(error)
    }
}
fn u16_at(b: &[u8], i: usize) -> u16 {
    u16::from_le_bytes([b[i], b[i + 1]])
}
fn u32_at(b: &[u8], i: usize) -> u32 {
    u32::from_le_bytes(b[i..i + 4].try_into().expect("fixed ZIP record"))
}
fn read_exact(r: &mut File, b: &mut [u8]) -> Result<()> {
    r.read_exact(b).map_err(|_| INVALID)
}
fn seek(r: &mut File, at: u64) -> Result<()> {
    r.seek(SeekFrom::Start(at)).map_err(|_| INVALID)?;
    Ok(())
}
// Preserve the classic ZIP language bit rather than guessing UTF-8 for
// valid-looking OEM bytes. This is the standard IBM CP437 upper-half mapping.
fn decode_name(raw: &[u8], flags: u16) -> Result<String> {
    if flags & 0x800 != 0 {
        return String::from_utf8(raw.to_vec()).map_err(|_| INVALID);
    }
    const HIGH: [char; 128] = [
        'Ç', 'ü', 'é', 'â', 'ä', 'à', 'å', 'ç', 'ê', 'ë', 'è', 'ï', 'î', 'ì', 'Ä', 'Å', 'É', 'æ',
        'Æ', 'ô', 'ö', 'ò', 'û', 'ù', 'ÿ', 'Ö', 'Ü', '¢', '£', '¥', '₧', 'ƒ', 'á', 'í', 'ó', 'ú',
        'ñ', 'Ñ', 'ª', 'º', '¿', '⌐', '¬', '½', '¼', '¡', '«', '»', '░', '▒', '▓', '│', '┤', '╡',
        '╢', '╖', '╕', '╣', '║', '╗', '╝', '╜', '╛', '┐', '└', '┴', '┬', '├', '─', '┼', '╞', '╟',
        '╚', '╔', '╩', '╦', '╠', '═', '╬', '╧', '╨', '╤', '╥', '╙', '╘', '╒', '╓', '╫', '╪', '┘',
        '┌', '█', '▄', '▌', '▐', '▀', 'α', 'ß', 'Γ', 'π', 'Σ', 'σ', 'µ', 'τ', 'Φ', 'Θ', 'Ω', 'δ',
        '∞', 'φ', 'ε', '∩', '≡', '±', '≥', '≤', '⌠', '⌡', '÷', '≈', '°', '∙', '·', '√', 'ⁿ', '²',
        '■', ' ',
    ];
    Ok(raw
        .iter()
        .map(|&b| {
            if b < 128 {
                b as char
            } else {
                HIGH[(b - 128) as usize]
            }
        })
        .collect())
}
fn extras(mut b: &[u8], name: &str) -> Result<()> {
    while !b.is_empty() {
        require(b.len() >= 4, INVALID)?;
        let kind = u16_at(b, 0);
        let len = usize::from(u16_at(b, 2));
        require(len <= b.len() - 4, INVALID)?;
        require(!matches!(kind, 0x000D | 0x756E), SPECIAL)?;
        require(kind != 0x0001, ZIP64)?;
        // Unicode-path extras cannot introduce a second spelling or rename.
        if kind == 0x7075 {
            require(
                len >= 5 && b[4] == 1 && &b[9..4 + len] == name.as_bytes(),
                INVALID,
            )?;
        }
        b = &b[4 + len..];
    }
    Ok(())
}
struct Entry {
    name: Vec<u8>,
    decoded: String,
    central: u64,
    header: u64,
    data: u64,
    end: u64,
    flags: u16,
    method: u16,
    crc: u32,
    compressed: u64,
    size: u64,
    attributes: u32,
}
impl Entry {
    fn check_local(&mut self, r: &mut File, boundary: u64) -> Result<()> {
        require(self.header + 30 <= boundary, INVALID)?;
        seek(r, self.header)?;
        let mut h = [0; 30];
        read_exact(r, &mut h)?;
        require(
            &h[..4] == b"PK\x03\x04" && u16_at(&h, 6) == self.flags && u16_at(&h, 8) == self.method,
            INVALID,
        )?;
        let names = usize::from(u16_at(&h, 26));
        let extra = usize::from(u16_at(&h, 28));
        self.data = self.header + 30 + (names + extra) as u64;
        self.end = self.data + self.compressed;
        require(names == self.name.len() && self.end <= boundary, INVALID)?;
        let mut local = vec![0; names + extra];
        read_exact(r, &mut local)?;
        require(local[..names] == self.name, INVALID)?;
        extras(&local[names..], &self.decoded)?;
        // Data descriptor (optional signature) is part of the occupied range.
        // Confirm exact classic CRC/sizes; no ZIP64 records are allowed.
        let local_values = [u32_at(&h, 14), u32_at(&h, 18), u32_at(&h, 22)];
        let expected = [self.crc, self.compressed as u32, self.size as u32];
        if self.flags & 8 == 0 {
            require(local_values == expected, INVALID)?;
        } else {
            require(
                local_values
                    .iter()
                    .zip(expected)
                    .all(|(got, want)| *got == 0 || *got == want),
                INVALID,
            )?;
            require(self.end + 12 <= boundary, INVALID)?;
            seek(r, self.end)?;
            let mut descriptor = [0; 12];
            read_exact(r, &mut descriptor)?;
            let got = [
                u32_at(&descriptor, 0),
                u32_at(&descriptor, 4),
                u32_at(&descriptor, 8),
            ];
            if got == expected {
                self.end += 12;
            } else {
                require(got[0] == 0x08074b50 && self.end + 16 <= boundary, INVALID)?;
                let mut last = [0; 4];
                read_exact(r, &mut last)?;
                require([got[1], got[2], u32_at(&last, 0)] == expected, INVALID)?;
                self.end += 16;
            }
        }
        Ok(())
    }
}
/// Before the library allocates metadata, bound the classic EOCD and every
/// central record. Reject unsupported policy forms independently of its parser.
fn preflight(r: &mut File, size: u64) -> Result<Vec<Entry>> {
    require((22..=MAX_ARCHIVE).contains(&size), INVALID)?;
    let len = size.min(65557) as usize;
    let mut tail = vec![0; len];
    seek(r, size - len as u64)?;
    read_exact(r, &mut tail)?;
    let i = tail
        .windows(4)
        .rposition(|b| b == b"PK\x05\x06")
        .ok_or(INVALID)?;
    require(i + 22 <= len, INVALID)?;
    let e = &tail[i..];
    let entries = usize::from(u16_at(e, 10));
    let bytes = u64::from(u32_at(e, 12));
    let offset = u64::from(u32_at(e, 16));
    let boundary = offset + bytes;
    require(
        u16_at(e, 4) == 0 && u16_at(e, 6) == 0 && usize::from(u16_at(e, 8)) == entries,
        ZIP64,
    )?;
    require(
        i + 22 + usize::from(u16_at(e, 20)) == len
            && (1..=MAX_ENTRIES).contains(&entries)
            && (1..=MAX_CENTRAL).contains(&bytes)
            && boundary == size - len as u64 + i as u64,
        INVALID,
    )?;
    seek(r, 0)?;
    let mut magic = [0; 4];
    read_exact(r, &mut magic)?;
    require(&magic == b"PK\x03\x04", INVALID)?;
    seek(r, offset)?;
    let mut cursor = offset;
    let mut total = 0u64;
    let mut result = Vec::with_capacity(entries);
    for _ in 0..entries {
        require(cursor + 46 <= boundary, INVALID)?;
        let mut h = [0; 46];
        read_exact(r, &mut h)?;
        require(&h[..4] == b"PK\x01\x02", INVALID)?;
        let names = usize::from(u16_at(&h, 28));
        let extra = usize::from(u16_at(&h, 30));
        let comment = usize::from(u16_at(&h, 32));
        let next = cursor + 46 + (names + extra + comment) as u64;
        require(names > 0 && next <= boundary, INVALID)?;
        let flags = u16_at(&h, 8);
        let method = u16_at(&h, 10);
        require(flags & !(0x800 | 8 | 6) == 0, INVALID)?;
        require(matches!(method, 0 | 8), METHOD)?;
        require(u16_at(&h, 34) == 0, ZIP64)?;
        let crc = u32_at(&h, 16);
        let compressed = u64::from(u32_at(&h, 20));
        let uncompressed = u64::from(u32_at(&h, 24));
        let header = u64::from(u32_at(&h, 42));
        require(
            compressed != u32::MAX as u64
                && uncompressed != u32::MAX as u64
                && header != u32::MAX as u64,
            ZIP64,
        )?;
        total += uncompressed;
        require(
            total <= MAX_BYTES && (method != 0 || compressed == uncompressed),
            INVALID,
        )?;
        let mut name = vec![0; names];
        read_exact(r, &mut name)?;
        require(
            !name.contains(&0) && (flags & 0x800 == 0 || std::str::from_utf8(&name).is_ok()),
            INVALID,
        )?;
        let mut raw = vec![0; extra];
        read_exact(r, &mut raw)?;
        let decoded = decode_name(&name, flags)?;
        extras(&raw, &decoded)?;
        seek(r, next)?;
        result.push(Entry {
            name,
            decoded,
            central: cursor,
            header,
            data: 0,
            end: 0,
            flags,
            method,
            crc,
            compressed,
            size: uncompressed,
            attributes: u32_at(&h, 38),
        });
        cursor = next;
    }
    require(cursor == boundary, INVALID)?;
    for item in &mut result {
        item.check_local(r, offset)?;
    }
    let mut ranges: Vec<_> = result.iter().map(|e| (e.header, e.end)).collect();
    ranges.sort_unstable();
    require(
        ranges.first().is_some_and(|r| r.0 == 0) && ranges.windows(2).all(|r| r[0].1 <= r[1].0),
        INVALID,
    )?;
    seek(r, 0)?;
    Ok(result)
}
// Even entries we do not stage have a bounded output read. The extra byte
// distinguishes an exact-size EOF (where the ZIP reader checks CRC) from a
// forged size, without relying solely on the decoder's own size limit.
fn verify_discarded(reader: &mut impl Read, size: u64) -> Result<()> {
    let limit = size.checked_add(1).ok_or(INVALID)?;
    let count = io::copy(&mut reader.take(limit), &mut io::sink()).map_err(|_| INVALID)?;
    require(count == size, INVALID)
}

pub(crate) fn owner_zip_copy(
    source: &File,
    stage: &File,
) -> Result<lyra_runtime_core::DirectoryImport> {
    let mut reader = source.try_clone()?;
    let entries = preflight(&mut reader, source.metadata()?.len())?;
    let mut zip = ZipArchive::with_config(
        Config {
            archive_offset: ArchiveOffset::Known(0),
        },
        reader,
    )
    .map_err(|_| INVALID)?;
    require(zip.len() == entries.len(), INVALID)?;
    zip.validate_header_consistency().map_err(|_| INVALID)?;
    let mut writer = lyra_runtime_core::ArchiveStage::new(stage).map_err(Error::Project)?;
    for (i, e) in entries.iter().enumerate() {
        let mut member = zip.by_index(i).map_err(|_| INVALID)?;
        require(
            (member.name_raw() == e.name || member.name_raw() == e.decoded.as_bytes())
                && member.header_start() == e.header
                && member.central_header_start() == e.central
                && member.data_start() == Some(e.data)
                && member.crc32() == e.crc
                && member.size() == e.size
                && member.compressed_size() == e.compressed,
            INVALID,
        )?;
        let name = &e.decoded;
        let directory = name.ends_with('/');
        let path = if directory {
            &name[..name.len() - 1]
        } else {
            name.as_str()
        };
        let kind = (e.attributes >> 16) & 0o170000;
        require(
            (kind == 0 || kind == if directory { 0o040000 } else { 0o100000 })
                && e.attributes & 0x400 == 0
                && !member.is_symlink(),
            SPECIAL,
        )?;
        require(!directory || e.size == 0, INVALID)?;
        let ignored = path.split('/').next() == Some("__MACOSX")
            || path
                .rsplit('/')
                .next()
                .is_some_and(|n| n == ".DS_Store" || n.starts_with("._"));
        if ignored || directory {
            // Validate CRC and length even for entries which will not be staged.
            verify_discarded(&mut member, e.size)?;
            if directory && !ignored {
                writer.directory(path).map_err(Error::Project)?;
            }
        } else {
            writer
                .file(path, e.size, &mut member)
                .map_err(Error::Project)?;
        }
    }
    writer.finish().map_err(Error::Project)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn discarded_entries_are_bounded_and_require_verified_eof() {
        #[derive(Default)]
        struct Counter(usize);
        impl Read for Counter {
            fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
                self.0 += buf.len();
                buf.fill(0);
                Ok(buf.len())
            }
        }
        let mut reader = Counter::default();
        assert!(verify_discarded(&mut reader, 91).is_err());
        assert_eq!(reader.0, 92);
        assert!(verify_discarded(&mut b"exact".as_slice(), 5).is_ok());
        assert!(verify_discarded(&mut b"short".as_slice(), 6).is_err());
        struct BadEof;
        impl Read for BadEof {
            fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
                Err(io::Error::other("synthetic EOF integrity error"))
            }
        }
        assert!(verify_discarded(&mut b"exact".as_slice().chain(BadEof), 5).is_err());
        assert!(verify_discarded(&mut BadEof, 0).is_err());
    }
}
