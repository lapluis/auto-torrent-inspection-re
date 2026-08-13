use std::{collections::BTreeMap, fmt};

#[derive(Clone, Debug)]
pub enum Value {
    Int(i64),
    Bytes(Vec<u8>),
    List(Vec<Value>),
    Dict(BTreeMap<Vec<u8>, Value>),
}

#[derive(Debug)]
pub struct Error {
    pub offset: usize,
    pub message: String,
}
impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "bencode offset {}: {}", self.offset, self.message)
    }
}
impl std::error::Error for Error {}

pub struct Parsed {
    pub value: Value,
    pub info_range: Option<(usize, usize)>,
}

pub fn parse(data: &[u8]) -> Result<Parsed, Error> {
    let mut p = Parser {
        data,
        pos: 0,
        info_range: None,
    };
    let value = p.value(true)?;
    if p.pos != data.len() {
        return Err(p.err("trailing data"));
    }
    Ok(Parsed {
        value,
        info_range: p.info_range,
    })
}

struct Parser<'a> {
    data: &'a [u8],
    pos: usize,
    info_range: Option<(usize, usize)>,
}
impl Parser<'_> {
    fn err(&self, msg: impl Into<String>) -> Error {
        Error {
            offset: self.pos,
            message: msg.into(),
        }
    }
    fn byte(&self) -> Result<u8, Error> {
        self.data
            .get(self.pos)
            .copied()
            .ok_or_else(|| self.err("unexpected end of file"))
    }
    fn value(&mut self, root: bool) -> Result<Value, Error> {
        match self.byte()? {
            b'i' => self.int(),
            b'l' => self.list(),
            b'd' => self.dict(root),
            b'0'..=b'9' => self.bytes(),
            c => Err(self.err(format!("invalid token 0x{c:02x}"))),
        }
    }
    fn int(&mut self) -> Result<Value, Error> {
        self.pos += 1;
        let start = self.pos;
        while self.byte()? != b'e' {
            self.pos += 1;
        }
        let s = std::str::from_utf8(&self.data[start..self.pos])
            .map_err(|_| self.err("integer is not ASCII"))?;
        if s.is_empty() || s == "-0" || (s.starts_with('0') && s.len() > 1) {
            return Err(self.err("invalid integer"));
        }
        let n = s.parse().map_err(|_| self.err("integer overflow"))?;
        self.pos += 1;
        Ok(Value::Int(n))
    }
    fn bytes(&mut self) -> Result<Value, Error> {
        let start = self.pos;
        while self.byte()?.is_ascii_digit() {
            self.pos += 1;
        }
        if self.byte()? != b':' {
            return Err(self.err("missing byte string colon"));
        }
        let len: usize = std::str::from_utf8(&self.data[start..self.pos])
            .unwrap()
            .parse()
            .map_err(|_| self.err("invalid byte string length"))?;
        self.pos += 1;
        let end = self
            .pos
            .checked_add(len)
            .ok_or_else(|| self.err("length overflow"))?;
        if end > self.data.len() {
            return Err(self.err("truncated byte string"));
        }
        let b = self.data[self.pos..end].to_vec();
        self.pos = end;
        Ok(Value::Bytes(b))
    }
    fn list(&mut self) -> Result<Value, Error> {
        self.pos += 1;
        let mut xs = Vec::new();
        while self.byte()? != b'e' {
            xs.push(self.value(false)?);
        }
        self.pos += 1;
        Ok(Value::List(xs))
    }
    fn dict(&mut self, root: bool) -> Result<Value, Error> {
        self.pos += 1;
        let mut map = BTreeMap::new();
        while self.byte()? != b'e' {
            let key = match self.bytes()? {
                Value::Bytes(x) => x,
                _ => unreachable!(),
            };
            let start = self.pos;
            let value = self.value(false)?;
            let end = self.pos;
            if root && key == b"info" {
                self.info_range = Some((start, end));
            }
            map.insert(key, value);
        }
        self.pos += 1;
        Ok(Value::Dict(map))
    }
}

impl Value {
    pub fn dict(&self) -> Option<&BTreeMap<Vec<u8>, Value>> {
        if let Self::Dict(x) = self {
            Some(x)
        } else {
            None
        }
    }
    pub fn list(&self) -> Option<&[Value]> {
        if let Self::List(x) = self {
            Some(x)
        } else {
            None
        }
    }
    pub fn bytes(&self) -> Option<&[u8]> {
        if let Self::Bytes(x) = self {
            Some(x)
        } else {
            None
        }
    }
    pub fn int(&self) -> Option<i64> {
        if let Self::Int(x) = self {
            Some(*x)
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn parses_and_tracks_info() {
        let p = parse(b"d4:infod4:name3:fooe5:otheri1ee").unwrap();
        assert_eq!(p.info_range, Some((7, 20)));
        assert!(p.value.dict().unwrap().contains_key(b"info".as_slice()));
    }
    #[test]
    fn rejects_trailing_data() {
        assert!(parse(b"i1ee").is_err());
    }
}
