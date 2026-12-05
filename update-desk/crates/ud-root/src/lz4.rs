//! A bounded LZ4 frame reader for apt's kept-compressed lists (PLAN Task 33
//! Batch 1; ruling P314 point 3).
//!
//! apt keeps an index compressed when `Acquire::GzipIndexes` is set, as
//! `<name>.lz4` in the LZ4 frame format. The origin check reads it to
//! verify the uncompressed bytes against the authenticated Release file's
//! digest and size, so this reader only has to produce bytes; it does not
//! need to trust them. It never writes past `limit` bytes, refuses a
//! dictionary, a skippable or legacy frame and anything malformed, and
//! skips the frame's optional checksums (the caller's SHA-256 comparison is
//! the check). Written here rather than taken as a crate: the wrapper has
//! no compression dependency, and it reads only this one format.

/// Why the bytes could not be read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Lz4Error {
    /// Not an LZ4 frame this reader takes, or malformed.
    Malformed,
    /// It would produce more than the limit.
    TooLarge,
}

const MAGIC: u32 = 0x184D_2204;

fn u32_le(b: &[u8], at: usize) -> Option<u32> {
    let s = b.get(at..at.checked_add(4)?)?;
    Some(u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
}

/// The uncompressed bytes of the LZ4 frames in `input`, one after another,
/// at most `limit` of them.
pub(crate) fn decompress(input: &[u8], limit: usize) -> Result<Vec<u8>, Lz4Error> {
    let mut out: Vec<u8> = Vec::new();
    let mut at = 0usize;
    if input.is_empty() {
        return Err(Lz4Error::Malformed);
    }
    while at < input.len() {
        at = frame(input, at, &mut out, limit)?;
    }
    Ok(out)
}

/// One frame from `at`; the offset after it.
fn frame(input: &[u8], mut at: usize, out: &mut Vec<u8>, limit: usize) -> Result<usize, Lz4Error> {
    let m = Lz4Error::Malformed;
    if u32_le(input, at).ok_or(m)? != MAGIC {
        return Err(m);
    }
    at += 4;
    let flg = *input.get(at).ok_or(m)?;
    let bd = *input.get(at + 1).ok_or(m)?;
    at += 2;
    // Version 01; the reserved bit clear; no dictionary id.
    if flg >> 6 != 0b01 || flg & 0b10 != 0 || flg & 0b1 != 0 {
        return Err(m);
    }
    let block_checksum = flg & 0b1_0000 != 0;
    let content_size = flg & 0b1000 != 0;
    let content_checksum = flg & 0b100 != 0;
    // Block maximum size 4 to 7, the reserved bits clear.
    if bd & 0b1000_1111 != 0 || !(4..=7).contains(&(bd >> 4)) {
        return Err(m);
    }
    let block_max: usize = match bd >> 4 {
        4 => 64 << 10,
        5 => 256 << 10,
        6 => 1 << 20,
        _ => 4 << 20,
    };
    if content_size {
        at = at.checked_add(8).ok_or(m)?;
    }
    // The header checksum byte.
    at = at.checked_add(1).ok_or(m)?;
    if at > input.len() {
        return Err(m);
    }
    loop {
        let word = u32_le(input, at).ok_or(m)?;
        at += 4;
        if word == 0 {
            break;
        }
        let stored = word & 0x8000_0000 != 0;
        let size = usize::try_from(word & 0x7FFF_FFFF).map_err(|_| m)?;
        if size > block_max {
            return Err(m);
        }
        let block = input.get(at..at.checked_add(size).ok_or(m)?).ok_or(m)?;
        at += size;
        if block_checksum {
            at = at.checked_add(4).ok_or(m)?;
        }
        if stored {
            if out.len().saturating_add(block.len()) > limit {
                return Err(Lz4Error::TooLarge);
            }
            out.extend_from_slice(block);
        } else {
            decode_block(block, out, limit)?;
        }
    }
    if content_checksum {
        at = at.checked_add(4).ok_or(m)?;
    }
    if at > input.len() {
        return Err(m);
    }
    Ok(at)
}

/// A length's extension bytes (each 255 adds 255; the first under it ends).
fn extend_len(block: &[u8], at: &mut usize, mut n: usize) -> Result<usize, Lz4Error> {
    loop {
        let b = *block.get(*at).ok_or(Lz4Error::Malformed)?;
        *at += 1;
        n = n.checked_add(usize::from(b)).ok_or(Lz4Error::Malformed)?;
        if b != 255 {
            return Ok(n);
        }
    }
}

/// One compressed block, appended to `out`. A match may reach back into
/// the earlier blocks of the frame (linked blocks), never before `out`'s
/// start.
fn decode_block(block: &[u8], out: &mut Vec<u8>, limit: usize) -> Result<(), Lz4Error> {
    let m = Lz4Error::Malformed;
    let mut at = 0usize;
    loop {
        let token = *block.get(at).ok_or(m)?;
        at += 1;
        let mut lit = usize::from(token >> 4);
        if lit == 15 {
            lit = extend_len(block, &mut at, lit)?;
        }
        let lits = block.get(at..at.checked_add(lit).ok_or(m)?).ok_or(m)?;
        if out.len().saturating_add(lit) > limit {
            return Err(Lz4Error::TooLarge);
        }
        out.extend_from_slice(lits);
        at += lit;
        // The last sequence has literals only.
        if at == block.len() {
            return Ok(());
        }
        let lo = *block.get(at).ok_or(m)?;
        let hi = *block.get(at + 1).ok_or(m)?;
        at += 2;
        let offset = usize::from(u16::from_le_bytes([lo, hi]));
        if offset == 0 || offset > out.len() {
            return Err(m);
        }
        let mut len = usize::from(token & 0x0F);
        if len == 15 {
            len = extend_len(block, &mut at, len)?;
        }
        let len = len.checked_add(4).ok_or(m)?;
        if out.len().saturating_add(len) > limit {
            return Err(Lz4Error::TooLarge);
        }
        // Byte by byte: a match may overlap what it copies.
        let start = out.len() - offset;
        let mut copied = 0;
        while copied < len {
            let b = out[start + copied];
            out.push(b);
            copied += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The 16 bytes apt 3.0 wrote at the start of a kept `.lz4` index on
    /// Debian 13 (a probe of the test VM, a synthetic one-package source),
    /// completed with a hand-made block: magic, FLG `0x40`, BD `0x40`, the
    /// header checksum, then blocks.
    fn frame_of(blocks: &[(&[u8], bool)]) -> Vec<u8> {
        let mut v = vec![0x04, 0x22, 0x4d, 0x18, 0x40, 0x40, 0xc0];
        for (b, stored) in blocks {
            let mut w = u32::try_from(b.len()).unwrap();
            if *stored {
                w |= 0x8000_0000;
            }
            v.extend_from_slice(&w.to_le_bytes());
            v.extend_from_slice(b);
        }
        v.extend_from_slice(&[0, 0, 0, 0]);
        v
    }

    #[test]
    fn a_stored_block_reads_back() {
        let f = frame_of(&[(b"Package: demo-agent\n", true)]);
        assert_eq!(decompress(&f, 1024).unwrap(), b"Package: demo-agent\n");
    }

    #[test]
    fn literals_and_an_overlapping_match() {
        // "abc" then a match of offset 3, length 9: "abcabcabcabc", and
        // the literal-only last sequence every block ends with.
        let block = [0x35, b'a', b'b', b'c', 0x03, 0x00, 0x00];
        let f = frame_of(&[(&block, false)]);
        assert_eq!(decompress(&f, 1024).unwrap(), b"abcabcabcabc");
        // The same with trailing literals.
        let block = [0x35, b'a', b'b', b'c', 0x03, 0x00, 0x20, b'x', b'y'];
        let f = frame_of(&[(&block, false)]);
        assert_eq!(decompress(&f, 1024).unwrap(), b"abcabcabcabcxy");
    }

    #[test]
    fn a_match_reaches_into_the_earlier_block() {
        let first = [0x40, b'd', b'e', b'm', b'o'];
        let second = [0x00, 0x04, 0x00, 0x00];
        let f = frame_of(&[(&first, false), (&second, false)]);
        assert_eq!(decompress(&f, 1024).unwrap(), b"demodemo");
    }

    #[test]
    fn long_lengths_use_extension_bytes() {
        let mut block = vec![0xF0, 5];
        block.extend(std::iter::repeat_n(b'z', 20));
        let f = frame_of(&[(&block, false)]);
        assert_eq!(decompress(&f, 1024).unwrap(), vec![b'z'; 20]);
    }

    #[test]
    fn bounds_and_malformed_input_refuse() {
        let block = [0x35, b'a', b'b', b'c', 0x03, 0x00, 0x00];
        let f = frame_of(&[(&block, false)]);
        assert_eq!(decompress(&f, 11), Err(Lz4Error::TooLarge));
        // A block ending after a match, not literals.
        let unended = [0x35, b'a', b'b', b'c', 0x03, 0x00];
        assert_eq!(
            decompress(&frame_of(&[(&unended, false)]), 1024),
            Err(Lz4Error::Malformed)
        );
        // An offset before the start.
        let bad = [0x15, b'a', 0x05, 0x00];
        assert_eq!(
            decompress(&frame_of(&[(&bad, false)]), 1024),
            Err(Lz4Error::Malformed)
        );
        // Not a frame, a truncated one, a dictionary id, an empty input.
        assert_eq!(decompress(b"Package: x\n", 1024), Err(Lz4Error::Malformed));
        let mut cut = frame_of(&[(b"abc", true)]);
        cut.truncate(cut.len() - 2);
        assert_eq!(decompress(&cut, 1024), Err(Lz4Error::Malformed));
        let mut dict = frame_of(&[(b"abc", true)]);
        dict[4] |= 1;
        assert_eq!(decompress(&dict, 1024), Err(Lz4Error::Malformed));
        assert_eq!(decompress(&[], 1024), Err(Lz4Error::Malformed));
    }
}
