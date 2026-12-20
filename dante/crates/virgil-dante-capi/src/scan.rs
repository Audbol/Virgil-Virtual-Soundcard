//! `vg_dante_network_scan`: every Dante device mDNS finds on one interface,
//! with its receive channels and their subscriptions over ARC, as the JSON
//! Virgil's control panel reads (`include/virgil_dante.h`).

use std::fmt::Write as _;
use std::net::{Ipv4Addr, SocketAddr, UdpSocket};
use std::time::Duration;

use dante_net::dante_proto::arc::{self, opcode, protocol, ChannelCounts, Header, RxChannelsPage};
use dante_net::dante_proto::discovery;
use dante_net::dante_proto::mdns::Browser;
use dante_net::dante_proto::receive::subscription;
use dante_net::mdns::{Discovery, MdnsSocket};

/// How long to listen for devices.
const BROWSE: Duration = Duration::from_millis(2_500);
/// How long to wait for an ARC answer, and how often to ask.
const REPLY: Duration = Duration::from_millis(300);
const TRIES: usize = 2;
/// Most receive channel pages read from one device (16 channels a page).
const MAX_PAGES: usize = 64;

/// One receive channel.
struct Rx {
    id: u16,
    name: String,
    tx_channel: Option<String>,
    tx_device: Option<String>,
    status: u16,
    rx_status: u16,
}

/// One device.
struct Found {
    name: String,
    address: Option<Ipv4Addr>,
    port: Option<u16>,
    manufacturer: String,
    model: String,
    counts: Option<(u16, u16)>,
    rx: Vec<Rx>,
    error: Option<String>,
}

/// Scans the network on `interface`; the JSON object, or an error.
pub fn scan(interface: Ipv4Addr) -> Result<String, String> {
    let socket = MdnsSocket::bind(interface).map_err(|e| format!("mDNS on {interface}: {e}"))?;
    let seed = u64::from(u32::from(interface)) ^ u64::from(std::process::id()) ^ 0x5ca7;
    let mut browser = Browser::new(seed);
    for service in [discovery::ARC, discovery::CMC] {
        browser.browse(&service, 0).map_err(|e| e.to_string())?;
    }
    let mut discovery = Discovery::new(socket, None, browser);
    discovery.run_for(BROWSE).map_err(|e| e.to_string())?;
    let browser = &discovery.browser;

    let cmc = browser.instances(&discovery::CMC);
    let mut devices: Vec<Found> = browser
        .instances(&discovery::ARC)
        .iter()
        .map(|arc| {
            // Make and model from the arc TXT, else from the cmc TXT
            // (`docs/protocol-facts.md` section 2).
            let text = |key: &str| {
                let of = |i: &dante_net::dante_proto::mdns::Instance| {
                    i.txt().and_then(|t| {
                        t.value(key)
                            .map(|v| String::from_utf8_lossy(v).into_owned())
                    })
                };
                of(arc)
                    .or_else(|| {
                        cmc.iter()
                            .find(|c| c.label.eq_ignore_ascii_case(&arc.label))
                            .and_then(of)
                    })
                    .unwrap_or_default()
            };
            Found {
                name: arc.label.clone(),
                address: arc.address.map(Ipv4Addr::from),
                port: arc.port,
                manufacturer: text("mf"),
                model: text("model"),
                counts: None,
                rx: Vec::new(),
                error: None,
            }
        })
        .collect();
    discovery.shutdown();
    devices.sort_by_key(|d| d.name.to_ascii_lowercase());

    let client = Client::new(interface).map_err(|e| format!("ARC socket on {interface}: {e}"))?;
    for device in &mut devices {
        let (Some(address), Some(port)) = (device.address, device.port) else {
            device.error = Some("no address".into());
            continue;
        };
        if let Err(e) = read(&client, SocketAddr::from((address, port)), device) {
            device.error = Some(e);
        }
    }
    Ok(json(&devices))
}

/// Reads a device's channel counts and receive channels.
fn read(client: &Client, to: SocketAddr, device: &mut Found) -> Result<(), String> {
    let mut out = [0u8; arc::MAX_PACKET];
    let mut reply = [0u8; 2048];
    let header = Header {
        protocol: protocol::ARC,
        sequence: client.next(),
        opcode: opcode::CHANNEL_COUNTS,
        status: arc::status::REQUEST,
    };
    let n = arc::encode_header(&mut out, header).map_err(|e| e.to_string())?;
    let r = client.call(to, &out[..n], &mut reply)?;
    let (_, counts) = ChannelCounts::parse(&reply[..r]).map_err(|e| format!("0x1000: {e}"))?;
    device.counts = Some((counts.tx, counts.rx));

    let mut next = 1u16;
    for _ in 0..MAX_PAGES {
        if next > counts.rx {
            break;
        }
        let n = arc::encode_range_request(
            &mut out,
            protocol::ARC,
            client.next(),
            opcode::RX_CHANNELS,
            &[(next, 0)],
        )
        .map_err(|e| e.to_string())?;
        let r = client.call(to, &out[..n], &mut reply)?;
        let page = RxChannelsPage::parse(&reply[..r]).map_err(|e| format!("0x3000: {e}"))?;
        for c in page.iter() {
            next = next.max(c.number.saturating_add(1));
            device.rx.push(Rx {
                id: c.number,
                name: c.name.into(),
                tx_channel: c.tx_channel.map(Into::into),
                tx_device: c.tx_device.map(Into::into),
                status: c.subscription_status,
                rx_status: u16::from(c.available_interfaces) << 8
                    | u16::from(c.asserted_interfaces),
            });
        }
        if !page.more() || page.is_empty() {
            break;
        }
    }
    Ok(())
}

/// An ARC client on one interface.
struct Client {
    socket: UdpSocket,
    sequence: std::cell::Cell<u16>,
}

impl Client {
    fn new(interface: Ipv4Addr) -> std::io::Result<Self> {
        let socket = UdpSocket::bind((interface, 0))?;
        socket.set_read_timeout(Some(REPLY))?;
        Ok(Client {
            socket,
            sequence: std::cell::Cell::new(0x5c00),
        })
    }

    fn next(&self) -> u16 {
        let s = self.sequence.get().wrapping_add(1);
        self.sequence.set(s);
        s
    }

    /// Sends `request` to `to`; the answer with the same sequence and opcode.
    fn call(&self, to: SocketAddr, request: &[u8], reply: &mut [u8]) -> Result<usize, String> {
        let (sent, _) = Header::parse(request).map_err(|e| e.to_string())?;
        for _ in 0..TRIES {
            self.socket
                .send_to(request, to)
                .map_err(|e| format!("send to {to}: {e}"))?;
            loop {
                match self.socket.recv_from(reply) {
                    Ok((n, from)) if from == to => match Header::parse(&reply[..n]) {
                        Ok((h, _)) if h.sequence == sent.sequence && h.opcode == sent.opcode => {
                            return Ok(n)
                        }
                        _ => continue,
                    },
                    Ok(_) => continue,
                    Err(_) => break,
                }
            }
        }
        Err(format!("no answer to opcode {:#06x}", sent.opcode))
    }
}

fn json(devices: &[Found]) -> String {
    let mut out = String::from("{\"devices\":[");
    for (i, d) in devices.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        out.push_str("{\"name\":");
        string(&mut out, &d.name);
        out.push_str(",\"address\":");
        match d.address {
            Some(a) => string(&mut out, &a.to_string()),
            None => out.push_str("null"),
        }
        let _ = write!(out, ",\"port\":{}", d.port.unwrap_or(0));
        out.push_str(",\"manufacturer\":");
        string(&mut out, &d.manufacturer);
        out.push_str(",\"model\":");
        string(&mut out, &d.model);
        match d.counts {
            Some((tx, rx)) => {
                let _ = write!(out, ",\"tx_count\":{tx},\"rx_count\":{rx}");
            }
            None => out.push_str(",\"tx_count\":null,\"rx_count\":null"),
        }
        out.push_str(",\"error\":");
        match &d.error {
            Some(e) => string(&mut out, e),
            None => out.push_str("null"),
        }
        out.push_str(",\"rx\":[");
        for (j, c) in d.rx.iter().enumerate() {
            if j > 0 {
                out.push(',');
            }
            let about = subscription::describe(c.status, c.rx_status);
            let _ = write!(out, "{{\"id\":{},\"name\":", c.id);
            string(&mut out, &c.name);
            out.push_str(",\"tx_channel\":");
            optional(&mut out, c.tx_channel.as_deref());
            out.push_str(",\"tx_device\":");
            optional(&mut out, c.tx_device.as_deref());
            let _ = write!(
                out,
                ",\"status\":{},\"rx_status\":{},\"state\":",
                c.status, c.rx_status
            );
            string(&mut out, about.severity);
            out.push_str(",\"label\":");
            string(&mut out, about.label);
            out.push('}');
        }
        out.push_str("]}");
    }
    out.push_str("]}");
    out
}

fn optional(out: &mut String, text: Option<&str>) {
    match text {
        Some(t) => string(out, t),
        None => out.push_str("null"),
    }
}

/// `text` as a JSON string (RFC 8259 section 7).
fn string(out: &mut String, text: &str) {
    out.push('"');
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            c if u32::from(c) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", u32::from(c));
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_is_what_virgils_panel_reads() {
        let devices = [
            Found {
                name: "AVIOAI2-\"x\"".into(),
                address: Some(Ipv4Addr::new(10, 0, 0, 5)),
                port: Some(4440),
                manufacturer: "Audinate".into(),
                model: "DAI2".into(),
                counts: Some((0, 2)),
                rx: vec![
                    Rx {
                        id: 1,
                        name: "CH1".into(),
                        tx_channel: Some("01".into()),
                        tx_device: Some("vd-test".into()),
                        status: 0x0009,
                        rx_status: 0x0101,
                    },
                    Rx {
                        id: 2,
                        name: "CH2\n".into(),
                        tx_channel: None,
                        tx_device: None,
                        status: 0,
                        rx_status: 0,
                    },
                ],
                error: None,
            },
            Found {
                name: "quiet".into(),
                address: None,
                port: None,
                manufacturer: String::new(),
                model: String::new(),
                counts: None,
                rx: Vec::new(),
                error: Some("no answer".into()),
            },
        ];
        assert_eq!(
            json(&devices),
            concat!(
                r#"{"devices":[{"name":"AVIOAI2-\"x\"","address":"10.0.0.5","port":4440,"#,
                r#""manufacturer":"Audinate","model":"DAI2","tx_count":0,"rx_count":2,"#,
                r#""error":null,"rx":[{"id":1,"name":"CH1","tx_channel":"01","#,
                r#""tx_device":"vd-test","status":9,"rx_status":257,"state":"ok","#,
                r#""label":"Subscribed (unicast)"},{"id":2,"name":"CH2\u000a","#,
                r#""tx_channel":null,"tx_device":null,"status":0,"rx_status":0,"#,
                r#""state":"none","label":"Not subscribed"}]},"#,
                r#"{"name":"quiet","address":null,"port":0,"manufacturer":"","#,
                r#""model":"","tx_count":null,"rx_count":null,"error":"no answer","rx":[]}]}"#
            )
        );
        assert_eq!(json(&[]), r#"{"devices":[]}"#);
    }
}
