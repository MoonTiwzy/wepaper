//! LZ4 block decompression, which is all texture containers use.

use std::fmt;

/// The block is corrupt: it reads past its input, writes past its promised size, or
/// copies from before the start of its output.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Corrupt;

impl fmt::Display for Corrupt {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("corrupt LZ4 block")
    }
}

impl std::error::Error for Corrupt {}

/// Decompresses one LZ4 block that unpacks to exactly `size` bytes.
pub fn decompress(block: &[u8], size: usize) -> Result<Vec<u8>, Corrupt> {
    let mut out = Vec::new();
    decompress_into(block, size, &mut out)?;
    Ok(out)
}

/// Decompresses one LZ4 block that unpacks to exactly `size` bytes into `out`,
/// clearing `out` first and reusing its allocation.
pub fn decompress_into(block: &[u8], size: usize, out: &mut Vec<u8>) -> Result<(), Corrupt> {
    // A block cannot unpack to more than 255 times its length: room is set aside
    // for what it can hold, not for what a header claims.
    out.clear();
    out.reserve(size.min(block.len().saturating_mul(255)));
    let mut at = 0;
    // Reads a length that continues in following bytes while they are 255.
    let extend = |at: &mut usize, mut length: usize| -> Result<usize, Corrupt> {
        if length == 15 {
            loop {
                let byte = *block.get(*at).ok_or(Corrupt)?;
                *at += 1;
                length = length.checked_add(usize::from(byte)).ok_or(Corrupt)?;
                if byte != 255 {
                    break;
                }
            }
        }
        Ok(length)
    };
    while at < block.len() {
        let token = block[at];
        at += 1;
        let literals = extend(&mut at, usize::from(token >> 4))?;
        let lit_end = at.checked_add(literals).ok_or(Corrupt)?;
        let run = block.get(at..lit_end).ok_or(Corrupt)?;
        if size - out.len() < literals {
            return Err(Corrupt);
        }
        out.extend_from_slice(run);
        at = lit_end;
        if at >= block.len() {
            break; // The last sequence is literals only.
        }
        let offset = usize::from(u16::from_le_bytes([block[at], *block.get(at + 1).ok_or(Corrupt)?]));
        at += 2;
        let length = extend(&mut at, usize::from(token & 15))?.checked_add(4).ok_or(Corrupt)?;
        if offset == 0 || offset > out.len() || size - out.len() < length {
            return Err(Corrupt);
        }
        let start = out.len() - offset;
        if offset >= length {
            out.extend_from_within(start..start + length);
        } else {
            // The match overlaps what it writes: it repeats its own output.
            for i in 0..length {
                out.push(out[start + i]);
            }
        }
    }
    if out.len() == size { Ok(()) } else { Err(Corrupt) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decompress_into_reuses_buffer_allocation() {
        // Literal "ABCD" followed by overlapping match (offset 2, length 6 -> "CDCDCD").
        let block = [0x42, b'A', b'B', b'C', b'D', 0x02, 0x00];
        let mut buf = Vec::with_capacity(64);
        let ptr = buf.as_ptr();
        decompress_into(&block, 10, &mut buf).unwrap();
        assert_eq!(buf, b"ABCDCDCDCD");
        assert_eq!(buf.as_ptr(), ptr);
        // Second call reuses the same capacity cleanly.
        decompress_into(&[0x30, b'x', b'y', b'z'], 3, &mut buf).unwrap();
        assert_eq!(buf, b"xyz");
        assert_eq!(buf.as_ptr(), ptr);
    }
}
