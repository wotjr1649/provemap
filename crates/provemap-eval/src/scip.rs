//! The part of the SCIP index format (github.com/sourcegraph/scip, `scip.proto`) the Rust oracle reads, decoded by
//! hand: documents with their path and position encoding, and occurrences with range, symbol and roles.

use anyhow::{Context, Result, bail};

pub struct Document {
    pub path: String,
    /// `PositionEncoding`: 1 is UTF-8 code units from the line start.
    pub encoding: u64,
    pub occurrences: Vec<Occurrence>,
}

pub struct Occurrence {
    /// `[line, start, end]` or `[start line, start, end line, end]`, zero-based.
    pub range: Vec<u32>,
    pub symbol: String,
    pub roles: u64,
}

/// `SymbolRole.Definition`.
pub const DEFINITION: u64 = 1;

enum Field<'a> {
    Varint(u64),
    Bytes(&'a [u8]),
}

fn varint(buf: &mut &[u8]) -> Result<u64> {
    let mut v = 0u64;
    for shift in (0..64).step_by(7) {
        let (&b, rest) = buf.split_first().context("truncated varint")?;
        *buf = rest;
        v |= u64::from(b & 0x7f) << shift;
        if b & 0x80 == 0 {
            return Ok(v);
        }
    }
    bail!("varint longer than 64 bits")
}

fn fields(mut buf: &[u8]) -> Result<Vec<(u64, Field<'_>)>> {
    let mut out = vec![];
    while !buf.is_empty() {
        let key = varint(&mut buf)?;
        match key & 7 {
            0 => out.push((key >> 3, Field::Varint(varint(&mut buf)?))),
            1 | 5 => {
                let n = if key & 7 == 1 { 8 } else { 4 };
                buf = buf.get(n..).context("truncated fixed field")?;
            }
            2 => {
                let n = usize::try_from(varint(&mut buf)?)?;
                let bytes = buf.get(..n).context("truncated field")?;
                out.push((key >> 3, Field::Bytes(bytes)));
                buf = &buf[n..];
            }
            w => bail!("unsupported wire type {w}"),
        }
    }
    Ok(out)
}

/// The documents of a SCIP `Index`.
pub fn decode(index: &[u8]) -> Result<Vec<Document>> {
    let mut docs = vec![];
    for (n, f) in fields(index)? {
        if let (2, Field::Bytes(d)) = (n, f) {
            docs.push(document(d)?);
        }
    }
    Ok(docs)
}

fn document(buf: &[u8]) -> Result<Document> {
    let mut d = Document {
        path: String::new(),
        encoding: 0,
        occurrences: vec![],
    };
    for (n, f) in fields(buf)? {
        match (n, f) {
            (1, Field::Bytes(b)) => d.path = String::from_utf8(b.to_vec())?,
            (2, Field::Bytes(b)) => d.occurrences.push(occurrence(b)?),
            (6, Field::Varint(v)) => d.encoding = v,
            _ => {}
        }
    }
    Ok(d)
}

fn occurrence(buf: &[u8]) -> Result<Occurrence> {
    let mut o = Occurrence {
        range: vec![],
        symbol: String::new(),
        roles: 0,
    };
    for (n, f) in fields(buf)? {
        match (n, f) {
            (1, Field::Bytes(mut packed)) => {
                while !packed.is_empty() {
                    o.range.push(u32::try_from(varint(&mut packed)?)?);
                }
            }
            (1, Field::Varint(v)) => o.range.push(u32::try_from(v)?),
            (2, Field::Bytes(b)) => o.symbol = String::from_utf8(b.to_vec())?,
            (3, Field::Varint(v)) => o.roles = v,
            _ => {}
        }
    }
    if !matches!(o.range.len(), 3 | 4) {
        bail!("an occurrence range has {} numbers", o.range.len());
    }
    Ok(o)
}

#[cfg(test)]
pub mod tests {
    fn varint(mut v: u64, out: &mut Vec<u8>) {
        while v >= 0x80 {
            out.push((v as u8) | 0x80);
            v >>= 7;
        }
        out.push(v as u8);
    }

    fn bytes(field: u64, data: &[u8], out: &mut Vec<u8>) {
        varint(field << 3 | 2, out);
        varint(data.len() as u64, out);
        out.extend_from_slice(data);
    }

    /// `(range, symbol, roles)`
    pub type Occ<'a> = (Vec<u32>, &'a str, u64);

    /// Encodes an index: documents of `(path, occurrences)`, in UTF-8 positions.
    pub fn encode(docs: &[(&str, Vec<Occ>)]) -> Vec<u8> {
        let mut index = vec![];
        bytes(1, b"\x0a\x00", &mut index); // metadata, skipped
        for (path, occurrences) in docs {
            let mut d = vec![];
            bytes(1, path.as_bytes(), &mut d);
            for (range, symbol, roles) in occurrences {
                let mut o = vec![];
                let mut packed = vec![];
                for r in range {
                    varint(u64::from(*r), &mut packed);
                }
                bytes(1, &packed, &mut o);
                bytes(2, symbol.as_bytes(), &mut o);
                varint(3 << 3, &mut o);
                varint(*roles, &mut o);
                varint(5 << 3 | 5, &mut o); // an unknown fixed32 field, skipped
                o.extend_from_slice(&[0; 4]);
                bytes(2, &o, &mut d);
            }
            varint(6 << 3, &mut d);
            varint(1, &mut d);
            bytes(2, &d, &mut index);
        }
        index
    }

    #[test]
    fn an_index_round_trips() {
        let bytes = encode(&[(
            "src\\lib.rs",
            vec![
                (vec![1, 4, 300], "local 0", 1),
                (vec![0, 0, 2, 1], "s a/", 0),
            ],
        )]);
        let docs = super::decode(&bytes).unwrap();
        assert_eq!(docs.len(), 1);
        assert_eq!(
            (docs[0].path.as_str(), docs[0].encoding),
            ("src\\lib.rs", 1)
        );
        let o = &docs[0].occurrences;
        assert_eq!(
            (o[0].range.as_slice(), o[0].symbol.as_str(), o[0].roles),
            (&[1, 4, 300][..], "local 0", 1)
        );
        assert_eq!((o[1].range.as_slice(), o[1].roles), (&[0, 0, 2, 1][..], 0));
        assert!(super::decode(&bytes[..bytes.len() - 3]).is_err());
    }
}
