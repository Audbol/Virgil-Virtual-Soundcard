//! Virgil addition: a read-only view of the Dante network. Finds the devices
//! that advertise a control service (mDNS `_netaudio-arc._udp`), then asks
//! each one, over its control protocol (ARC), how many channels it has and
//! what each of its receive channels is subscribed to. Nothing is changed on
//! any device.
//!
//! Request and record layouts follow what Dante devices answer (as also used
//! by network-audio-controller): receive channels come in pages of up to 16
//! (Inferno and Virgil answer 32), 20-byte records whose name fields are
//! offsets from the start of the packet.

use std::{
  collections::BTreeMap,
  net::{IpAddr, Ipv4Addr, SocketAddr},
  str,
  time::Duration,
};

use futures::future::join_all;
use searchfire::{
  discovery::DiscoveryBuilder,
  dns::{
    op::DnsResponse,
    rr::{Name, RecordType},
  },
  net::{IpVersion, TargetInterface},
};
use tokio::{net::UdpSocket, time::timeout};

const SERVICE: [&str; 4] = ["_netaudio-arc", "_udp", "local", ""];
const ARC_START_CODE: u16 = 0x27ff;
const OP_CHANNEL_COUNT: u16 = 0x1000;
const OP_RX_CHANNELS: u16 = 0x3000;
const RESULT_OK: u16 = 0x0001;
const RESULT_MORE: u16 = 0x8112;
const HEADER: usize = 10;
const RX_RECORD: usize = 20;
const MAX_CHANNELS: u16 = 1024;
const MAX_NAME: usize = 64;

#[derive(Debug, Clone, Default)]
pub struct RxChannel {
  pub id: u16,
  pub name: String,
  pub tx_channel: Option<String>,
  pub tx_device: Option<String>,
  /// Receiver status: 0x0101 while audio flows.
  pub rx_status: u16,
  /// Subscription status code (see status_text).
  pub status: u16,
}

#[derive(Debug, Clone, Default)]
pub struct Device {
  pub name: String,
  pub ip: Option<Ipv4Addr>,
  pub port: u16,
  pub manufacturer: String,
  pub model: String,
  pub tx_count: Option<u16>,
  pub rx_count: Option<u16>,
  pub rx: Vec<RxChannel>,
  pub error: Option<String>,
}

/// (state, label): state is one of none, ok, progress, warning, error.
pub fn status_text(status: u16, rx_status: u16) -> (&'static str, &'static str) {
  match status {
    0x0000 => ("none", "Not subscribed"),
    0x0001 if rx_status == 0x0101 => ("ok", "Connected"),
    0x0001 => ("error", "Unresolved: the transmitter is not on the network"),
    0x0002 => ("progress", "Resolved, setting up"),
    0x0003 => ("error", "Resolve failed"),
    0x0004 => ("ok", "Connected (to itself)"),
    0x0005 => ("error", "The transmit channel does not exist"),
    0x0007 => ("progress", "Idle"),
    0x0008 => ("progress", "Setting up the flow"),
    0x0009 => ("ok", "Connected (unicast)"),
    0x000a => ("ok", "Connected (multicast)"),
    0x000e => ("ok", "Connected (manual)"),
    0x000f => ("error", "No connection: could not reach the transmitter"),
    0x0010 => ("error", "Channel format mismatch"),
    0x0011 => ("error", "Multicast flow format mismatch"),
    0x0012 => ("error", "The receiver has no more flows"),
    0x0013 => ("error", "The receiver could not set up the flow"),
    0x0014 => ("error", "The transmitter has no more flows"),
    0x0015 => ("error", "The transmitter could not set up the flow"),
    0x0016 => ("error", "Receive bandwidth exceeded"),
    0x0017 => ("error", "Transmit bandwidth exceeded"),
    0x0018 => ("error", "The transmitter rejected the receiver's address"),
    0x0019 => ("error", "The transmitter rejected the request"),
    0x001a => ("error", "Latency too low for the transmitter"),
    0x001b => ("error", "Clock domain mismatch"),
    0x001c => ("error", "Unsupported feature"),
    0x001d => ("error", "The receiver's link is down"),
    0x001e => ("error", "The transmitter's link is down"),
    0x0020 => ("error", "Invalid channel"),
    0x0021 => ("error", "Transmitter scheduler failure"),
    0x0022 => ("error", "Subscribing to itself is not allowed"),
    0x0023 => ("warning", "Transmitter not ready"),
    0x0024 => ("warning", "Receiver not ready"),
    0x0025 => ("error", "The transmitter has no more unicast flows"),
    0x0026 => ("error", "Encryption not supported by the receiver"),
    _ => ("error", "Unknown status"),
  }
}

fn service_name() -> Name {
  Name::from_labels(SERVICE[..3].iter().map(|s| s.as_bytes())).unwrap()
}

fn first_label(name: &Name) -> Option<String> {
  name.iter().next().map(|l| String::from_utf8_lossy(l).into_owned())
}

fn discovery(listen_ip: Ipv4Addr) -> Option<searchfire::discovery::Discovery> {
  DiscoveryBuilder::new()
    .interface_v4(TargetInterface::Specific(listen_ip))
    .loopback()
    .build(IpVersion::V4)
    .ok()
}

/// What the mDNS answers say about each device (name -> partial device).
fn absorb(responses: &[DnsResponse], devices: &mut BTreeMap<String, Device>, targets: &mut BTreeMap<String, Name>) {
  let svc = service_name();
  let mut hosts: BTreeMap<String, Ipv4Addr> = BTreeMap::new();
  for r in responses {
    for rec in r.answers().iter().chain(r.additionals().iter()) {
      let Some(data) = rec.data() else { continue };
      if let Some(a) = data.as_a() {
        hosts.insert(rec.name().to_lowercase().to_utf8(), *a);
      }
    }
  }
  for r in responses {
    for rec in r.answers().iter().chain(r.additionals().iter()) {
      let Some(data) = rec.data() else { continue };
      if let Some(ptr) = data.as_ptr() {
        if rec.name().to_lowercase() == svc.to_lowercase() {
          if let Some(n) = first_label(ptr) {
            devices.entry(n.clone()).or_insert_with(|| Device { name: n, ..Default::default() });
          }
        }
      } else if let Some(srv) = data.as_srv() {
        let Some(n) = first_label(rec.name()) else { continue };
        if rec.name().num_labels() < 4 || rec.name().trim_to(3).to_lowercase() != svc.to_lowercase() {
          continue;
        }
        let d = devices.entry(n.clone()).or_insert_with(|| Device { name: n.clone(), ..Default::default() });
        d.port = srv.port();
        targets.insert(n, srv.target().clone());
      } else if let Some(txt) = data.as_txt() {
        let Some(n) = first_label(rec.name()) else { continue };
        if rec.name().num_labels() < 4 || rec.name().trim_to(3).to_lowercase() != svc.to_lowercase() {
          continue;
        }
        let d = devices.entry(n.clone()).or_insert_with(|| Device { name: n.clone(), ..Default::default() });
        for t in txt.txt_data().iter() {
          if let Ok(s) = str::from_utf8(t) {
            if let Some((k, v)) = s.split_once('=') {
              match k {
                "mf" => d.manufacturer = v.chars().take(MAX_NAME).collect(),
                "model" => d.model = v.chars().take(MAX_NAME).collect(),
                _ => {}
              }
            }
          }
        }
      }
    }
  }
  for (n, target) in targets.iter() {
    if let (Some(d), Some(ip)) = (devices.get_mut(n), hosts.get(&target.to_lowercase().to_utf8())) {
      d.ip = Some(*ip);
    }
  }
}

/// Devices advertising Dante control, with their addresses where mDNS gave
/// them. Two queries `window` apart: a device that missed the first answers
/// the second.
async fn browse(listen_ip: Ipv4Addr, window: Duration) -> Vec<Device> {
  let mut devices = BTreeMap::new();
  let mut targets = BTreeMap::new();
  let svc = service_name();
  for _ in 0..2 {
    if let Some(d) = discovery(listen_ip) {
      if let Ok(r) = d.collect_query(&[RecordType::PTR], &svc, window).await {
        absorb(&r, &mut devices, &mut targets);
      }
    }
  }
  // Devices whose answer lacked the service or the address: ask for them.
  let missing: Vec<String> =
    devices.values().filter(|d| d.ip.is_none() || d.port == 0).map(|d| d.name.clone()).collect();
  for n in missing {
    let Ok(inst) = Name::from_labels([n.as_bytes(), b"_netaudio-arc", b"_udp", b"local"]) else { continue };
    if let Some(d) = discovery(listen_ip) {
      if let Ok(r) = d.collect_query(&[RecordType::SRV, RecordType::TXT], &inst, window).await {
        absorb(&r, &mut devices, &mut targets);
      }
    }
    let host = targets.get(&n).cloned();
    if let (Some(host), true) = (host, devices.get(&n).is_some_and(|d| d.ip.is_none())) {
      if let Some(d) = discovery(listen_ip) {
        if let Ok(r) = d.collect_query(&[RecordType::A], &host, window).await {
          absorb(&r, &mut devices, &mut targets);
        }
      }
    }
  }
  devices.into_values().collect()
}

fn packet(seq: u16, opcode: u16, content: &[u8]) -> Vec<u8> {
  let mut p = Vec::with_capacity(HEADER + content.len());
  p.extend_from_slice(&ARC_START_CODE.to_be_bytes());
  p.extend_from_slice(&((HEADER + content.len()) as u16).to_be_bytes());
  p.extend_from_slice(&seq.to_be_bytes());
  p.extend_from_slice(&opcode.to_be_bytes());
  p.extend_from_slice(&0u16.to_be_bytes());
  p.extend_from_slice(content);
  p
}

fn u16_at(b: &[u8], i: usize) -> Option<u16> {
  Some(u16::from_be_bytes([*b.get(i)?, *b.get(i + 1)?]))
}

/// A NUL-terminated string at a packet offset (0 = none).
fn string_at(packet: &[u8], offset: u16) -> Option<String> {
  let o = offset as usize;
  if o == 0 || o >= packet.len() {
    return None;
  }
  let end = packet[o..].iter().position(|&b| b == 0).map(|e| o + e).unwrap_or(packet.len());
  let s = String::from_utf8_lossy(&packet[o..end]);
  Some(s.chars().take(MAX_NAME).collect())
}

struct Arc {
  socket: UdpSocket,
  to: SocketAddr,
  seq: u16,
}

impl Arc {
  /// One request, answered by the reply with its sequence number and opcode
  /// (three tries, 400 ms each).
  async fn request(&mut self, opcode: u16, content: &[u8]) -> Option<Vec<u8>> {
    for _ in 0..3 {
      self.seq = self.seq.wrapping_add(1).max(1);
      let seq = self.seq;
      self.socket.send_to(&packet(seq, opcode, content), self.to).await.ok()?;
      let deadline = tokio::time::Instant::now() + Duration::from_millis(400);
      let mut buf = vec![0u8; 2048];
      loop {
        let Ok(Ok((n, from))) = tokio::time::timeout_at(deadline, self.socket.recv_from(&mut buf)).await else {
          break;
        };
        if from.ip() != self.to.ip() || n < HEADER {
          continue;
        }
        let b = &buf[..n];
        if u16_at(b, 4) == Some(seq) && u16_at(b, 6) == Some(opcode) {
          return Some(b.to_vec());
        }
      }
    }
    None
  }
}

/// One page of receive channels from `start` (1-based). `inferno_layout`:
/// the page start in bytes 2..4 of the request, as Inferno reads it; Dante
/// devices read it from bytes 4..6.
fn rx_request(start: u16, inferno_layout: bool) -> Vec<u8> {
  let s = start.to_be_bytes();
  if inferno_layout {
    vec![0, 0, s[0], s[1], 0, 0, 0, 0]
  } else {
    vec![0, 0, 0, 1, s[0], s[1], 0, 0]
  }
}

/// Parses a receive-channel page: (channels, more pages).
fn parse_rx_page(p: &[u8]) -> Option<(Vec<RxChannel>, bool)> {
  let result = u16_at(p, 8)?;
  if result != RESULT_OK && result != RESULT_MORE {
    return None;
  }
  let body = p.get(HEADER..)?;
  let count = *body.get(1)? as usize;
  let mut out = Vec::with_capacity(count);
  for i in 0..count {
    let r = body.get(2 + i * RX_RECORD..2 + (i + 1) * RX_RECORD)?;
    let id = u16_at(r, 0)?;
    if id == 0 {
      return None;
    }
    out.push(RxChannel {
      id,
      tx_channel: string_at(p, u16_at(r, 6)?),
      tx_device: string_at(p, u16_at(r, 8)?),
      name: string_at(p, u16_at(r, 10)?).unwrap_or_else(|| id.to_string()),
      rx_status: u16_at(r, 12)?,
      status: u16_at(r, 14)?,
    });
  }
  Some((out, result == RESULT_MORE))
}

async fn query_device(listen_ip: Ipv4Addr, mut d: Device) -> Device {
  let Some(ip) = d.ip else {
    d.error = Some("no address found".into());
    return d;
  };
  let port = if d.port == 0 { 4440 } else { d.port };
  let socket = match UdpSocket::bind(SocketAddr::new(IpAddr::V4(listen_ip), 0)).await {
    Ok(s) => s,
    Err(e) => {
      d.error = Some(format!("socket: {e}"));
      return d;
    }
  };
  let mut arc = Arc { socket, to: SocketAddr::new(IpAddr::V4(ip), port), seq: rand::random::<u16>() };
  let Some(count) = arc.request(OP_CHANNEL_COUNT, &[0, 0]).await else {
    d.error = Some("did not answer".into());
    return d;
  };
  d.tx_count = u16_at(&count, 12);
  d.rx_count = u16_at(&count, 14);
  let rx_count = d.rx_count.unwrap_or(0).min(MAX_CHANNELS);
  let mut start = 1u16;
  let mut inferno_layout = false;
  while start <= rx_count && d.rx.len() < rx_count as usize {
    let mut page = None;
    for layout in if inferno_layout { [true, true] } else { [false, true] } {
      let Some(resp) = arc.request(OP_RX_CHANNELS, &rx_request(start, layout)).await else { break };
      match parse_rx_page(&resp) {
        // The page must start where asked: an Inferno-based device reads
        // the start elsewhere and answers from channel 1 again.
        Some((chs, more)) if chs.first().map(|c| c.id) == Some(start) => {
          inferno_layout = layout;
          page = Some((chs, more));
          break;
        }
        Some((chs, _)) if chs.is_empty() => {
          page = Some((chs, false));
          break;
        }
        _ => continue,
      }
    }
    let Some((chs, more)) = page else {
      if d.rx.is_empty() {
        d.error = Some("receive channels not readable".into());
      }
      break;
    };
    let Some(last) = chs.last().map(|c| c.id) else { break };
    d.rx.extend(chs);
    if !more && d.rx.len() >= rx_count as usize {
      break;
    }
    start = last.saturating_add(1);
  }
  d
}

/// Finds the devices (about 2 x `window`) and asks each for its receive
/// channels, all at once.
pub async fn scan(listen_ip: Ipv4Addr, window: Duration) -> Vec<Device> {
  let found = browse(listen_ip, window).await;
  let queried = join_all(found.into_iter().map(|d| timeout(Duration::from_secs(20), query_device(listen_ip, d.clone()))))
    .await;
  let mut out: Vec<Device> = queried.into_iter().filter_map(|r| r.ok()).collect();
  out.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
  out
}

fn esc(s: &str, out: &mut String) {
  out.push('"');
  for c in s.chars() {
    match c {
      '"' => out.push_str("\\\""),
      '\\' => out.push_str("\\\\"),
      c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
      c => out.push(c),
    }
  }
  out.push('"');
}

fn opt_str(s: &Option<String>, out: &mut String) {
  match s {
    Some(v) => esc(v, out),
    None => out.push_str("null"),
  }
}

/// The view as JSON: {"devices":[{name, address, port, manufacturer, model,
/// tx_count, rx_count, error, rx:[{id, name, tx_channel, tx_device, status,
/// rx_status, state, label}]}]}. A subscription to "." is to the device
/// itself (tx_device is then its own name).
pub fn to_json(devices: &[Device]) -> String {
  let mut o = String::from("{\"devices\":[");
  for (i, d) in devices.iter().enumerate() {
    if i > 0 {
      o.push(',');
    }
    o.push_str("{\"name\":");
    esc(&d.name, &mut o);
    o.push_str(",\"address\":");
    opt_str(&d.ip.map(|ip| ip.to_string()), &mut o);
    o.push_str(&format!(",\"port\":{}", d.port));
    o.push_str(",\"manufacturer\":");
    esc(&d.manufacturer, &mut o);
    o.push_str(",\"model\":");
    esc(&d.model, &mut o);
    o.push_str(&format!(
      ",\"tx_count\":{},\"rx_count\":{}",
      d.tx_count.map(|v| v.to_string()).unwrap_or("null".into()),
      d.rx_count.map(|v| v.to_string()).unwrap_or("null".into())
    ));
    o.push_str(",\"error\":");
    opt_str(&d.error, &mut o);
    o.push_str(",\"rx\":[");
    for (j, c) in d.rx.iter().enumerate() {
      if j > 0 {
        o.push(',');
      }
      let tx_device = match c.tx_device.as_deref() {
        Some(".") => Some(d.name.clone()),
        other => other.map(|s| s.to_owned()),
      };
      let (state, label) = status_text(c.status, c.rx_status);
      o.push_str(&format!("{{\"id\":{},\"name\":", c.id));
      esc(&c.name, &mut o);
      o.push_str(",\"tx_channel\":");
      opt_str(&c.tx_channel, &mut o);
      o.push_str(",\"tx_device\":");
      opt_str(&tx_device, &mut o);
      o.push_str(&format!(",\"status\":{},\"rx_status\":{},\"state\":", c.status, c.rx_status));
      esc(state, &mut o);
      o.push_str(",\"label\":");
      esc(label, &mut o);
      o.push('}');
    }
    o.push_str("]}");
  }
  o.push_str("]}");
  o
}

#[cfg(test)]
mod tests {
  use super::*;

  // A page as Inferno builds it: [space, count], 20-byte records, strings
  // after them, offsets from the packet start.
  fn page(result: u16, chans: &[(u16, Option<(&str, &str)>, &str, u32)]) -> Vec<u8> {
    let mut p = packet(7, OP_RX_CHANNELS, &[]);
    p[8..10].copy_from_slice(&result.to_be_bytes());
    p.push(chans.len() as u8);
    p.push(chans.len() as u8);
    let table = p.len();
    p.resize(table + chans.len() * RX_RECORD, 0);
    for (i, (id, sub, name, status)) in chans.iter().enumerate() {
      let mut put = |s: &str, p: &mut Vec<u8>| -> u16 {
        let o = p.len() as u16;
        p.extend_from_slice(s.as_bytes());
        p.push(0);
        o
      };
      let (txc, txd) = match sub {
        Some((c, d)) => (put(c, &mut p), put(d, &mut p)),
        None => (0, 0),
      };
      let nm = put(name, &mut p);
      let r = table + i * RX_RECORD;
      p[r..r + 2].copy_from_slice(&id.to_be_bytes());
      p[r + 6..r + 8].copy_from_slice(&txc.to_be_bytes());
      p[r + 8..r + 10].copy_from_slice(&txd.to_be_bytes());
      p[r + 10..r + 12].copy_from_slice(&nm.to_be_bytes());
      p[r + 12..r + 16].copy_from_slice(&status.to_be_bytes());
    }
    p
  }

  #[test]
  fn parses_receive_pages() {
    let p = page(
      RESULT_MORE,
      &[(1, Some(("01", "Tio")), "Left", 0x0101_0009), (2, None, "Right", 0), (3, Some(("CH1", "AVIO")), "3", 1)],
    );
    let (chs, more) = parse_rx_page(&p).unwrap();
    assert!(more);
    assert_eq!(chs.len(), 3);
    assert_eq!((chs[0].tx_channel.as_deref(), chs[0].tx_device.as_deref()), (Some("01"), Some("Tio")));
    assert_eq!(status_text(chs[0].status, chs[0].rx_status).0, "ok");
    assert_eq!((chs[1].tx_channel.as_deref(), status_text(chs[1].status, chs[1].rx_status).0), (None, "none"));
    assert_eq!(status_text(chs[2].status, chs[2].rx_status), ("error", "Unresolved: the transmitter is not on the network"));
    // Truncated or failed answers are refused, not misread.
    assert!(parse_rx_page(&p[..HEADER + 2 + 10]).is_none());
    let mut bad = p.clone();
    bad[8..10].copy_from_slice(&0x0002u16.to_be_bytes());
    assert!(parse_rx_page(&bad).is_none());
    // Offsets past the end are no name.
    assert_eq!(string_at(&p, 0xffff), None);
  }

  #[test]
  fn request_layouts() {
    assert_eq!(rx_request(17, false), vec![0, 0, 0, 1, 0, 17, 0, 0]);
    assert_eq!(rx_request(33, true), vec![0, 0, 0, 33, 0, 0, 0, 0]);
    // Inferno's own server reads the start from bytes 2..4.
    assert_eq!(crate::protocol::proto_arc::extract_start_index(&rx_request(33, true)), Some(32));
  }

  #[test]
  fn json_escapes_and_self_subscriptions() {
    let d = Device {
      name: "Pi \"5\"".into(),
      ip: Some(Ipv4Addr::new(10, 0, 0, 2)),
      port: 4440,
      tx_count: Some(2),
      rx_count: Some(1),
      rx: vec![RxChannel {
        id: 1,
        name: "In".into(),
        tx_channel: Some("Out".into()),
        tx_device: Some(".".into()),
        rx_status: 0,
        status: 4,
      }],
      ..Default::default()
    };
    let j = to_json(&[d]);
    assert!(j.contains("\"name\":\"Pi \\\"5\\\"\""));
    assert!(j.contains("\"tx_device\":\"Pi \\\"5\\\"\""));
    assert!(j.contains("\"state\":\"ok\""));
    assert!(j.contains("\"address\":\"10.0.0.2\""));
  }
}
