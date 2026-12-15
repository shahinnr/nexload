//! A length in four bytes, then as many bytes of JSON. Browsers use the computer's own byte
//! order, which is little endian on everything that Windows runs on.

use std::io::{self, Read, Write};

/// Reads one message. `None` means that the other side has closed the connection.
pub fn read(input: &mut impl Read, largest: usize) -> io::Result<Option<Vec<u8>>> {
    let mut length = [0; 4];
    loop {
        match input.read(&mut length[..1]) {
            Ok(0) => return Ok(None),
            Ok(_) => break,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(error),
        }
    }
    input.read_exact(&mut length[1..])?;
    let mut message = vec![0; check(length, largest)?];
    input.read_exact(&mut message)?;
    Ok(Some(message))
}

/// The length of a message, unless it is too long to be meant seriously.
pub fn check(length: [u8; 4], largest: usize) -> io::Result<usize> {
    let length = u32::from_le_bytes(length) as usize;
    if length > largest {
        let why = format!("a message of {length} bytes is too long");
        return Err(io::Error::new(io::ErrorKind::InvalidData, why));
    }
    Ok(length)
}

/// A message as it is sent.
pub fn pack(message: &[u8]) -> Vec<u8> {
    let length = u32::try_from(message.len()).expect("messages are shorter than 4 GB");
    [&length.to_le_bytes(), message].concat()
}

pub fn write(output: &mut impl Write, message: &[u8]) -> io::Result<()> {
    output.write_all(&pack(message))?;
    output.flush()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages_survive() {
        let mut bytes = Vec::new();
        for message in ["{}", "", "سلام"] {
            write(&mut bytes, message.as_bytes()).unwrap();
        }
        let mut input = bytes.as_slice();
        for message in ["{}", "", "سلام"] {
            let read = read(&mut input, 100).unwrap().unwrap();
            assert_eq!(read, message.as_bytes());
        }
        assert!(read(&mut input, 100).unwrap().is_none());
    }

    #[test]
    fn broken_and_huge_messages_fail() {
        assert!(read(&mut [1, 0].as_slice(), 100).is_err());
        assert!(read(&mut [5, 0, 0, 0, 1].as_slice(), 100).is_err());
        assert!(read(&mut [0xff; 8].as_slice(), 100).is_err());
    }
}
