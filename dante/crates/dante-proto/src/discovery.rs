//! Dante's use of DNS-SD: which services a device publishes, with which TXT
//! keys, and how to read another device's channel records.
//!
//! Facts: `docs/protocol-facts.md` section 2, "Dante services". Where released
//! Virgil [vcap] and netaudio [na] publish different values, we use Virgil's:
//! they are known to work with Dante Controller and real devices.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use crate::dns;
use crate::mdns::{self, Responder};
use crate::Error;

/// Routing control (ARC); the instance is the device name.
pub const ARC: [&str; 2] = ["_netaudio-arc", "_udp"];
/// Control and monitoring; the instance is the device name.
pub const CMC: [&str; 2] = ["_netaudio-cmc", "_udp"];
/// Flow control; the instance is the device name.
pub const DBC: [&str; 2] = ["_netaudio-dbc", "_udp"];
/// One instance per transmit channel: `<channel>@<device>`.
pub const CHAN: [&str; 2] = ["_netaudio-chan", "_udp"];
/// Multicast flows ("bundles"), one instance per flow: `<flow>@<device>`
/// (`docs/protocol-facts.md` section 2).
pub const BUND: [&str; 2] = ["_netaudio-bund", "_udp"];

/// The instance label of multicast flow `flow` of `device`: `<flow>@<device>`.
pub fn bund_label(flow: u16, device: &str) -> String {
    format!("{flow}@{device}")
}

/// The name a device claims a multicast flow's group under, so that no
/// other device picks it: the group reversed under `in-addr.local`, such as
/// `224.184.255.239.in-addr.local` for 239.255.184.224, as an A record of
/// its own address (`docs/protocol-facts.md` section 2) [vcap].
pub fn group_name(group: [u8; 4]) -> Result<Vec<u8>, Error> {
    let [a, b, c, d] = group.map(|o| format!("{o}"));
    mdns::local_name(&[&d, &c, &b, &a, "in-addr"])
}

/// The group a claim name gives ([`group_name`] read back):
/// `d.c.b.a.in-addr.local` for a.b.c.d, when that is a multicast group
/// (224.0.0.0/4).
pub fn claimed_group(name: &dns::Name<'_>) -> Option<[u8; 4]> {
    let mut labels = name.labels();
    let mut group = [0u8; 4];
    for i in (0..4).rev() {
        group[i] = octet(labels.next()?)?;
    }
    let (in_addr, local) = (labels.next()?, labels.next()?);
    let claim = labels.next().is_none()
        && in_addr.eq_ignore_ascii_case(b"in-addr")
        && local.eq_ignore_ascii_case(b"local")
        && group[0] & 0xF0 == 0xE0;
    claim.then_some(group)
}

/// The group claims a response announces, each with its TTL: A records
/// named as [`group_name`] makes them. TTL 0 gives the group up, as a
/// transmitter does when its multicast flow is deleted, a second before
/// its chan records lose the flow's `b.<flow>` key
/// (`docs/protocol-facts.md` section 2) [cap]. A query announces none.
pub fn group_claims<'a>(message: &dns::Message<'a>) -> impl Iterator<Item = ([u8; 4], u32)> + 'a {
    let response = message.is_response();
    message
        .answers()
        .filter(move |r| response && r.rtype == dns::TYPE_A && r.class == dns::CLASS_IN)
        .filter_map(|r| Some((claimed_group(&r.name)?, r.ttl)))
}

/// A decimal octet label: 1 to 3 digits, at most 255.
fn octet(label: &[u8]) -> Option<u8> {
    if label.is_empty() || label.len() > 3 || !label.iter().all(u8::is_ascii_digit) {
        return None;
    }
    let n = label.iter().fold(0u16, |n, d| n * 10 + u16::from(d - b'0'));
    u8::try_from(n).ok()
}

/// A multicast flow to publish.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Bundle<'a> {
    /// Its number.
    pub flow: u16,
    /// The transmit channel in each slot.
    pub channels: &'a [u16],
    /// The group it is sent to.
    pub group: [u8; 4],
    /// Its port.
    pub port: u16,
    /// Frames per packet.
    pub frames_per_packet: u16,
}

/// Splits a channel instance label `<channel>@<device>` at its last `@`
/// (a channel name may itself contain one).
pub fn split_channel(label: &str) -> Option<(&str, &str)> {
    let at = label.rfind('@')?;
    let (channel, device) = (&label[..at], &label[at + 1..]);
    if channel.is_empty() || device.is_empty() {
        None
    } else {
        Some((channel, device))
    }
}

/// TXT data under construction: length-prefixed strings.
#[derive(Clone, Debug, Default)]
pub struct TxtBuilder(Vec<u8>);

impl TxtBuilder {
    pub fn new() -> Self {
        TxtBuilder(Vec::new())
    }

    fn string(&mut self, parts: &[&[u8]]) -> Result<&mut Self, Error> {
        let len: usize = parts.iter().map(|p| p.len()).sum();
        self.0.push(u8::try_from(len).map_err(|_| Error::BadValue)?);
        for part in parts {
            self.0.extend_from_slice(part);
        }
        Ok(self)
    }

    /// Adds `key=value`.
    pub fn pair(&mut self, key: &str, value: &str) -> Result<&mut Self, Error> {
        self.string(&[key.as_bytes(), b"=", value.as_bytes()])
    }

    /// Adds a boolean key (no `=`).
    pub fn flag(&mut self, key: &str) -> Result<&mut Self, Error> {
        self.string(&[key.as_bytes()])
    }

    /// The finished data.
    pub fn finish(&self) -> Vec<u8> {
        self.0.clone()
    }
}

/// Frames per packet as a chan TXT gives it: `n`, `default,min` or
/// `default,min-max`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Fpp {
    pub default: u16,
    pub min: Option<u16>,
    pub max: Option<u16>,
}

impl Fpp {
    /// Reads any of the forms seen: `32`, `32,2` (Virgil), `32,16-64`
    /// (netaudio), and a bare range `16-64`.
    pub fn parse(text: &str) -> Option<Fpp> {
        let number = |s: &str| s.trim().parse::<u16>().ok();
        let range = |s: &str| -> Option<(u16, Option<u16>)> {
            match s.split_once('-') {
                Some((low, high)) => Some((number(low)?, Some(number(high)?))),
                None => Some((number(s)?, None)),
            }
        };
        match text.split_once(',') {
            Some((default, rest)) => {
                let (min, max) = range(rest)?;
                Some(Fpp {
                    default: number(default)?,
                    min: Some(min),
                    max,
                })
            }
            None => match range(text)? {
                (only, None) => Some(Fpp {
                    default: only,
                    min: None,
                    max: None,
                }),
                (low, Some(high)) => Some(Fpp {
                    default: low,
                    min: Some(low),
                    max: Some(high),
                }),
            },
        }
    }
}

/// As a chan TXT writes it: `default`, then `,min`, then `-max`.
impl core::fmt::Display for Fpp {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "{}", self.default)?;
        if let Some(min) = self.min {
            write!(f, ",{min}")?;
        }
        if let Some(max) = self.max {
            write!(f, "-{max}")?;
        }
        Ok(())
    }
}

fn number<T: core::str::FromStr>(text: &str) -> Option<T> {
    text.trim().parse().ok()
}

fn hex_u16(text: &str) -> Option<u16> {
    let text = text.trim();
    let digits = text
        .strip_prefix("0x")
        .or_else(|| text.strip_prefix("0X"))
        .unwrap_or(text);
    u16::from_str_radix(digits, 16).ok()
}

/// What a chan TXT record says about a transmit channel. Every field is
/// optional: devices differ, and a RedNet leaves out `dbcp1`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ChanInfo {
    /// 1-based channel number on the device.
    pub id: Option<u16>,
    pub nchan: Option<u16>,
    pub rate: Option<u32>,
    /// Bits per sample (`enc`, else `en`).
    pub encoding: Option<u8>,
    /// `pcm`: bytes per sample and the hex mask after it.
    pub pcm: Option<(u8, u16)>,
    pub fpp: Option<Fpp>,
    pub latency_ns: Option<u32>,
    pub dbcp1: Option<u16>,
    pub dbcp: Option<u16>,
    /// The boolean key `default`: this instance carries the channel's
    /// default name [vcap].
    pub default_name: bool,
    /// The first `b.<flow>=<slot>` key: the channel is in slot `slot`
    /// (1-based) of the device's multicast flow `flow`, published as the
    /// bund instance `<flow>@<device>` (`docs/protocol-facts.md` section 2).
    pub bundle: Option<(u16, u16)>,
}

impl ChanInfo {
    /// Reads a chan TXT record leniently: a value that does not parse is
    /// left out, never an error.
    pub fn parse(txt: &crate::dns::Txt<'_>) -> ChanInfo {
        let pcm = txt.text("pcm").and_then(|v| {
            let (bytes, mask) = v.trim().split_once(' ')?;
            Some((number(bytes)?, hex_u16(mask)?))
        });
        ChanInfo {
            id: txt.text("id").and_then(number),
            nchan: txt.text("nchan").and_then(number),
            rate: txt.text("rate").and_then(number),
            encoding: txt
                .text("enc")
                .and_then(number)
                .or_else(|| txt.text("en").and_then(number)),
            pcm,
            fpp: txt.text("fpp").and_then(Fpp::parse),
            latency_ns: txt.text("latency_ns").and_then(number),
            dbcp1: txt.text("dbcp1").and_then(hex_u16),
            dbcp: txt.text("dbcp").and_then(hex_u16),
            default_name: txt.has("default"),
            bundle: txt.entries().find_map(|(key, value)| {
                let flow = core::str::from_utf8(key.strip_prefix(b"b.")?).ok()?;
                let slot = core::str::from_utf8(value?).ok()?;
                Some((number(flow)?, number(slot)?)).filter(|&(f, s)| f != 0 && s != 0)
            }),
        }
    }
}

/// What a bund TXT record says about a multicast flow, as an AVIO
/// publishes it: `txtvers=1`, `id`, `nchan`, `latency_ns`, `fpp`, `rate`,
/// `enc`, `a.0` (the group) and `p.0` (its port) (`docs/protocol-facts.md`
/// section 2). Every field is optional.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct BundInfo {
    /// The flow's number.
    pub id: Option<u16>,
    /// Its slots.
    pub nchan: Option<u16>,
    pub latency_ns: Option<u32>,
    /// Frames per packet (the default, where a range is given).
    pub fpp: Option<u16>,
    pub rate: Option<u32>,
    /// Bits per sample.
    pub encoding: Option<u8>,
    /// `a.0`: the group the flow is sent to.
    pub group: Option<[u8; 4]>,
    /// `p.0`: its UDP port.
    pub port: Option<u16>,
}

impl BundInfo {
    /// Reads a bund TXT record leniently: a value that does not parse is
    /// left out, never an error.
    pub fn parse(txt: &crate::dns::Txt<'_>) -> BundInfo {
        BundInfo {
            id: txt.text("id").and_then(number),
            nchan: txt.text("nchan").and_then(number),
            latency_ns: txt.text("latency_ns").and_then(number),
            fpp: txt.text("fpp").and_then(Fpp::parse).map(|f| f.default),
            rate: txt.text("rate").and_then(number),
            encoding: txt.text("enc").and_then(number),
            group: txt.text("a.0").and_then(ipv4),
            port: txt.text("p.0").and_then(number),
        }
    }
}

/// A dotted IPv4 address.
fn ipv4(text: &str) -> Option<[u8; 4]> {
    let mut out = [0u8; 4];
    let mut parts = text.trim().split('.');
    for octet in &mut out {
        let part = parts.next()?;
        if part.is_empty() || !part.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        *octet = part.parse().ok()?;
    }
    parts.next().is_none().then_some(out)
}

/// A transmit channel to publish.
#[derive(Clone, Copy, Debug)]
pub struct TxChannel<'a> {
    /// The default name, such as `01`.
    pub default_name: &'a str,
    /// The current name; published as a second instance when it differs.
    pub name: &'a str,
}

/// What a device publishes. [`Device::new`] fills in Virgil's values.
#[derive(Clone, Debug)]
pub struct Device<'a> {
    pub name: &'a str,
    pub arc_port: u16,
    pub cmc_port: u16,
    /// Flow control: the port of the dbc and chan records.
    pub dbc_port: u16,
    /// cmc `id`: written as 16 hex digits.
    pub id: [u8; 8],
    pub process: u32,
    pub manufacturer: &'a str,
    pub model: &'a str,
    pub rate: u32,
    /// Bits per sample.
    pub encoding: u8,
    /// `pcm`, such as `3 e`.
    pub pcm: &'a str,
    /// `fpp`, such as `32,2`.
    pub fpp: Fpp,
    pub latency_ns: u32,
    pub channels: &'a [TxChannel<'a>],
    /// Multicast flows: a `_netaudio-bund` instance each, and `b.<flow>` in
    /// the chan TXT of their channels.
    pub bundles: &'a [Bundle<'a>],
}

/// Version keys Virgil 0.8.7 publishes [vcap].
const ARCP_VERS: &str = "2.7.41";
const ARCP_MIN: &str = "0.2.4";
const ROUTER_VERS: &str = "4.0.2";
const CMCP_VERS: &str = "1.2.0";
const CMCP_MIN: &str = "1.0.0";
const SERVER_VERS: &str = "4.0.2";
/// cmc `channels`, as Virgil sends it; its meaning is not known [vcap].
const CMC_CHANNELS: &str = "0x6000004d";
/// `dbcp1` (flow-control revision) [na, vcap]; chan `dbcp` as Virgil sends
/// it [vcap]; dbc `dbcp` as netaudio sends it (Virgil has no dbc) [na].
const DBCP1: &str = "0x1102";
const CHAN_DBCP: &str = "0x1004";
const DBC_DBCP: &str = "0x1102";

impl<'a> Device<'a> {
    /// A device with the standard ports (4440, 8800, 4455) and the formats
    /// Virgil publishes: 48 kHz, 24 bits, `pcm=3 e`, `fpp=32,2`, 4 ms.
    pub fn new(
        name: &'a str,
        id: [u8; 8],
        manufacturer: &'a str,
        model: &'a str,
        channels: &'a [TxChannel<'a>],
    ) -> Self {
        Device {
            name,
            arc_port: crate::arc::PORT,
            cmc_port: 8800,
            dbc_port: crate::flow::PORT,
            id,
            process: 0,
            manufacturer,
            model,
            rate: 48_000,
            encoding: 24,
            pcm: "3 e",
            fpp: Fpp {
                default: 32,
                min: Some(2),
                max: None,
            },
            latency_ns: 4_000_000,
            channels,
            bundles: &[],
        }
    }

    /// arc TXT.
    pub fn arc_txt(&self) -> Result<Vec<u8>, Error> {
        Ok(TxtBuilder::new()
            .pair("arcp_vers", ARCP_VERS)?
            .pair("arcp_min", ARCP_MIN)?
            .pair("router_vers", ROUTER_VERS)?
            .pair("mf", self.manufacturer)?
            .pair("model", self.model)?
            .finish())
    }

    /// cmc TXT.
    pub fn cmc_txt(&self) -> Result<Vec<u8>, Error> {
        let mut id = [0u8; 16];
        for (i, byte) in self.id.iter().enumerate() {
            id[2 * i] = b"0123456789abcdef"[usize::from(byte >> 4)];
            id[2 * i + 1] = b"0123456789abcdef"[usize::from(byte & 15)];
        }
        let id = core::str::from_utf8(&id).map_err(|_| Error::BadText)?;
        let mut process = [0u8; 10];
        Ok(TxtBuilder::new()
            .pair("id", id)?
            .pair("process", decimal(u64::from(self.process), &mut process))?
            .pair("cmcp_vers", CMCP_VERS)?
            .pair("cmcp_min", CMCP_MIN)?
            .pair("server_vers", SERVER_VERS)?
            .pair("channels", CMC_CHANNELS)?
            .pair("mf", self.manufacturer)?
            .pair("model", self.model)?
            .finish())
    }

    /// dbc TXT.
    pub fn dbc_txt(&self) -> Result<Vec<u8>, Error> {
        Ok(TxtBuilder::new()
            .pair("dbcp1", DBCP1)?
            .pair("dbcp", DBC_DBCP)?
            .finish())
    }

    /// chan TXT for channel `id` (1-based).
    pub fn chan_txt(&self, id: u16, default_name: bool) -> Result<Vec<u8>, Error> {
        let mut digits = [[0u8; 20]; 4];
        let [a, b, c, d] = &mut digits;
        let nchan = u16::try_from(self.channels.len()).map_err(|_| Error::BadCount)?;
        let mut txt = TxtBuilder::new();
        txt.pair("txtvers", "2")?
            .pair("dbcp1", DBCP1)?
            .pair("dbcp", CHAN_DBCP)?
            .pair("id", decimal(u64::from(id), a))?
            .pair("rate", decimal(u64::from(self.rate), b))?
            .pair("pcm", self.pcm)?
            .pair("enc", decimal(u64::from(self.encoding), c))?
            .pair("en", decimal(u64::from(self.encoding), c))?
            .pair("latency_ns", decimal(u64::from(self.latency_ns), d))?
            .pair("fpp", &format!("{}", self.fpp))?
            .pair("nchan", decimal(u64::from(nchan), a))?;
        if default_name {
            txt.flag("default")?;
        }
        // `b.<flow>=<slot>` for each multicast flow the channel is in, after
        // the rest, as released Virgil writes it [vcap].
        for bundle in self.bundles {
            if let Some(slot) = bundle.channels.iter().position(|&c| c == id) {
                txt.pair(&format!("b.{}", bundle.flow), &format!("{}", slot + 1))?;
            }
        }
        Ok(txt.finish())
    }

    /// bund TXT for multicast flow `bundle`, with the keys and order the
    /// AVIO publishes (`docs/protocol-facts.md` section 2).
    pub fn bund_txt(&self, bundle: &Bundle<'_>) -> Result<Vec<u8>, Error> {
        let [a, b, c, d] = bundle.group;
        let nchan = bundle.channels.len();
        Ok(TxtBuilder::new()
            .pair("txtvers", "1")?
            .pair("id", &format!("{}", bundle.flow))?
            .pair("nchan", &format!("{nchan}"))?
            .pair("latency_ns", &format!("{}", self.latency_ns))?
            .pair("fpp", &format!("{}", bundle.frames_per_packet))?
            .pair("rate", &format!("{}", self.rate))?
            .pair("enc", &format!("{}", self.encoding))?
            .pair("a.0", &format!("{a}.{b}.{c}.{d}"))?
            .pair("p.0", &format!("{}", bundle.port))?
            .finish())
    }

    /// Adds every record to `responder`: arc, cmc and dbc under the device
    /// name, per transmit channel a chan instance under its default name
    /// and, if different, under its current name, and per multicast flow a
    /// bund instance and the claim of its group ([`group_name`]).
    pub fn publish(&self, responder: &mut Responder, now: u64) -> Result<(), Error> {
        responder.add_service(self.name, &ARC, self.arc_port, &self.arc_txt()?, now)?;
        responder.add_service(self.name, &CMC, self.cmc_port, &self.cmc_txt()?, now)?;
        responder.add_service(self.name, &DBC, self.dbc_port, &self.dbc_txt()?, now)?;
        let mut label = Vec::new();
        for (index, channel) in self.channels.iter().enumerate() {
            let id = u16::try_from(index + 1).map_err(|_| Error::BadCount)?;
            let names = [(channel.default_name, true), (channel.name, false)];
            for (name, default) in names {
                if !default && name == channel.default_name {
                    continue;
                }
                label.clear();
                label.extend_from_slice(name.as_bytes());
                label.push(b'@');
                label.extend_from_slice(self.name.as_bytes());
                let label = core::str::from_utf8(&label).map_err(|_| Error::BadText)?;
                let txt = self.chan_txt(id, default)?;
                responder.add_service(label, &CHAN, self.dbc_port, &txt, now)?;
            }
        }
        for bundle in self.bundles {
            let txt = self.bund_txt(bundle)?;
            responder.add_service(
                &bund_label(bundle.flow, self.name),
                &BUND,
                self.dbc_port,
                &txt,
                now,
            )?;
            responder.add_alias(&group_name(bundle.group)?, now)?;
        }
        Ok(())
    }
}

/// Writes `value` in decimal into `buf` and returns it as text.
fn decimal(mut value: u64, buf: &mut [u8]) -> &str {
    let mut at = buf.len();
    loop {
        at -= 1;
        buf[at] = b'0' + (value % 10) as u8;
        value /= 10;
        if value == 0 || at == 0 {
            break;
        }
    }
    core::str::from_utf8(&buf[at..]).unwrap_or("0")
}

#[cfg(test)]
mod tests;
