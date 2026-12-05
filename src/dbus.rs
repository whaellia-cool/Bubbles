//! Ровно та часть протокола D-Bus, которая нужна для MPRIS.

use std::io::{self, Read};

#[derive(Clone, PartialEq, Debug)]
pub enum Value {
    Str(String),
    Path(String),
    Sig(String),
    Bool(bool),
    U32(u32),
    I64(i64),
    Double(f64),
    List(Vec<String>),
    Dict(Vec<(String, Value)>),
}

impl Value {
    fn signature(&self) -> &'static str {
        match self {
            Value::Str(_) => "s",
            Value::Path(_) => "o",
            Value::Sig(_) => "g",
            Value::Bool(_) => "b",
            Value::U32(_) => "u",
            Value::I64(_) => "x",
            Value::Double(_) => "d",
            Value::List(_) => "as",
            Value::Dict(_) => "a{sv}",
        }
    }

    pub fn str(s: impl Into<String>) -> Self {
        Value::Str(s.into())
    }
}

fn pad(out: &mut Vec<u8>, n: usize) {
    while out.len() % n != 0 {
        out.push(0);
    }
}

fn put_u32(out: &mut Vec<u8>, v: u32) {
    pad(out, 4);
    out.extend(v.to_le_bytes());
}

fn put_str(out: &mut Vec<u8>, s: &str) {
    put_u32(out, s.len() as u32);
    out.extend(s.as_bytes());
    out.push(0);
}

/// Массив: длина, выравнивание под элемент, элементы. Выравнивание в длину не входит.
fn put_array(out: &mut Vec<u8>, align: usize, items: impl FnOnce(&mut Vec<u8>)) {
    put_u32(out, 0);
    let len_at = out.len() - 4;
    pad(out, align);
    let start = out.len();
    items(out);
    let len = (out.len() - start) as u32;
    out[len_at..len_at + 4].copy_from_slice(&len.to_le_bytes());
}

pub fn put(out: &mut Vec<u8>, value: &Value) {
    match value {
        Value::Str(s) | Value::Path(s) => put_str(out, s),
        Value::Sig(s) => {
            out.push(s.len() as u8);
            out.extend(s.as_bytes());
            out.push(0);
        }
        Value::Bool(b) => put_u32(out, *b as u32),
        Value::U32(v) => put_u32(out, *v),
        Value::I64(v) => {
            pad(out, 8);
            out.extend(v.to_le_bytes());
        }
        Value::Double(v) => {
            pad(out, 8);
            out.extend(v.to_le_bytes());
        }
        Value::List(items) => put_array(out, 4, |out| items.iter().for_each(|s| put_str(out, s))),
        Value::Dict(items) => put_array(out, 8, |out| {
            for (key, v) in items {
                pad(out, 8);
                put_str(out, key);
                put_variant(out, v);
            }
        }),
    }
}

pub fn put_variant(out: &mut Vec<u8>, value: &Value) {
    put(out, &Value::Sig(value.signature().into()));
    put(out, value);
}

pub const CALL: u8 = 1;
pub const RETURN: u8 = 2;
pub const ERROR: u8 = 3;
pub const SIGNAL: u8 = 4;

#[derive(Default, Debug)]
pub struct Message {
    pub kind: u8,
    pub flags: u8,
    pub serial: u32,
    pub path: String,
    pub interface: String,
    pub member: String,
    pub error: String,
    pub reply_serial: u32,
    pub destination: String,
    pub sender: String,
    pub signature: String,
    pub body: Vec<u8>,
    pub big_endian: bool,
}

impl Message {
    pub fn encode(&self, serial: u32) -> Vec<u8> {
        let mut out = vec![b'l', self.kind, self.flags, 1];
        put_u32(&mut out, self.body.len() as u32);
        put_u32(&mut out, serial);
        put_array(&mut out, 8, |out| {
            let mut field = |code: u8, value: Value| {
                pad(out, 8);
                out.push(code);
                put_variant(out, &value);
            };
            let texts = [(2u8, &self.interface), (3, &self.member), (4, &self.error), (6, &self.destination)];
            if !self.path.is_empty() {
                field(1, Value::Path(self.path.clone()));
            }
            for (code, text) in texts {
                if !text.is_empty() {
                    field(code, Value::str(text.clone()));
                }
            }
            if self.reply_serial != 0 {
                field(5, Value::U32(self.reply_serial));
            }
            if !self.signature.is_empty() {
                field(8, Value::Sig(self.signature.clone()));
            }
        });
        pad(&mut out, 8);
        out.extend(&self.body);
        out
    }

    pub fn read(from: &mut impl Read) -> io::Result<Message> {
        let mut head = [0u8; 16];
        from.read_exact(&mut head)?;
        let big = head[0] == b'B';
        let word = |at: usize| {
            let b = [head[at], head[at + 1], head[at + 2], head[at + 3]];
            if big { u32::from_be_bytes(b) } else { u32::from_le_bytes(b) }
        };
        let (body_len, fields_len) = (word(4) as usize, word(12) as usize);
        if body_len > 1 << 20 || fields_len > 1 << 16 {
            return Err(io::Error::other("слишком большое сообщение D-Bus"));
        }
        let header_len = (16 + fields_len).next_multiple_of(8);
        let mut data = head.to_vec();
        data.resize(header_len + body_len, 0);
        from.read_exact(&mut data[16..])?;
        let mut msg = Message {
            kind: head[1],
            flags: head[2],
            serial: word(8),
            body: data[header_len..].to_vec(),
            big_endian: big,
            ..Message::default()
        };
        let mut r = Reader { data: &data[..16 + fields_len], at: 16, big };
        while r.at < r.data.len() {
            r.align(8);
            let Some(code) = r.byte() else { break };
            let Some(sig) = r.signature() else { break };
            match sig.as_str() {
                "s" | "o" => {
                    let Some(s) = r.string() else { break };
                    match code {
                        1 => msg.path = s,
                        2 => msg.interface = s,
                        3 => msg.member = s,
                        4 => msg.error = s,
                        6 => msg.destination = s,
                        7 => msg.sender = s,
                        _ => {}
                    }
                }
                "g" => {
                    let Some(s) = r.signature() else { break };
                    if code == 8 {
                        msg.signature = s;
                    }
                }
                "u" => {
                    let Some(v) = r.u32() else { break };
                    if code == 5 {
                        msg.reply_serial = v;
                    }
                }
                _ => break,
            }
        }
        Ok(msg)
    }

    pub fn args(&self) -> Reader<'_> {
        Reader { data: &self.body, at: 0, big: self.big_endian }
    }
}

pub struct Reader<'a> {
    data: &'a [u8],
    at: usize,
    big: bool,
}

impl Reader<'_> {
    fn align(&mut self, n: usize) {
        self.at = self.at.next_multiple_of(n);
    }

    fn take<const N: usize>(&mut self) -> Option<[u8; N]> {
        let mut b: [u8; N] = self.data.get(self.at..self.at + N)?.try_into().ok()?;
        self.at += N;
        if self.big {
            b.reverse();
        }
        Some(b)
    }

    fn byte(&mut self) -> Option<u8> {
        self.take::<1>().map(|b| b[0])
    }

    pub fn u32(&mut self) -> Option<u32> {
        self.align(4);
        self.take().map(u32::from_le_bytes)
    }

    pub fn i64(&mut self) -> Option<i64> {
        self.align(8);
        self.take().map(i64::from_le_bytes)
    }

    pub fn f64(&mut self) -> Option<f64> {
        self.align(8);
        self.take().map(f64::from_le_bytes)
    }

    fn text(&mut self, len: usize) -> Option<String> {
        let s = String::from_utf8(self.data.get(self.at..self.at.checked_add(len)?)?.to_vec()).ok()?;
        self.at += len + 1;
        Some(s)
    }

    pub fn string(&mut self) -> Option<String> {
        let len = self.u32()? as usize;
        self.text(len)
    }

    pub fn signature(&mut self) -> Option<String> {
        let len = self.byte()? as usize;
        self.text(len)
    }
}
