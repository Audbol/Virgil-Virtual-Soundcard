//! DNS messages as mDNS and DNS-SD use them: a parser that borrows the
//! datagram and a writer that compresses names, neither of which allocates.
//!
//! The layout is in `docs/protocol-facts.md` section 2 ([std] RFC 1035, 2782,
//! 6762, 6763).
//!
//! Names come in two forms. A parsed [`Name`] points into a message and may be
//! compressed. A *wire name* is an uncompressed name in a slice of its own:
//! length-prefixed labels ending in a zero byte, as [`encode_name`] builds it.
//! The writer takes wire names and compresses them against what it has already
//! written.

use crate::wire::{u16_at, u32_at};
use crate::Error;

/// mDNS port.
pub const PORT: u16 = 5353;
/// mDNS IPv4 multicast group.
pub const GROUP: [u8; 4] = [224, 0, 0, 251];
/// Size of the message header.
pub const HEADER_LEN: usize = 12;

/// Record type: IPv4 address.
pub const TYPE_A: u16 = 1;
/// Record type: pointer to an instance name.
pub const TYPE_PTR: u16 = 12;
/// Record type: text strings.
pub const TYPE_TXT: u16 = 16;
/// Record type: IPv6 address.
pub const TYPE_AAAA: u16 = 28;
/// Record type: service location.
pub const TYPE_SRV: u16 = 33;
/// Record type: next secure (mDNS uses it to deny other types).
pub const TYPE_NSEC: u16 = 47;
/// Question type: any record.
pub const TYPE_ANY: u16 = 255;
/// Class IN.
pub const CLASS_IN: u16 = 1;
/// Top bit of the class: "unicast response wanted" in a question, "cache
/// flush" in a record.
pub const CLASS_TOP_BIT: u16 = 0x8000;
/// Header flags of an mDNS response (QR and AA).
pub const FLAGS_RESPONSE: u16 = 0x8400;
/// The QR bit: set in responses.
pub const FLAG_QR: u16 = 0x8000;
/// Opcode and response code bits; mDNS ignores messages with either set.
const FLAGS_OPCODE_RCODE: u16 = 0x780F;
/// Longest label.
pub const MAX_LABEL: usize = 63;
/// Longest name, counting the length bytes and the final zero.
pub const MAX_NAME: usize = 255;

/// Most pointers followed in one name. Each must go below the last, so this
/// only bounds the work; real names use one or two.
const MAX_JUMPS: usize = 64;
/// Offsets the writer remembers for compression.
const TABLE: usize = 64;

// ---------------------------------------------------------------------------
// Names in a message
// ---------------------------------------------------------------------------

/// Checks the name at `at` and returns the offset just past it where it is
/// written: after its final zero, or after its first pointer.
///
/// Each pointer must point below the start of the stretch of labels that led
/// to it, so following pointers always ends.
fn check_name(msg: &[u8], at: usize) -> Result<usize, Error> {
    let mut pos = at;
    let mut floor = at;
    let mut end = None;
    let mut wire_len = 1;
    let mut jumps = 0;
    loop {
        let len = *msg.get(pos).ok_or(Error::Truncated)?;
        match len & 0xC0 {
            0x00 if len == 0 => return Ok(end.unwrap_or(pos + 1)),
            0x00 => {
                let len = usize::from(len);
                if msg.len() < pos + 1 + len {
                    return Err(Error::Truncated);
                }
                wire_len += 1 + len;
                if wire_len > MAX_NAME {
                    return Err(Error::BadLength);
                }
                pos += 1 + len;
            }
            0xC0 => {
                let target = usize::from(u16_at(msg, pos).ok_or(Error::Truncated)? & 0x3FFF);
                jumps += 1;
                if target >= floor || jumps > MAX_JUMPS {
                    return Err(Error::BadPointer);
                }
                end.get_or_insert(pos + 2);
                floor = target;
                pos = target;
            }
            _ => return Err(Error::BadValue),
        }
    }
}

/// A name inside a parsed message. It has been checked, so its labels can be
/// read without failing.
#[derive(Clone, Copy, Debug)]
pub struct Name<'a> {
    msg: &'a [u8],
    at: usize,
}

/// The labels of a name, first to last, without length bytes.
#[derive(Clone)]
pub struct Labels<'a> {
    msg: &'a [u8],
    pos: usize,
    jumps: usize,
}

impl<'a> Iterator for Labels<'a> {
    type Item = &'a [u8];

    fn next(&mut self) -> Option<&'a [u8]> {
        loop {
            let len = *self.msg.get(self.pos)?;
            if len & 0xC0 == 0xC0 {
                let target = usize::from(u16_at(self.msg, self.pos)? & 0x3FFF);
                self.jumps += 1;
                if target >= self.pos || self.jumps > MAX_JUMPS {
                    return None;
                }
                self.pos = target;
                continue;
            }
            if len == 0 || len & 0xC0 != 0 {
                return None;
            }
            let start = self.pos + 1;
            let label = self.msg.get(start..start + usize::from(len))?;
            self.pos = start + usize::from(len);
            return Some(label);
        }
    }
}

fn labels_eq<'x, 'y>(
    mut a: impl Iterator<Item = &'x [u8]>,
    mut b: impl Iterator<Item = &'y [u8]>,
) -> bool {
    loop {
        match (a.next(), b.next()) {
            (None, None) => return true,
            (Some(x), Some(y)) if x.eq_ignore_ascii_case(y) => {}
            _ => return false,
        }
    }
}

impl<'a> Name<'a> {
    /// The labels, first to last.
    pub fn labels(&self) -> Labels<'a> {
        Labels {
            msg: self.msg,
            pos: self.at,
            jumps: 0,
        }
    }

    /// The first label (the instance or host part), if the name has one.
    pub fn first(&self) -> Option<&'a [u8]> {
        self.labels().next()
    }

    /// Whether two names are equal, ignoring ASCII case.
    pub fn eq_name(&self, other: &Name<'_>) -> bool {
        labels_eq(self.labels(), other.labels())
    }

    /// Whether this name equals a wire name, ignoring ASCII case.
    pub fn eq_wire(&self, wire: &[u8]) -> bool {
        labels_eq(self.labels(), wire_labels(wire))
    }

    /// Whether this name, without its first `skip` labels, equals a wire name
    /// (ignoring ASCII case). `skip` 1 compares the service part of an
    /// instance name.
    pub fn suffix_eq_wire(&self, skip: usize, wire: &[u8]) -> bool {
        let mut labels = self.labels();
        for _ in 0..skip {
            if labels.next().is_none() {
                return false;
            }
        }
        labels_eq(labels, wire_labels(wire))
    }

    /// Writes the name uncompressed into `out` and returns its length.
    pub fn to_wire(&self, out: &mut [u8]) -> Result<usize, Error> {
        let mut len = 0;
        for label in self.labels() {
            let end = len + 1 + label.len();
            let slot = out.get_mut(len..end).ok_or(Error::NoSpace)?;
            slot[0] = label.len() as u8;
            slot[1..].copy_from_slice(label);
            len = end;
        }
        *out.get_mut(len).ok_or(Error::NoSpace)? = 0;
        Ok(len + 1)
    }
}

/// Writes labels as a dotted name. A dot or backslash inside a label is
/// preceded by a backslash; other bytes outside printable ASCII are written
/// as `\ddd`.
fn write_dotted<'x>(
    f: &mut core::fmt::Formatter<'_>,
    labels: impl Iterator<Item = &'x [u8]>,
) -> core::fmt::Result {
    use core::fmt::Write;
    for label in labels {
        for &b in label {
            match b {
                b'.' | b'\\' => {
                    f.write_char('\\')?;
                    f.write_char(char::from(b))?;
                }
                0x20..=0x7E => f.write_char(char::from(b))?,
                _ => write!(f, "\\{b:03}")?,
            }
        }
        f.write_char('.')?;
    }
    Ok(())
}

impl core::fmt::Display for Name<'_> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write_dotted(f, self.labels())
    }
}

// ---------------------------------------------------------------------------
// Wire names
// ---------------------------------------------------------------------------

/// Builds a wire name from labels and returns its length. Labels must be 1
/// to 63 bytes, the whole name at most 255.
pub fn encode_name(labels: &[&[u8]], out: &mut [u8]) -> Result<usize, Error> {
    let mut len = 0;
    for label in labels {
        if label.is_empty() || label.len() > MAX_LABEL {
            return Err(Error::BadValue);
        }
        let end = len + 1 + label.len();
        if end + 1 > MAX_NAME {
            return Err(Error::BadValue);
        }
        let slot = out.get_mut(len..end).ok_or(Error::NoSpace)?;
        slot[0] = label.len() as u8;
        slot[1..].copy_from_slice(label);
        len = end;
    }
    *out.get_mut(len).ok_or(Error::NoSpace)? = 0;
    Ok(len + 1)
}

/// Checks that `wire` is exactly one uncompressed name.
pub fn check_wire_name(wire: &[u8]) -> Result<(), Error> {
    if wire.len() > MAX_NAME {
        return Err(Error::BadLength);
    }
    let mut pos = 0;
    loop {
        let len = usize::from(*wire.get(pos).ok_or(Error::Truncated)?);
        if len == 0 {
            return if pos + 1 == wire.len() {
                Ok(())
            } else {
                Err(Error::BadLength)
            };
        }
        if len > MAX_LABEL {
            return Err(Error::BadValue);
        }
        pos += 1 + len;
    }
}

/// The labels of a wire name. Stops early if the name is malformed.
pub fn wire_labels(wire: &[u8]) -> impl Iterator<Item = &[u8]> + Clone {
    let mut pos = 0;
    core::iter::from_fn(move || {
        let len = usize::from(*wire.get(pos)?);
        if len == 0 || len > MAX_LABEL {
            return None;
        }
        let label = wire.get(pos + 1..pos + 1 + len)?;
        pos += 1 + len;
        Some(label)
    })
}

/// Whether two wire names are equal, ignoring ASCII case.
pub fn wire_eq(a: &[u8], b: &[u8]) -> bool {
    labels_eq(wire_labels(a), wire_labels(b))
}

/// A wire name, printable as a dotted name.
pub struct Dotted<'a>(pub &'a [u8]);

impl core::fmt::Display for Dotted<'_> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write_dotted(f, wire_labels(self.0))
    }
}

// ---------------------------------------------------------------------------
// TXT data
// ---------------------------------------------------------------------------

/// The strings of a TXT record. Keys compare ignoring ASCII case, and the
/// first string with a key wins ([std] RFC 6763 §6.4). Empty strings are
/// skipped.
#[derive(Clone, Copy, Debug)]
pub struct Txt<'a> {
    data: &'a [u8],
}

impl<'a> Txt<'a> {
    /// Checks that the strings fill `data` exactly. Empty data (no strings at
    /// all) is accepted as well as the single zero byte the RFC asks for.
    pub fn parse(data: &'a [u8]) -> Result<Self, Error> {
        let mut pos = 0;
        while pos < data.len() {
            pos += 1 + usize::from(data[pos]);
        }
        if pos != data.len() {
            return Err(Error::BadLength);
        }
        Ok(Txt { data })
    }

    /// The raw data: length-prefixed strings.
    pub fn bytes(&self) -> &'a [u8] {
        self.data
    }

    /// Every non-empty string, in order.
    pub fn strings(&self) -> impl Iterator<Item = &'a [u8]> + Clone {
        let data = self.data;
        let mut pos = 0;
        core::iter::from_fn(move || loop {
            let len = usize::from(*data.get(pos)?);
            let string = data.get(pos + 1..pos + 1 + len)?;
            pos += 1 + len;
            if !string.is_empty() {
                return Some(string);
            }
        })
    }

    /// Every entry as (key, value); a boolean key has no value.
    pub fn entries(&self) -> impl Iterator<Item = (&'a [u8], Option<&'a [u8]>)> + Clone {
        self.strings()
            .map(|s| match s.iter().position(|&b| b == b'=') {
                Some(i) => (&s[..i], Some(&s[i + 1..])),
                None => (s, None),
            })
            .filter(|(key, _)| !key.is_empty())
    }

    fn find(&self, key: &str) -> Option<Option<&'a [u8]>> {
        self.entries()
            .find(|(k, _)| k.eq_ignore_ascii_case(key.as_bytes()))
            .map(|(_, v)| v)
    }

    /// Whether the key is present, with or without a value.
    pub fn has(&self, key: &str) -> bool {
        self.find(key).is_some()
    }

    /// The value of a key; `None` if it is absent or boolean.
    pub fn value(&self, key: &str) -> Option<&'a [u8]> {
        self.find(key).flatten()
    }

    /// The value of a key as text; `None` if it is absent, boolean or not
    /// UTF-8.
    pub fn text(&self, key: &str) -> Option<&'a str> {
        core::str::from_utf8(self.value(key)?).ok()
    }
}

// ---------------------------------------------------------------------------
// Questions and records
// ---------------------------------------------------------------------------

/// A question.
#[derive(Clone, Copy, Debug)]
pub struct Question<'a> {
    pub name: Name<'a>,
    pub qtype: u16,
    /// The class without its top bit.
    pub class: u16,
    /// The top bit of the class: the asker wants a unicast reply (QU).
    pub unicast: bool,
}

/// Record data, decoded for the types mDNS uses.
#[derive(Clone, Copy, Debug)]
pub enum RData<'a> {
    A([u8; 4]),
    Ptr(Name<'a>),
    Srv {
        priority: u16,
        weight: u16,
        port: u16,
        target: Name<'a>,
    },
    Txt(Txt<'a>),
    /// Any other type, undecoded.
    Other(&'a [u8]),
}

/// A resource record.
#[derive(Clone, Copy, Debug)]
pub struct Record<'a> {
    pub name: Name<'a>,
    pub rtype: u16,
    /// The class without its top bit.
    pub class: u16,
    /// The top bit of the class: the record replaces cached records of the
    /// same name and type.
    pub cache_flush: bool,
    pub ttl: u32,
    pub data: RData<'a>,
}

impl Record<'_> {
    /// Whether this record carries the same data as `ours` (names compared
    /// ignoring ASCII case, other data byte for byte). A type mismatch is
    /// never equal.
    pub fn data_eq(&self, ours: &RDataOut<'_>) -> bool {
        match (&self.data, ours) {
            (RData::A(a), RDataOut::A(b)) => a == b,
            (RData::Ptr(n), RDataOut::Ptr(w)) => n.eq_wire(w),
            (
                RData::Srv {
                    priority,
                    weight,
                    port,
                    target,
                },
                RDataOut::Srv {
                    priority: p,
                    weight: w,
                    port: o,
                    target: t,
                },
            ) => priority == p && weight == w && port == o && target.eq_wire(t),
            (RData::Txt(a), RDataOut::Txt(b)) => {
                a.data == *b || (a.data.is_empty() || a.data == [0]) && (b.is_empty() || *b == [0])
            }
            (RData::Other(a), RDataOut::Raw(b)) => a == b,
            _ => false,
        }
    }
}

fn question_at(msg: &[u8], pos: usize) -> Result<(Question<'_>, usize), Error> {
    let end = check_name(msg, pos)?;
    let qtype = u16_at(msg, end).ok_or(Error::Truncated)?;
    let class = u16_at(msg, end + 2).ok_or(Error::Truncated)?;
    let question = Question {
        name: Name { msg, at: pos },
        qtype,
        class: class & !CLASS_TOP_BIT,
        unicast: class & CLASS_TOP_BIT != 0,
    };
    Ok((question, end + 4))
}

fn rdata_at(msg: &[u8], rtype: u16, start: usize, len: usize) -> Result<RData<'_>, Error> {
    let end = start + len;
    let name_in = |at: usize| -> Result<Name<'_>, Error> {
        if check_name(msg, at)? > end {
            return Err(Error::BadLength);
        }
        Ok(Name { msg, at })
    };
    Ok(match rtype {
        TYPE_A => {
            let a: [u8; 4] = msg[start..end].try_into().map_err(|_| Error::BadLength)?;
            RData::A(a)
        }
        TYPE_PTR => RData::Ptr(name_in(start)?),
        TYPE_SRV => {
            if len < 7 {
                return Err(Error::BadLength);
            }
            let field = |i: usize| u16_at(msg, start + i).ok_or(Error::Truncated);
            RData::Srv {
                priority: field(0)?,
                weight: field(2)?,
                port: field(4)?,
                target: name_in(start + 6)?,
            }
        }
        TYPE_TXT => RData::Txt(Txt::parse(&msg[start..end])?),
        _ => RData::Other(&msg[start..end]),
    })
}

fn record_at(msg: &[u8], pos: usize) -> Result<(Record<'_>, usize), Error> {
    let end = check_name(msg, pos)?;
    let rtype = u16_at(msg, end).ok_or(Error::Truncated)?;
    let class = u16_at(msg, end + 2).ok_or(Error::Truncated)?;
    let ttl = u32_at(msg, end + 4).ok_or(Error::Truncated)?;
    let len = usize::from(u16_at(msg, end + 8).ok_or(Error::Truncated)?);
    let start = end + 10;
    if msg.len() < start + len {
        return Err(Error::Truncated);
    }
    let record = Record {
        name: Name { msg, at: pos },
        rtype,
        class: class & !CLASS_TOP_BIT,
        cache_flush: class & CLASS_TOP_BIT != 0,
        ttl,
        data: rdata_at(msg, rtype, start, len)?,
    };
    Ok((record, start + len))
}

// ---------------------------------------------------------------------------
// Messages
// ---------------------------------------------------------------------------

/// The sections that hold records.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Section {
    Answer = 1,
    Authority = 2,
    Additional = 3,
}

/// A parsed message. Every question and record was checked by
/// [`Message::parse`]; the iterators cannot fail.
#[derive(Clone, Copy, Debug)]
pub struct Message<'a> {
    msg: &'a [u8],
    pub id: u16,
    pub flags: u16,
    counts: [u16; 4],
    starts: [usize; 4],
}

/// Iterates the questions of a message.
#[derive(Clone)]
pub struct Questions<'a> {
    msg: &'a [u8],
    pos: usize,
    left: u16,
}

impl<'a> Iterator for Questions<'a> {
    type Item = Question<'a>;

    fn next(&mut self) -> Option<Question<'a>> {
        if self.left == 0 {
            return None;
        }
        let (question, next) = question_at(self.msg, self.pos).ok()?;
        self.pos = next;
        self.left -= 1;
        Some(question)
    }
}

/// Iterates records of one or more consecutive sections.
#[derive(Clone)]
pub struct Records<'a> {
    msg: &'a [u8],
    pos: usize,
    left: usize,
}

impl<'a> Iterator for Records<'a> {
    type Item = Record<'a>;

    fn next(&mut self) -> Option<Record<'a>> {
        if self.left == 0 {
            return None;
        }
        let (record, next) = record_at(self.msg, self.pos).ok()?;
        self.pos = next;
        self.left -= 1;
        Some(record)
    }
}

impl<'a> Message<'a> {
    /// Parses and checks a whole message. Bytes after the last record are
    /// ignored. A message with a nonzero opcode or response code is
    /// [`Error::WrongKind`]: mDNS ignores those ([std] RFC 6762 §18.3, §18.11).
    pub fn parse(msg: &'a [u8]) -> Result<Self, Error> {
        if msg.len() < HEADER_LEN {
            return Err(Error::Truncated);
        }
        let field = |i: usize| u16_at(msg, i).ok_or(Error::Truncated);
        let id = field(0)?;
        let flags = field(2)?;
        if flags & FLAGS_OPCODE_RCODE != 0 {
            return Err(Error::WrongKind);
        }
        let counts = [field(4)?, field(6)?, field(8)?, field(10)?];
        let mut starts = [HEADER_LEN; 4];
        let mut pos = HEADER_LEN;
        for _ in 0..counts[0] {
            pos = question_at(msg, pos)?.1;
        }
        for section in 1..4 {
            starts[section] = pos;
            for _ in 0..counts[section] {
                pos = record_at(msg, pos)?.1;
            }
        }
        Ok(Message {
            msg,
            id,
            flags,
            counts,
            starts,
        })
    }

    /// The datagram.
    pub fn bytes(&self) -> &'a [u8] {
        self.msg
    }

    /// Whether this is a response (QR set).
    pub fn is_response(&self) -> bool {
        self.flags & FLAG_QR != 0
    }

    /// The questions.
    pub fn questions(&self) -> Questions<'a> {
        Questions {
            msg: self.msg,
            pos: HEADER_LEN,
            left: self.counts[0],
        }
    }

    /// The records of one section.
    pub fn section(&self, section: Section) -> Records<'a> {
        let i = section as usize;
        Records {
            msg: self.msg,
            pos: self.starts[i],
            left: usize::from(self.counts[i]),
        }
    }

    /// The answers.
    pub fn answers(&self) -> Records<'a> {
        self.section(Section::Answer)
    }

    /// The authority records (proposed records, in a probe).
    pub fn authorities(&self) -> Records<'a> {
        self.section(Section::Authority)
    }

    /// The additional records.
    pub fn additionals(&self) -> Records<'a> {
        self.section(Section::Additional)
    }

    /// Answers, authority and additional records, in that order.
    pub fn records(&self) -> Records<'a> {
        Records {
            msg: self.msg,
            pos: self.starts[1],
            left: usize::from(self.counts[1])
                + usize::from(self.counts[2])
                + usize::from(self.counts[3]),
        }
    }
}

// ---------------------------------------------------------------------------
// Writing
// ---------------------------------------------------------------------------

/// Record data to write. Names are wire names.
#[derive(Clone, Copy, Debug)]
pub enum RDataOut<'a> {
    A([u8; 4]),
    Ptr(&'a [u8]),
    Srv {
        priority: u16,
        weight: u16,
        port: u16,
        target: &'a [u8],
    },
    /// Length-prefixed strings. Empty data is written as one zero byte.
    Txt(&'a [u8]),
    /// Data of any other type, as is.
    Raw(&'a [u8]),
}

/// A point the writer can return to.
#[derive(Clone, Copy, Debug)]
pub struct Mark {
    len: usize,
    counts: [u16; 4],
    entries: usize,
    section: usize,
}

/// Writes a message into a caller-supplied buffer. Questions come first,
/// then records in section order. Names are compressed against labels
/// written before them, except an SRV target, which is written whole.
pub struct MessageWriter<'a> {
    buf: &'a mut [u8],
    len: usize,
    counts: [u16; 4],
    section: usize,
    table: [u16; TABLE],
    entries: usize,
}

impl<'a> MessageWriter<'a> {
    /// Starts a message with the given id and flags.
    pub fn new(buf: &'a mut [u8], id: u16, flags: u16) -> Result<Self, Error> {
        let header = buf.get_mut(..HEADER_LEN).ok_or(Error::NoSpace)?;
        header.fill(0);
        header[0..2].copy_from_slice(&id.to_be_bytes());
        header[2..4].copy_from_slice(&flags.to_be_bytes());
        Ok(MessageWriter {
            buf,
            len: HEADER_LEN,
            counts: [0; 4],
            section: 0,
            table: [0; TABLE],
            entries: 0,
        })
    }

    /// Length written so far: the message, once the last record is in.
    pub fn len(&self) -> usize {
        self.len
    }

    /// Whether nothing but the header has been written.
    pub fn is_empty(&self) -> bool {
        self.len == HEADER_LEN
    }

    /// Questions and records written so far.
    pub fn count(&self) -> usize {
        self.counts.iter().map(|&c| usize::from(c)).sum()
    }

    /// The bytes written so far.
    pub fn bytes(&self) -> &[u8] {
        &self.buf[..self.len]
    }

    /// Remembers the current state, for [`MessageWriter::rollback`].
    pub fn mark(&self) -> Mark {
        Mark {
            len: self.len,
            counts: self.counts,
            entries: self.entries,
            section: self.section,
        }
    }

    /// Drops everything written since `mark`.
    pub fn rollback(&mut self, mark: Mark) {
        self.len = mark.len;
        self.counts = mark.counts;
        self.entries = mark.entries;
        self.section = mark.section;
        self.write_counts();
    }

    fn write_counts(&mut self) {
        for (i, count) in self.counts.iter().enumerate() {
            self.buf[4 + 2 * i..6 + 2 * i].copy_from_slice(&count.to_be_bytes());
        }
    }

    fn put(&mut self, bytes: &[u8]) -> Result<(), Error> {
        let end = self.len + bytes.len();
        self.buf
            .get_mut(self.len..end)
            .ok_or(Error::NoSpace)?
            .copy_from_slice(bytes);
        self.len = end;
        Ok(())
    }

    fn put_u16(&mut self, value: u16) -> Result<(), Error> {
        self.put(&value.to_be_bytes())
    }

    /// Finds an earlier name in the message equal to `suffix`, byte for byte
    /// (compression must not change the case of what we send). Only names
    /// that start before `before` count: the name being written is not
    /// finished, and a pointer into it would loop.
    fn find(&self, suffix: &[u8], before: usize) -> Option<u16> {
        let written = &self.buf[..self.len];
        self.table[..self.entries].iter().copied().find(|&at| {
            if usize::from(at) >= before {
                return false;
            }
            let mut ours = Labels {
                msg: written,
                pos: usize::from(at),
                jumps: 0,
            };
            let mut theirs = wire_labels(suffix);
            loop {
                match (ours.next(), theirs.next()) {
                    (None, None) => return true,
                    (Some(x), Some(y)) if x == y => {}
                    _ => return false,
                }
            }
        })
    }

    fn put_name(&mut self, wire: &[u8], compress: bool) -> Result<(), Error> {
        check_wire_name(wire)?;
        let start = self.len;
        let mut i = 0;
        loop {
            let len = usize::from(wire[i]);
            if len == 0 {
                return self.put(&[0]);
            }
            if compress {
                if let Some(at) = self.find(&wire[i..], start) {
                    return self.put_u16(0xC000 | at);
                }
            }
            let here = self.len;
            self.put(&wire[i..i + 1 + len])?;
            if here < 0x4000 && self.entries < TABLE {
                self.table[self.entries] = here as u16;
                self.entries += 1;
            }
            i += 1 + len;
        }
    }

    /// Adds a question. Questions must come before any record.
    pub fn question(&mut self, name: &[u8], qtype: u16, class: u16) -> Result<(), Error> {
        if self.section != 0 {
            return Err(Error::BadSequence);
        }
        let mark = self.mark();
        let result = self
            .put_name(name, true)
            .and_then(|()| self.put_u16(qtype))
            .and_then(|()| self.put_u16(class));
        self.finish_item(mark, 0, result)
    }

    /// Adds a record to `section`. Sections must be written in order. `class`
    /// includes the cache-flush bit if wanted.
    pub fn record(
        &mut self,
        section: Section,
        name: &[u8],
        rtype: u16,
        class: u16,
        ttl: u32,
        data: &RDataOut<'_>,
    ) -> Result<(), Error> {
        let index = section as usize;
        if index < self.section {
            return Err(Error::BadSequence);
        }
        let mark = self.mark();
        let result = self.record_body(name, rtype, class, ttl, data);
        self.finish_item(mark, index, result)
    }

    fn finish_item(
        &mut self,
        mark: Mark,
        index: usize,
        result: Result<(), Error>,
    ) -> Result<(), Error> {
        let result = result.and_then(|()| {
            self.counts[index] = self.counts[index].checked_add(1).ok_or(Error::BadCount)?;
            Ok(())
        });
        match result {
            Ok(()) => {
                self.section = index;
                self.write_counts();
                Ok(())
            }
            Err(error) => {
                self.rollback(mark);
                Err(error)
            }
        }
    }

    fn record_body(
        &mut self,
        name: &[u8],
        rtype: u16,
        class: u16,
        ttl: u32,
        data: &RDataOut<'_>,
    ) -> Result<(), Error> {
        self.put_name(name, true)?;
        self.put_u16(rtype)?;
        self.put_u16(class)?;
        self.put(&ttl.to_be_bytes())?;
        let length_at = self.len;
        self.put_u16(0)?;
        match *data {
            RDataOut::A(address) => self.put(&address)?,
            RDataOut::Ptr(target) => self.put_name(target, true)?,
            RDataOut::Srv {
                priority,
                weight,
                port,
                target,
            } => {
                self.put_u16(priority)?;
                self.put_u16(weight)?;
                self.put_u16(port)?;
                self.put_name(target, false)?;
            }
            RDataOut::Txt([]) => self.put(&[0])?,
            RDataOut::Txt(strings) => {
                Txt::parse(strings)?;
                self.put(strings)?;
            }
            RDataOut::Raw(bytes) => self.put(bytes)?,
        }
        let length = u16::try_from(self.len - length_at - 2).map_err(|_| Error::NoSpace)?;
        self.buf[length_at..length_at + 2].copy_from_slice(&length.to_be_bytes());
        Ok(())
    }
}

/// Appends one TXT string (`key=value`, or a bare key) to `out` at `len` and
/// returns the new length.
pub fn put_txt_string(out: &mut [u8], len: usize, string: &[&[u8]]) -> Result<usize, Error> {
    let total: usize = string.iter().map(|part| part.len()).sum();
    let size = u8::try_from(total).map_err(|_| Error::BadValue)?;
    let end = len + 1 + total;
    let slot = out.get_mut(len..end).ok_or(Error::NoSpace)?;
    slot[0] = size;
    let mut at = 1;
    for part in string {
        slot[at..at + part.len()].copy_from_slice(part);
        at += part.len();
    }
    Ok(end)
}

#[cfg(test)]
mod tests;
