//! Reading the directory of a ZIP archive, for downloading single files out of it, and
//! unpacking them.
//!
//! No networking here. The parsers work on byte slices and trust nothing in them.

use std::fs::File;
use std::io::{self, Read, Write};
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::{Error, ErrorKind, Result, filename};

/// How much of the end of an archive to fetch first. The directory of most archives fits.
pub(crate) const TAIL: u64 = 256 * 1024;

/// Directories larger than this are not read.
pub(crate) const MAX_DIRECTORY: u64 = 256 * 1024 * 1024;

const END: &[u8] = b"PK\x05\x06";
const END_LENGTH: usize = 22;
const END64_LOCATOR: &[u8] = b"PK\x06\x07";
const END64: &[u8] = b"PK\x06\x06";
const ENTRY: &[u8] = b"PK\x01\x02";
const LOCAL: &[u8] = b"PK\x03\x04";
pub(crate) const LOCAL_LENGTH: u64 = 30;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Compression {
    Stored,
    Deflated,
    /// A method we cannot unpack, by its number in the ZIP specification.
    Unsupported(u16),
}

/// A file inside a remote archive.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ZipEntry {
    /// Full name inside the archive, with `/` between folders.
    pub name: String,
    pub size: u64,
    pub compressed_size: u64,
    pub is_folder: bool,
    pub encrypted: bool,
    pub compression: Compression,
    pub(crate) crc32: u32,
    /// Where the entry's own header is.
    pub(crate) offset: u64,
}

impl ZipEntry {
    /// Whether the file can be fetched and unpacked on its own.
    pub fn is_supported(&self) -> bool {
        !self.encrypted && !matches!(self.compression, Compression::Unsupported(_))
    }

    /// Path below the target folder, safe whatever the archive says.
    pub(crate) fn safe_path(&self) -> Option<std::path::PathBuf> {
        let mut path = std::path::PathBuf::new();
        for part in self.name.split(['/', '\\']) {
            if matches!(part, "" | "." | "..") {
                continue;
            }
            path.push(filename::sanitize(part));
        }
        (!path.as_os_str().is_empty()).then_some(path)
    }
}

/// The place of one packed file inside an archive, as stored with a download.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Part {
    /// Where the entry's own header is. The data follows it.
    pub offset: u64,
    /// Packed size, which is what gets downloaded.
    pub length: u64,
    /// Unpacked size.
    pub size: u64,
    pub deflated: bool,
    pub crc32: u32,
}

impl Part {
    /// Describes an entry, or explains why it cannot be fetched on its own.
    pub fn new(entry: &ZipEntry) -> Result<Self> {
        let refuse = |why: String| {
            Err(Error::new(
                ErrorKind::InvalidArchive,
                format!("{:?} {why}; download the whole archive instead", entry.name),
            ))
        };
        if entry.encrypted {
            return refuse("is encrypted".into());
        }
        let deflated = match entry.compression {
            Compression::Stored => false,
            Compression::Deflated => true,
            Compression::Unsupported(method) => {
                return refuse(format!("uses the unsupported compression method {method}"));
            }
        };
        Ok(Self {
            offset: entry.offset,
            length: entry.compressed_size,
            size: entry.size,
            deflated,
            crc32: entry.crc32,
        })
    }

    /// Unpacks the downloaded data and verifies it. Blocks.
    pub fn unpack(&self, packed: &Path, target: &Path) -> Result<()> {
        let failed = |e: &io::Error| match e.kind() {
            // What the decompressor reports for nonsense.
            io::ErrorKind::InvalidInput
            | io::ErrorKind::InvalidData
            | io::ErrorKind::UnexpectedEof => invalid("the packed data is damaged"),
            _ => Error::disk("cannot unpack the file", e),
        };
        let input = File::open(packed).map_err(|e| failed(&e))?;
        let mut output = File::create(target).map_err(|e| failed(&e))?;
        let mut reader: Box<dyn Read> = if self.deflated {
            Box::new(flate2::read::DeflateDecoder::new(input))
        } else {
            Box::new(input)
        };
        let mut checksum = flate2::Crc::new();
        let mut written = 0;
        let mut buffer = vec![0; 1 << 18];
        loop {
            let n = reader.read(&mut buffer).map_err(|e| failed(&e))?;
            if n == 0 {
                break;
            }
            written += n as u64;
            // A small "zip bomb" could otherwise fill the disk.
            if written > self.size {
                return Err(invalid("a file is larger than the archive says"));
            }
            checksum.update(&buffer[..n]);
            output.write_all(&buffer[..n]).map_err(|e| failed(&e))?;
        }
        if written != self.size || checksum.sum() != self.crc32 {
            return Err(invalid("the unpacked file does not match its checksum"));
        }
        output.sync_all().map_err(|e| failed(&e))
    }
}

fn invalid(why: &str) -> Error {
    Error::new(
        ErrorKind::InvalidArchive,
        format!("not a readable ZIP archive: {why}"),
    )
}

/// Little-endian numbers from a slice.
struct Fields<'a>(&'a [u8]);

impl<'a> Fields<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8]> {
        if n > self.0.len() {
            return Err(invalid("it ends too early"));
        }
        let (bytes, rest) = self.0.split_at(n);
        self.0 = rest;
        Ok(bytes)
    }

    fn number(&mut self, bytes: usize) -> Result<u64> {
        let mut value = 0;
        for (i, &byte) in self.take(bytes)?.iter().enumerate() {
            value |= u64::from(byte) << (8 * i);
        }
        Ok(value)
    }

    fn u16(&mut self) -> Result<u16> {
        Ok(self.number(2)? as u16)
    }

    fn u32(&mut self) -> Result<u32> {
        Ok(self.number(4)? as u32)
    }
}

/// Where the list of files is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Directory {
    pub offset: u64,
    pub length: u64,
}

/// What [`find_directory`] found in the end of the archive.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Located {
    Directory(Directory),
    /// A large archive: the ZIP64 record at this offset (56 bytes) must be read first.
    Zip64At(u64),
}

/// Searches `tail`, the last bytes of an archive of `total` bytes.
pub(crate) fn find_directory(tail: &[u8], total: u64) -> Result<Located> {
    // A comment of up to 64 KB may follow the record, so search backwards for it. Its
    // length field must fit, or the signature was just part of some other data.
    let at = (0..=tail.len().saturating_sub(END_LENGTH))
        .rev()
        .find(|&i| {
            tail.len() >= i + END_LENGTH
                && tail[i..].starts_with(END)
                && i + END_LENGTH + usize::from(u16::from_le_bytes([tail[i + 20], tail[i + 21]]))
                    <= tail.len()
        })
        .ok_or_else(|| invalid("the file list is missing"))?;
    let mut record = Fields(&tail[at + 4..]);
    let (disk, directory_disk) = (record.u16()?, record.u16()?);
    let _entries_here = record.u16()?;
    let entries = record.u16()?;
    let length = record.u32()?;
    let offset = record.u32()?;

    if entries == u16::MAX || length == u32::MAX || offset == u32::MAX {
        let locator = at.checked_sub(20).map(|i| &tail[i..at]);
        if let Some(locator) = locator.filter(|l| l.starts_with(END64_LOCATOR)) {
            let offset = Fields(&locator[8..]).number(8)?;
            if offset.checked_add(56).is_none_or(|end| end > total) {
                return Err(invalid("the ZIP64 record is outside the file"));
            }
            return Ok(Located::Zip64At(offset));
        }
    }
    if disk != 0 || directory_disk != 0 {
        return Err(invalid("it is split over several files"));
    }
    check_directory(u64::from(offset), u64::from(length), total).map(Located::Directory)
}

/// Reads the 56 byte ZIP64 record.
pub(crate) fn read_zip64(record: &[u8], total: u64) -> Result<Directory> {
    if !record.starts_with(END64) {
        return Err(invalid("the ZIP64 record is missing"));
    }
    let mut fields = Fields(&record[4..]);
    // Record size, versions, disk numbers, entry counts.
    fields.take(8 + 2 + 2 + 4 + 4 + 8 + 8)?;
    let length = fields.number(8)?;
    let offset = fields.number(8)?;
    check_directory(offset, length, total)
}

fn check_directory(offset: u64, length: u64, total: u64) -> Result<Directory> {
    if offset.checked_add(length).is_none_or(|end| end > total) {
        return Err(invalid("the file list is outside the file"));
    }
    if length > MAX_DIRECTORY {
        return Err(invalid("the file list is too large"));
    }
    Ok(Directory { offset, length })
}

/// Reads the complete list of files.
pub(crate) fn read_directory(bytes: &[u8]) -> Result<Vec<ZipEntry>> {
    let mut entries = Vec::new();
    let mut fields = Fields(bytes);
    while fields.0.starts_with(ENTRY) {
        fields.take(4 + 2 + 2)?;
        let flags = fields.u16()?;
        let method = fields.u16()?;
        fields.take(4)?; // time and date
        let crc32 = fields.u32()?;
        let mut compressed_size = u64::from(fields.u32()?);
        let mut size = u64::from(fields.u32()?);
        let name_length = fields.u16()?;
        let extra_length = fields.u16()?;
        let comment_length = fields.u16()?;
        fields.take(2 + 2 + 4)?; // disk, attributes
        let mut offset = u64::from(fields.u32()?);
        let name = fields.take(name_length.into())?;
        let mut extra = Fields(fields.take(extra_length.into())?);
        fields.take(comment_length.into())?;

        while extra.0.len() >= 4 {
            let (kind, length) = (extra.u16()?, extra.u16()?);
            let mut data = Fields(extra.take(length.into())?);
            if kind == 1 {
                // ZIP64: only the values that did not fit above are here, in this order.
                for value in [&mut size, &mut compressed_size, &mut offset] {
                    if *value == u64::from(u32::MAX) {
                        *value = data.number(8)?;
                    }
                }
            }
        }
        // Bit 11 promises UTF-8. Many tools forget it, so accept valid UTF-8 anyway.
        let name = match std::str::from_utf8(name) {
            Ok(name) => name.to_owned(),
            Err(_) => name.iter().map(|&b| cp437(b)).collect(),
        };
        entries.push(ZipEntry {
            is_folder: name.ends_with(['/', '\\']),
            name,
            size,
            compressed_size,
            encrypted: flags & 1 != 0,
            compression: match method {
                0 => Compression::Stored,
                8 => Compression::Deflated,
                other => Compression::Unsupported(other),
            },
            crc32,
            offset,
        });
    }
    if entries.is_empty() && !bytes.is_empty() {
        return Err(invalid("the file list is damaged"));
    }
    Ok(entries)
}

/// Finds where the data of an entry begins, given its 30 byte local header at `offset`.
pub(crate) fn data_offset(offset: u64, header: &[u8]) -> Result<u64> {
    if !header.starts_with(LOCAL) || header.len() < LOCAL_LENGTH as usize {
        return Err(invalid("a file header is damaged"));
    }
    // These lengths can differ from those in the directory.
    let mut fields = Fields(&header[26..]);
    let names = u64::from(fields.u16()?) + u64::from(fields.u16()?);
    offset
        .checked_add(LOCAL_LENGTH + names)
        .ok_or_else(|| invalid("a file header is damaged"))
}

/// The character set of the original DOS tools.
fn cp437(byte: u8) -> char {
    const HIGH: &str = "ÇüéâäàåçêëèïîìÄÅÉæÆôöòûùÿÖÜ¢£¥₧ƒáíóúñÑªº¿⌐¬½¼¡«»░▒▓│┤╡╢╖╕╣║╗╝╜╛┐└┴┬├─┼╞╟╚╔╩╦╠═╬╧╨╤╥╙╘╒╓╫╪┘┌█▄▌▐▀αßΓπΣσµτΦΘΩδ∞φε∩≡±≥≤⌠⌡÷≈°∙·√ⁿ²■\u{A0}";
    match byte {
        0..=127 => char::from(byte),
        _ => HIGH.chars().nth(usize::from(byte) - 128).unwrap_or('_'),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    struct Item {
        name: &'static [u8],
        flags: u16,
        method: u16,
        extra: Vec<u8>,
        sizes: (u32, u32),
        offset: u32,
    }

    fn item(name: &'static [u8]) -> Item {
        Item {
            name,
            flags: 0,
            method: 8,
            extra: Vec::new(),
            sizes: (10, 20),
            offset: 30,
        }
    }

    fn directory(items: &[Item]) -> Vec<u8> {
        let mut out = Vec::new();
        for i in items {
            out.extend(ENTRY);
            out.extend([20, 0, 20, 0]);
            out.extend(i.flags.to_le_bytes());
            out.extend(i.method.to_le_bytes());
            out.extend([0; 4]);
            out.extend(0xDEAD_BEEF_u32.to_le_bytes());
            out.extend(i.sizes.0.to_le_bytes());
            out.extend(i.sizes.1.to_le_bytes());
            out.extend((i.name.len() as u16).to_le_bytes());
            out.extend((i.extra.len() as u16).to_le_bytes());
            out.extend([0; 2 + 2 + 2 + 4]);
            out.extend(i.offset.to_le_bytes());
            out.extend(i.name);
            out.extend(&i.extra);
        }
        out
    }

    fn end_record(entries: u16, length: u32, offset: u32, comment: &[u8]) -> Vec<u8> {
        let mut out = END.to_vec();
        out.extend([0; 4]);
        out.extend(entries.to_le_bytes());
        out.extend(entries.to_le_bytes());
        out.extend(length.to_le_bytes());
        out.extend(offset.to_le_bytes());
        out.extend((comment.len() as u16).to_le_bytes());
        out.extend(comment);
        out
    }

    #[test]
    fn reads_names_flags_and_methods() {
        let mut secret = item(b"secret.txt");
        secret.flags = 1;
        let mut odd = item("فایل.txt".as_bytes());
        odd.method = 93;
        let old = item(b"caf\x82.txt");
        let entries = read_directory(&directory(&[item(b"dir/"), secret, odd, old])).unwrap();
        assert!(entries[0].is_folder);
        assert!(entries[0].is_supported());
        assert!(entries[1].encrypted && !entries[1].is_supported());
        assert_eq!(entries[2].name, "فایل.txt");
        assert_eq!(entries[2].compression, Compression::Unsupported(93));
        assert_eq!(entries[3].name, "café.txt");
        assert_eq!((entries[3].compressed_size, entries[3].size), (10, 20));
    }

    #[test]
    fn large_values_come_from_the_zip64_field() {
        let mut big = item(b"big.bin");
        big.sizes = (u32::MAX, u32::MAX);
        big.offset = u32::MAX;
        big.extra = [9, 0, 2, 0, 7, 7].to_vec(); // an unrelated field first
        big.extra.extend([1, 0, 24, 0]);
        for value in [6_000_000_000_u64, 5_000_000_000, 7_000_000_000] {
            big.extra.extend(value.to_le_bytes());
        }
        let entry = &read_directory(&directory(&[big])).unwrap()[0];
        assert_eq!(entry.size, 6_000_000_000);
        assert_eq!(entry.compressed_size, 5_000_000_000);
        assert_eq!(entry.offset, 7_000_000_000);
    }

    #[test]
    fn finds_the_directory_behind_a_comment() {
        // The comment contains the signature itself, which must not confuse the search.
        let mut tail = vec![1, 2, 3];
        tail.extend(end_record(2, 100, 500, b"hi PK\x05\x06 there"));
        let found = find_directory(&tail, 10_000).unwrap();
        let expected = Directory {
            offset: 500,
            length: 100,
        };
        assert_eq!(found, Located::Directory(expected));
        assert!(find_directory(&tail, 300).is_err(), "outside the file");
        assert!(find_directory(b"no archive at all, but long enough", 34).is_err());
        assert!(find_directory(b"", 0).is_err());
    }

    #[test]
    fn follows_the_zip64_locator() {
        let mut tail = END64_LOCATOR.to_vec();
        tail.extend([0; 4]);
        tail.extend(9_000_000_000_u64.to_le_bytes());
        tail.extend([1, 0, 0, 0]);
        tail.extend(end_record(u16::MAX, u32::MAX, u32::MAX, b""));
        assert_eq!(
            find_directory(&tail, 9_000_000_100).unwrap(),
            Located::Zip64At(9_000_000_000)
        );

        let mut record = END64.to_vec();
        record.extend([0; 36]);
        record.extend(1000_u64.to_le_bytes());
        record.extend(8_000_000_000_u64.to_le_bytes());
        let found = read_zip64(&record, 9_000_000_100).unwrap();
        assert_eq!((found.offset, found.length), (8_000_000_000, 1000));
    }

    #[test]
    fn names_cannot_leave_the_target_folder() {
        let path = |name: &str| {
            let mut entry = read_directory(&directory(&[item(b"x")])).unwrap().remove(0);
            entry.name = name.into();
            entry
                .safe_path()
                .map(|p| p.to_string_lossy().replace('\\', "/"))
        };
        assert_eq!(path("a/b.txt").as_deref(), Some("a/b.txt"));
        assert_eq!(path("../../evil.exe").as_deref(), Some("evil.exe"));
        assert_eq!(
            path("C:\\Windows\\x.dll").as_deref(),
            Some("C_/Windows/x.dll")
        );
        assert_eq!(path("/etc/NUL").as_deref(), Some("etc/_NUL"));
        assert_eq!(path("../.."), None);
    }

    #[test]
    fn unpacking_is_verified() {
        let dir = tempfile::tempdir().unwrap();
        let (packed, target) = (dir.path().join("packed"), dir.path().join("out"));
        let text = b"hello hello hello hello".repeat(1000);
        let mut encoder =
            flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::default());
        encoder.write_all(&text).unwrap();
        let data = encoder.finish().unwrap();
        std::fs::write(&packed, &data).unwrap();
        let mut crc = flate2::Crc::new();
        crc.update(&text);
        let part = Part {
            offset: 0,
            length: data.len() as u64,
            size: text.len() as u64,
            deflated: true,
            crc32: crc.sum(),
        };
        part.unpack(&packed, &target).unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), text);

        let fails = |part: &Part| {
            let error = part.unpack(&packed, &target).unwrap_err();
            assert_eq!(error.kind, ErrorKind::InvalidArchive, "{error}");
        };
        fails(&Part {
            crc32: 1,
            ..part.clone()
        });
        fails(&Part {
            size: 100,
            ..part.clone()
        });
        std::fs::write(&packed, &data[..data.len() / 2]).unwrap();
        fails(&part);
        std::fs::write(&packed, [0xFF; 50]).unwrap();
        fails(&part);
    }

    #[test]
    fn old_character_set_is_complete() {
        assert_eq!(cp437(0x80), 'Ç');
        assert_eq!(cp437(0xE1), 'ß');
        assert_eq!(cp437(0xFF), '\u{A0}');
    }

    proptest! {
        #[test]
        fn garbage_is_rejected_without_panicking(bytes in any::<Vec<u8>>(), total in any::<u64>()) {
            let _ = read_directory(&bytes);
            let _ = find_directory(&bytes, total);
            let _ = read_zip64(&bytes, total);
            let mut entry = END.to_vec();
            entry.extend(&bytes);
            let _ = find_directory(&entry, total);
            let mut entry = ENTRY.to_vec();
            entry.extend(&bytes);
            let _ = read_directory(&entry);
        }
    }
}
