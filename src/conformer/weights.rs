//! Reader for the flat weight file written by `tools/export_conformer.py`.

use std::collections::HashMap;

pub struct Weights {
    tensors: HashMap<String, Vec<f32>>,
    pub vocab: Vec<String>,
}

struct Cursor<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> Cursor<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], String> {
        let end = self.pos.checked_add(n).ok_or("size overflow")?;
        let slice = self.bytes.get(self.pos..end).ok_or("weight file is truncated")?;
        self.pos = end;
        Ok(slice)
    }

    fn u8(&mut self) -> Result<u8, String> {
        Ok(self.take(1)?[0])
    }

    fn u16(&mut self) -> Result<usize, String> {
        let b = self.take(2)?;
        Ok(u16::from_le_bytes([b[0], b[1]]) as usize)
    }

    fn u32(&mut self) -> Result<usize, String> {
        let b = self.take(4)?;
        Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as usize)
    }

    fn floats(&mut self, n: usize, half: bool) -> Result<Vec<f32>, String> {
        if half {
            let raw = self.take(n.checked_mul(2).ok_or("size overflow")?)?;
            let mut data = Self::buffer(n)?;
            for &bytes in raw.as_chunks::<2>().0 {
                let bits = u32::from(u16::from_le_bytes(bytes));
                let sign = (bits & 0x8000) << 16;
                let mantissa = bits & 1023;
                // IEEE binary16 has bias 15 and a 10-bit fraction.
                let magnitude = match (bits >> 10) & 31 {
                    0 => (mantissa as f32 * (1. / 16777216.)).to_bits(),
                    31 => return Err("non-finite half weight".into()),
                    e => ((e + 112) << 23) | (mantissa << 13),
                };
                data.push(f32::from_bits(sign | magnitude));
            }
            return Ok(data);
        }
        let raw = self.take(n.checked_mul(4).ok_or("size overflow")?)?;
        let mut data = Self::buffer(n)?;
        data.extend(raw.chunks_exact(4).map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]])));
        Ok(data)
    }

    // A packed tensor can fit in a wasm32 input buffer but exceed the
    // address space once expanded to f32. Return a model error on failure.
    fn buffer(total: usize) -> Result<Vec<f32>, String> {
        let mut data = Vec::new();
        data.try_reserve_exact(total).map_err(|_| "weight tensor too large")?;
        Ok(data)
    }

    // Inverse of pack_rans in tools/export_conformer.py. Each slot gives
    // the signed weight, frequency, and offset in that symbol's interval.
    fn rans(&mut self, total: usize, scales: &[f32]) -> Result<Vec<f32>, String> {
        const LOW: u32 = 1 << 23;
        const INVALID: &str = "invalid compressed weights";
        let start = self.pos;
        let last = self.u8()?;
        let mut table = vec![(0i8, 0u16, 0u16); 4096];
        let mut used = 0;
        for symbol in 0..=last {
            let freq = self.u16()?;
            let signed = (symbol >> 1) as i8 ^ -((symbol & 1) as i8);
            let slots = table.get_mut(used..used + freq).ok_or(INVALID)?;
            for (offset, slot) in slots.iter_mut().enumerate() {
                *slot = (signed, freq as u16, offset as u16);
            }
            used += freq;
        }
        let size = self.u32()?;
        let mut state = self.u32()? as u32;
        let mut bytes = self.take(size)?.iter();
        // The exporter falls back to plain codes for extreme expansion.
        // Bound allocation before trusting tensor dimensions in custom files.
        if used != 4096 || !(LOW..LOW << 8).contains(&state)
            || total.div_ceil(8) > self.pos - start
        {
            return Err(INVALID.into());
        }
        let cols = total.checked_div(scales.len()).ok_or(INVALID)?;
        let mut data = Self::buffer(total)?;
        for &scale in scales {
            for _ in 0..cols {
                let (q, freq, offset) = table[(state & 4095) as usize];
                data.push(q as f32 * scale);
                state = (state >> 12) * u32::from(freq) + u32::from(offset);
                while state < LOW {
                    state = (state << 8) | u32::from(*bytes.next().ok_or(INVALID)?);
                }
            }
        }
        if state != LOW || !bytes.as_slice().is_empty() {
            return Err(INVALID.into());
        }
        Ok(data)
    }

    fn packed(&mut self, bits: u8, total: usize, scales: &[f32]) -> Result<Vec<f32>, String> {
        // See pack_signed in tools/export_conformer.py. Planes are contiguous
        // across rows, each starting on a byte boundary, low bits first.
        let lo = self.take(total.div_ceil(2))?;
        let hi = self.take(total.div_ceil(4))?;
        let top = if bits == 7 { self.take(total.div_ceil(8))? } else { &[] };
        let cols = total.checked_div(scales.len()).ok_or("packed tensor without rows")?;
        let mut data = Self::buffer(total)?;
        for (row, &scale) in scales.iter().enumerate() {
            for i in row * cols..(row + 1) * cols {
                let mut q = (lo[i / 2] >> (4 * (i % 2))) & 15;
                q |= ((hi[i / 4] >> (2 * (i % 4))) & 3) << 4;
                if bits == 7 {
                    q |= ((top[i / 8] >> (i % 8)) & 1) << 6;
                }
                // Undo zigzag: 0, 1, 2, 3, ... become 0, -1, 1, -2, ...
                let signed = (q >> 1) as i8 ^ -((q & 1) as i8);
                data.push(signed as f32 * scale);
            }
        }
        Ok(data)
    }
}

impl Weights {
    pub fn from_bytes(bytes: &[u8]) -> Result<Weights, String> {
        let mut cur = Cursor { bytes, pos: 0 };
        let magic = cur.take(4)?;
        if magic != b"STTW" && magic != b"VRCW" {
            return Err("not an STT weight file".into());
        }
        if cur.u32()? != 1 {
            return Err("unsupported weight file version".into());
        }
        let count = cur.u32()?;
        let mut tensors = HashMap::new();
        for _ in 0..count {
            let name_len = cur.u16()?;
            let name = String::from_utf8(cur.take(name_len)?.to_vec()).map_err(|_| "bad tensor name")?;
            let tag = cur.u8()?;
            let half = tag & 0x80 != 0;
            let dtype = tag & 0x7f;
            let ndim = cur.u8()? as usize;
            let mut dims = Vec::with_capacity(ndim);
            let mut total = 1usize;
            for _ in 0..ndim {
                let d = cur.u32()?;
                total = total.checked_mul(d).ok_or("size overflow")?;
                dims.push(d);
            }
            let data = match dtype {
                0 => cur.floats(total, half)?,
                3 if !half && name == "fb" && total == 80 * 257 => {
                    let mut bank = vec![0.; total];
                    for _ in 0..cur.u16()? {
                        let index = cur.u16()?;
                        let value = bank.get_mut(index).ok_or("invalid mel index")?;
                        *value = f32::from_bits(cur.u32()? as u32);
                    }
                    bank
                }
                1 => {
                    // int8 values with one scale per row
                    let rows = *dims.first().ok_or("int8 tensor without rows")?;
                    let scales = cur.floats(rows, half)?;
                    let raw = cur.take(total)?;
                    let cols = if rows > 0 { total / rows } else { 0 };
                    let mut data = Cursor::buffer(total)?;
                    for (r, &scale) in scales.iter().enumerate() {
                        data.extend(raw[r * cols..(r + 1) * cols].iter().map(|&q| q as i8 as f32 * scale));
                    }
                    data
                }
                2 | 6 | 7 => {
                    let rows = *dims.first().ok_or("packed tensor without rows")?;
                    let scales = cur.floats(rows, half)?;
                    if dtype == 2 {
                        cur.rans(total, &scales)?
                    } else {
                        cur.packed(dtype, total, &scales)?
                    }
                }
                _ => return Err(format!("unknown data type in tensor {name}")),
            };
            if data.iter().any(|x| !x.is_finite()) {
                return Err(format!("non-finite weight in tensor {name}"));
            }
            tensors.insert(name, data);
        }
        let pieces = cur.u32()?;
        // Every entry takes at least two bytes, so a count larger than that is a damaged file,
        // not a reason to reserve gigabytes up front (which aborts the WebAssembly instance).
        let mut vocab = Vec::with_capacity(pieces.min(bytes.len().saturating_sub(cur.pos) / 2));
        for _ in 0..pieces {
            let len = cur.u16()?;
            vocab.push(String::from_utf8(cur.take(len)?.to_vec()).map_err(|_| "bad vocabulary entry")?);
        }
        Ok(Weights { tensors, vocab })
    }

    /// Removes and returns a tensor, checking that it has `expect` values.
    pub fn take(&mut self, name: &str, expect: usize) -> Result<Vec<f32>, String> {
        let tensor = self.tensors.remove(name).ok_or_else(|| format!("weight file has no tensor {name}"))?;
        if tensor.len() != expect {
            return Err(format!("tensor {name} has {} values, expected {expect}", tensor.len()));
        }
        Ok(tensor)
    }

    /// The number of hidden units is stored in the first projection bias.
    pub fn feed_forward_width(&self) -> Option<usize> {
        self.tensors.get("l0.ff1.l1.b").map(Vec::len)
    }

    /// Number of layers present (`l0.`, `l1.`, ...).
    pub fn layer_count(&self) -> usize {
        (0..).take_while(|i| self.tensors.contains_key(&format!("l{i}.out.norm.w"))).count()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn half_precision_and_sparse_mel_bounds() {
        let bytes = [0u16, 1, 0x3c00, 0xc100, 0x7bff, 0x7c00].map(u16::to_le_bytes);
        let mut cur = Cursor { bytes: bytes.as_flattened(), pos: 0 };
        assert_eq!(cur.floats(5, true).unwrap(), [0., 1. / 16777216., 1., -2.5, 65504.]);
        assert!(cur.floats(1, true).is_err());
        assert!(cur.floats(1, true).is_err());
        let mut file = b"STTW\x01\0\0\0\x01\0\0\0\x02\0fb\x03\x02".to_vec();
        for n in [80u32, 257] {
            file.extend(n.to_le_bytes());
        }
        file.extend([1, 0, 7, 0]); // one nonzero coefficient at index 7
        file.extend(0.25f32.to_le_bytes());
        file.extend(0u32.to_le_bytes());
        let values = Weights::from_bytes(&file).unwrap().take("fb", 80 * 257).unwrap();
        assert_eq!(values[7], 0.25);
        assert_eq!(values.iter().sum::<f32>(), 0.25);
        let index = file.len() - 10;
        file[index..index + 2].fill(255);
        assert!(Weights::from_bytes(&file).is_err());
    }

    #[test]
    fn rejects_unrepresentable_or_nonfinite_weights() {
        assert!(Cursor::buffer(usize::MAX).is_err());
        let mut file = b"STTW\x01\0\0\0\x01\0\0\0\x01\0x\x07\x01\x01\0\0\0".to_vec();
        file.extend_from_slice(&f32::NAN.to_le_bytes());
        file.extend_from_slice(&[2, 0, 0]); // one packed value
        file.extend_from_slice(&0u32.to_le_bytes()); // empty vocab
        assert!(matches!(Weights::from_bytes(&file), Err(e) if e.contains("non-finite")));
    }

    #[test]
    fn rans_matches_python_and_checks_bounds() {
        // pack_rans on two rows of 30 codes with different scales.
        let bytes = [4, 205, 4, 205, 4, 204, 4, 0, 0, 154, 1, 14, 0, 0, 0, 190,
            196, 167, 1, 177, 128, 69, 193, 196, 178, 66, 201, 17, 75, 222, 73, 78, 203];
        let decode = |data: &[u8], n| Cursor { bytes: data, pos: 0 }.rans(n, &[1., 2.]);
        let values = decode(&bytes, 60).unwrap();
        assert_eq!(values[..30], [0., 1., -1., 2., 0.].repeat(6));
        assert_eq!(values[30..], [-2., -2., 2., 2., 0.].repeat(6));
        for n in 0..bytes.len() {
            assert!(decode(&bytes[..n], 60).is_err());
        }
        assert!(decode(&bytes, usize::MAX).is_err());
        assert!(decode(&bytes, 58).is_err());
        for index in [1, 2, 11, 18, 32] {
            let mut bad = bytes;
            bad[index] ^= 255;
            assert!(decode(&bad, 60).is_err());
        }
    }

    #[test]
    fn packed_rows_share_bytes_and_use_separate_scales() {
        // Two five-value rows from pack_signed. Row two starts halfway
        // through a byte, and the final high plane needs padding.
        for (bits, bytes, expected) in [
            (
                6,
                &[0x20, 0xe1, 0x2d, 0xe1, 0x5d, 0xc0, 0x57, 0x01][..],
                [0., 1., -1., 31., -31., 18., -18., 30., -30., -6.],
            ),
            (
                7,
                &[0xed, 0x12, 0x4c, 0x03, 0x12, 0x0f, 0x17, 0x00, 0x6f, 0x00][..],
                [-63., 63., 33., -33., 30., 84., -84., 0., 2., -2.],
            ),
        ] {
            let mut cur = Cursor { bytes, pos: 0 };
            assert_eq!(cur.packed(bits, 10, &[1., 2.]).unwrap(), expected);
            assert_eq!(cur.pos, bytes.len());
            let mut short = Cursor { bytes: &bytes[..bytes.len() - 1], pos: 0 };
            assert!(short.packed(bits, 10, &[1., 2.]).is_err());
        }
    }
}
