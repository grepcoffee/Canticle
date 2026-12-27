//! Bounded Protocol Buffer wire-format reader for untrusted ProPresenter 7 files.
//!
//! Only the subset needed to walk length-delimited messages is implemented: varints,
//! 32-bit and 64-bit fields, length-delimited payloads, and deprecated groups. Every
//! length is checked against the remaining input, recursion is capped, and a truncated
//! or otherwise malformed buffer returns an error instead of panicking.

use std::cell::Cell;
use std::rc::Rc;

use anyhow::{bail, ensure, Result};

/// Nested messages deeper than this are rejected. Real songs stay well below it.
pub(crate) const MAX_DEPTH: usize = 32;
/// Songs larger than this are rejected before parsing.
pub(crate) const MAX_INPUT: usize = 32 * 1024 * 1024;
const MAX_FIELDS: usize = 1_000_000;

#[derive(Clone, Copy, Debug)]
pub(crate) enum WireValue<'a> {
    Varint(u64),
    Fixed64([u8; 8]),
    Bytes(&'a [u8]),
    Fixed32([u8; 4]),
}

pub(crate) struct Reader<'a> {
    data: &'a [u8],
    pos: usize,
    depth: usize,
    fields: Rc<Cell<usize>>,
    field_limit: usize,
}

impl<'a> Reader<'a> {
    pub(crate) fn new(data: &'a [u8]) -> Result<Self> {
        Self::with_field_limit(data, MAX_FIELDS)
    }

    fn with_field_limit(data: &'a [u8], field_limit: usize) -> Result<Self> {
        ensure!(
            data.len() <= MAX_INPUT,
            "ProPresenter 7 file is larger than the {MAX_INPUT} byte import limit"
        );
        Ok(Self {
            data,
            pos: 0,
            depth: 0,
            fields: Rc::new(Cell::new(0)),
            field_limit,
        })
    }

    /// A reader without the size and field limits, for recognising the format only.
    /// It reads in place, so it is still bounded by the input it is given.
    pub(crate) fn for_detection(data: &'a [u8]) -> Self {
        Self {
            data,
            pos: 0,
            depth: 0,
            fields: Rc::new(Cell::new(0)),
            field_limit: usize::MAX,
        }
    }

    pub(crate) fn nested(&self, data: &'a [u8]) -> Result<Self> {
        ensure!(
            self.depth < MAX_DEPTH,
            "ProPresenter 7 file is nested too deeply"
        );
        Ok(Self {
            data,
            pos: 0,
            depth: self.depth + 1,
            fields: Rc::clone(&self.fields),
            field_limit: self.field_limit,
        })
    }

    pub(crate) fn next_field(&mut self) -> Result<Option<(u32, WireValue<'a>)>> {
        // Loops rather than recurses, so a run of groups cannot grow the stack.
        while self.pos < self.data.len() {
            let fields = self.fields.get().saturating_add(1);
            self.fields.set(fields);
            ensure!(
                fields <= self.field_limit,
                "ProPresenter 7 file has too many fields"
            );
            let key = self.varint()?;
            let field = (key >> 3) as u32;
            let wire = (key & 7) as u8;
            ensure!(
                field != 0,
                "ProPresenter 7 file has an invalid field number"
            );
            let value = match wire {
                0 => WireValue::Varint(self.varint()?),
                1 => WireValue::Fixed64(self.fixed64()?),
                2 => WireValue::Bytes(self.length_delimited()?),
                3 => {
                    self.skip_group(field)?;
                    continue;
                }
                4 => bail!("ProPresenter 7 file has an unexpected group end"),
                5 => WireValue::Fixed32(self.fixed32()?),
                _ => bail!("ProPresenter 7 file has an unsupported protobuf wire type"),
            };
            return Ok(Some((field, value)));
        }
        Ok(None)
    }

    fn varint(&mut self) -> Result<u64> {
        let mut value = 0u64;
        for shift in 0..10 {
            let byte = *self
                .data
                .get(self.pos)
                .ok_or_else(|| anyhow::anyhow!("ProPresenter 7 file ended inside a varint"))?;
            self.pos += 1;
            value |= u64::from(byte & 0x7f) << (shift * 7);
            if byte & 0x80 == 0 {
                return Ok(value);
            }
        }
        bail!("ProPresenter 7 file has an oversized varint")
    }

    fn length_delimited(&mut self) -> Result<&'a [u8]> {
        let len = usize::try_from(self.varint()?)
            .map_err(|_| anyhow::anyhow!("ProPresenter 7 file has an invalid length"))?;
        let end = self
            .pos
            .checked_add(len)
            .ok_or_else(|| anyhow::anyhow!("ProPresenter 7 file has an invalid length"))?;
        ensure!(
            end <= self.data.len(),
            "ProPresenter 7 file has a truncated field"
        );
        let bytes = &self.data[self.pos..end];
        self.pos = end;
        Ok(bytes)
    }

    fn fixed32(&mut self) -> Result<[u8; 4]> {
        self.take_array()
    }

    fn fixed64(&mut self) -> Result<[u8; 8]> {
        self.take_array()
    }

    fn take_array<const N: usize>(&mut self) -> Result<[u8; N]> {
        let end = self
            .pos
            .checked_add(N)
            .ok_or_else(|| anyhow::anyhow!("ProPresenter 7 file has an invalid length"))?;
        ensure!(
            end <= self.data.len(),
            "ProPresenter 7 file has a truncated field"
        );
        let mut out = [0u8; N];
        out.copy_from_slice(&self.data[self.pos..end]);
        self.pos = end;
        Ok(out)
    }

    fn skip_group(&mut self, start_field: u32) -> Result<()> {
        // Field numbers of the groups still open, innermost last.
        let mut open = Vec::new();
        let mut opening = Some(start_field);
        loop {
            if let Some(field) = opening.take() {
                ensure!(
                    self.depth + open.len() < MAX_DEPTH,
                    "ProPresenter 7 file is nested too deeply"
                );
                open.push(field);
            }
            ensure!(
                self.pos < self.data.len(),
                "ProPresenter 7 file has an unclosed group"
            );
            let key = self.varint()?;
            let field = (key >> 3) as u32;
            let wire = (key & 7) as u8;
            match wire {
                0 => {
                    self.varint()?;
                }
                1 => {
                    self.fixed64()?;
                }
                2 => {
                    self.length_delimited()?;
                }
                3 => opening = Some(field),
                4 => {
                    ensure!(
                        open.pop() == Some(field),
                        "ProPresenter 7 file has a mismatched group end"
                    );
                    if open.is_empty() {
                        return Ok(());
                    }
                }
                5 => {
                    self.fixed32()?;
                }
                _ => bail!("ProPresenter 7 file has an unsupported protobuf wire type"),
            }
        }
    }
}

pub(crate) fn as_bytes<'a>(value: WireValue<'a>) -> Option<&'a [u8]> {
    match value {
        WireValue::Bytes(bytes) => Some(bytes),
        _ => None,
    }
}

pub(crate) fn as_str(value: WireValue<'_>) -> Result<Option<&str>> {
    match value {
        WireValue::Bytes(bytes) => {
            Ok(Some(std::str::from_utf8(bytes).map_err(|_| {
                anyhow::anyhow!("ProPresenter 7 file has a non-UTF-8 string")
            })?))
        }
        _ => Ok(None),
    }
}

pub(crate) fn as_f32(value: WireValue<'_>) -> Option<f32> {
    match value {
        WireValue::Fixed32(bytes) => Some(f32::from_le_bytes(bytes)),
        _ => None,
    }
}

pub(crate) fn as_f64(value: WireValue<'_>) -> Option<f64> {
    match value {
        WireValue::Fixed64(bytes) => Some(f64::from_le_bytes(bytes)),
        _ => None,
    }
}

pub(crate) fn as_u32(value: WireValue<'_>) -> Option<u32> {
    match value {
        WireValue::Varint(value) => u32::try_from(value).ok(),
        _ => None,
    }
}

#[cfg(test)]
pub(crate) fn encode_varint(mut value: u64, out: &mut Vec<u8>) {
    while value >= 0x80 {
        out.push((value as u8) | 0x80);
        value >>= 7;
    }
    out.push(value as u8);
}

#[cfg(test)]
pub(crate) fn encode_key(field: u32, wire: u8, out: &mut Vec<u8>) {
    encode_varint((u64::from(field) << 3) | u64::from(wire), out);
}

#[cfg(test)]
pub(crate) fn encode_bytes(field: u32, bytes: &[u8], out: &mut Vec<u8>) {
    encode_key(field, 2, out);
    encode_varint(bytes.len() as u64, out);
    out.extend_from_slice(bytes);
}

#[cfg(test)]
pub(crate) fn encode_string(field: u32, value: &str, out: &mut Vec<u8>) {
    encode_bytes(field, value.as_bytes(), out);
}

#[cfg(test)]
pub(crate) fn encode_message(field: u32, message: &[u8], out: &mut Vec<u8>) {
    encode_bytes(field, message, out);
}

#[cfg(test)]
pub(crate) fn encode_float(field: u32, value: f32, out: &mut Vec<u8>) {
    encode_key(field, 5, out);
    out.extend_from_slice(&value.to_le_bytes());
}

#[cfg(test)]
pub(crate) fn encode_double(field: u32, value: f64, out: &mut Vec<u8>) {
    encode_key(field, 1, out);
    out.extend_from_slice(&value.to_le_bytes());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_truncated_length_delimited_fields() {
        let mut data = Vec::new();
        encode_key(1, 2, &mut data);
        encode_varint(8, &mut data);
        data.extend_from_slice(b"short");
        let mut reader = Reader::new(&data).unwrap();
        assert!(reader.next_field().is_err());
    }

    #[test]
    fn rejects_oversized_input_before_parsing() {
        let data = vec![0u8; MAX_INPUT + 1];
        assert!(Reader::new(&data).is_err());
    }

    #[test]
    fn rejects_deep_nesting() {
        let mut inner = vec![0x08, 0x01];
        for _ in 0..MAX_DEPTH + 2 {
            let mut outer = Vec::new();
            encode_message(1, &inner, &mut outer);
            inner = outer;
        }
        fn walk(reader: &mut Reader<'_>) -> Result<()> {
            while let Some((_, value)) = reader.next_field()? {
                if let Some(bytes) = as_bytes(value) {
                    let mut nested = reader.nested(bytes)?;
                    walk(&mut nested)?;
                }
            }
            Ok(())
        }
        let mut reader = Reader::new(&inner).unwrap();
        assert!(walk(&mut reader).is_err());
    }

    #[test]
    fn nested_fields_count_toward_the_global_limit() {
        let mut nested = Vec::new();
        encode_key(1, 0, &mut nested);
        encode_varint(1, &mut nested);
        encode_key(2, 0, &mut nested);
        encode_varint(2, &mut nested);
        let mut data = Vec::new();
        encode_message(1, &nested, &mut data);

        let mut reader = Reader::with_field_limit(&data, 2).unwrap();
        let (_, value) = reader.next_field().unwrap().unwrap();
        let mut child = reader.nested(as_bytes(value).unwrap()).unwrap();
        assert!(child.next_field().unwrap().is_some());
        assert!(child.next_field().is_err());
        assert_eq!(reader.fields.get(), 3);
    }

    #[test]
    fn a_long_run_of_groups_is_skipped_without_recursion() {
        let mut data = Vec::new();
        for _ in 0..200_000 {
            encode_key(2, 3, &mut data);
            encode_key(2, 4, &mut data);
        }
        encode_key(1, 0, &mut data);
        encode_varint(7, &mut data);
        let mut reader = Reader::new(&data).unwrap();
        assert!(matches!(
            reader.next_field().unwrap(),
            Some((1, WireValue::Varint(7)))
        ));
        assert!(reader.next_field().unwrap().is_none());
    }

    #[test]
    fn deeply_nested_groups_stop_at_the_depth_limit() {
        fn nested_groups(levels: usize) -> Vec<u8> {
            let mut data = Vec::new();
            for _ in 0..levels {
                encode_key(2, 3, &mut data);
            }
            for _ in 0..levels {
                encode_key(2, 4, &mut data);
            }
            data
        }
        let allowed = nested_groups(MAX_DEPTH);
        assert!(Reader::new(&allowed)
            .unwrap()
            .next_field()
            .unwrap()
            .is_none());
        for levels in [MAX_DEPTH + 1, 200_000] {
            let data = nested_groups(levels);
            let error = Reader::new(&data).unwrap().next_field().unwrap_err();
            assert!(error.to_string().contains("nested too deeply"));
        }
    }
}
