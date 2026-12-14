//! Verifying finished files.

use std::fmt;
use std::fs::File;
use std::io::{self, Read};
use std::path::Path;
use std::str::FromStr;

use md5::Md5;
use sha1::Sha1;
use sha2::digest::DynDigest;
use sha2::{Sha256, Sha512};

use crate::{Error, ErrorKind};

/// An expected checksum, written as `sha256:<hex>` and so on.
///
/// Parsing also accepts plain hexadecimal text and tells the type from its length.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Checksum {
    kind: Kind,
    hex: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Md5,
    Sha1,
    Sha256,
    Sha512,
}

impl Kind {
    const ALL: [(Self, &'static str, usize); 4] = [
        (Self::Md5, "md5", 32),
        (Self::Sha1, "sha1", 40),
        (Self::Sha256, "sha256", 64),
        (Self::Sha512, "sha512", 128),
    ];
}

impl FromStr for Checksum {
    type Err = Error;

    fn from_str(text: &str) -> Result<Self, Error> {
        let invalid = || Error::new(ErrorKind::InvalidInput, "this is not a valid checksum");
        let text = text.trim().to_ascii_lowercase();
        let (name, hex) = match text.split_once([':', '=']) {
            Some((name, hex)) => (Some(name.trim().replace('-', "")), hex.trim()),
            None => (None, text.as_str()),
        };
        let (kind, _, _) = Kind::ALL
            .into_iter()
            .find(|(_, known, length)| {
                name.as_ref().is_none_or(|n| n == known) && hex.len() == *length
            })
            .ok_or_else(invalid)?;
        if !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(invalid());
        }
        Ok(Self {
            kind,
            hex: hex.to_owned(),
        })
    }
}

impl fmt::Display for Checksum {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let known = Kind::ALL.into_iter().find(|(kind, ..)| *kind == self.kind);
        write!(f, "{}:{}", known.map_or("", |(_, name, _)| name), self.hex)
    }
}

impl Checksum {
    /// Higher is stronger. Used to choose between several checksums of one file.
    pub(crate) fn strength(&self) -> usize {
        self.hex.len()
    }

    /// Reads the whole file and compares. Blocks, so call it off the async threads.
    pub fn matches(&self, file: &Path) -> io::Result<bool> {
        let mut hasher: Box<dyn DynDigest> = match self.kind {
            Kind::Md5 => Box::new(Md5::default()),
            Kind::Sha1 => Box::new(Sha1::default()),
            Kind::Sha256 => Box::new(Sha256::default()),
            Kind::Sha512 => Box::new(Sha512::default()),
        };
        let mut file = File::open(file)?;
        let mut buffer = vec![0; 1 << 20];
        loop {
            let n = file.read(&mut buffer)?;
            if n == 0 {
                break;
            }
            hasher.update(&buffer[..n]);
        }
        let actual: String = hasher
            .finalize()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        Ok(actual == self.hex)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ABC: [&str; 3] = [
        "900150983cd24fb0d6963f7d28e17f72",
        "a9993e364706816aba3e25717850c26c9cd0d89d",
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
    ];

    #[test]
    fn known_files_match() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("abc");
        std::fs::write(&file, "abc").unwrap();
        for text in ABC {
            let sum: Checksum = text.to_uppercase().parse().unwrap();
            assert!(sum.matches(&file).unwrap());
            assert_eq!(sum.to_string().parse::<Checksum>().unwrap(), sum);
        }
        std::fs::write(&file, "abd").unwrap();
        assert!(!ABC[2].parse::<Checksum>().unwrap().matches(&file).unwrap());
    }

    #[test]
    fn several_notations_are_understood() {
        for text in [
            format!("SHA-256: {}", ABC[2]),
            format!("sha256={}", ABC[2]),
            format!("  {}  ", ABC[2]),
        ] {
            assert_eq!(text.parse::<Checksum>().unwrap().kind, Kind::Sha256);
        }
        for bad in ["", "abc", &"z".repeat(64), &format!("md5:{}", ABC[2])] {
            assert!(bad.parse::<Checksum>().is_err(), "{bad}");
        }
    }
}
