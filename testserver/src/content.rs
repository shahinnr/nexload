//! Deterministic file contents.

use std::io::{self, Read};

/// SplitMix64, used as a hash from block index to eight content bytes.
fn block(seed: u64, index: u64) -> [u8; 8] {
    let mut z = seed.wrapping_add(index.wrapping_add(1).wrapping_mul(0x9E37_79B9_7F4A_7C15));
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    (z ^ (z >> 31)).to_le_bytes()
}

/// Fills `buf` with the bytes found at `offset` in the file identified by `seed`.
pub fn fill(seed: u64, offset: u64, buf: &mut [u8]) {
    let mut done = 0;
    while done < buf.len() {
        let at = offset + done as u64;
        let within = (at % 8) as usize;
        let bytes = block(seed, at / 8);
        let n = (8 - within).min(buf.len() - done);
        buf[done..done + n].copy_from_slice(&bytes[within..within + n]);
        done += n;
    }
}

/// Compares a reader with the generated contents.
///
/// Returns the offset of the first difference, or `None` when the reader holds
/// exactly `size` correct bytes. A wrong length counts as a difference.
pub fn first_mismatch(reader: &mut impl Read, seed: u64, size: u64) -> io::Result<Option<u64>> {
    let mut actual = vec![0; 1 << 20];
    let mut expected = vec![0; 1 << 20];
    let mut offset = 0;
    loop {
        let n = reader.read(&mut actual)?;
        if n == 0 {
            return Ok((offset != size).then_some(offset));
        }
        fill(seed, offset, &mut expected[..n]);
        if let Some(i) = (0..n).find(|&i| actual[i] != expected[i] || offset + i as u64 >= size) {
            return Ok(Some(offset + i as u64));
        }
        offset += n as u64;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn content_does_not_depend_on_how_it_is_read() {
        let mut whole = vec![0; 1000];
        fill(7, 0, &mut whole);
        for start in [0, 1, 7, 8, 9, 500] {
            let mut part = vec![0; 100];
            fill(7, start as u64, &mut part);
            assert_eq!(part, whole[start..start + 100]);
        }
    }

    #[test]
    fn mismatch_reports_corruption_and_wrong_length() {
        let mut data = vec![0; 100];
        fill(1, 0, &mut data);
        assert_eq!(first_mismatch(&mut &data[..], 1, 100).unwrap(), None);
        assert_eq!(first_mismatch(&mut &data[..], 1, 99).unwrap(), Some(99));
        assert_eq!(first_mismatch(&mut &data[..], 1, 101).unwrap(), Some(100));
        data[42] ^= 1;
        assert_eq!(first_mismatch(&mut &data[..], 1, 100).unwrap(), Some(42));
    }
}
