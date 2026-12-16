//! route: subscribe one device's receive channels to another's transmit
//! channels over ARC, then print the receive channels' status. A bench tool,
//! not part of the library.
//!
//!   route TX_IP RX_IP [COUNT] [FIRST]
//!   route CH@DEV[,CH@DEV...] RX_IP [FIRST]
//!   route clear RX_IP COUNT [FIRST]
//!
//! Routes receive channels FIRST..FIRST+COUNT-1 of RX_IP to transmit channels
//! 1..COUNT of TX_IP (by the names TX_IP reports). Default COUNT is every
//! transmit channel, FIRST 1. COUNT 0 changes nothing and shows every receive
//! channel of RX_IP. ARC port 4440 on both, unless given as IP:PORT.
//!
//! The second form names the sources itself, for a transmitter that does not
//! answer ARC: the receiver has to find them over mDNS. The third clears
//! receive channels FIRST..FIRST+COUNT-1: a 0x3010 record with no source
//! (`docs/protocol-facts.md`, "0x3010 subscribe").
//!
//! The status is read ROUTE_WAIT_MS (default 500) after subscribing.

use std::net::{SocketAddr, UdpSocket};
use std::time::Duration;

use dante_proto::arc::{self, opcode, protocol, Header, Route};

const TRIES: usize = 3;

struct Arc {
    socket: UdpSocket,
    sequence: u16,
}

impl Arc {
    fn new() -> std::io::Result<Self> {
        let socket = UdpSocket::bind("0.0.0.0:0")?;
        socket.set_read_timeout(Some(Duration::from_millis(500)))?;
        Ok(Arc {
            socket,
            sequence: 0x4000,
        })
    }

    fn next(&mut self) -> u16 {
        self.sequence = self.sequence.wrapping_add(1);
        self.sequence
    }

    /// Sends `request` to `to` and returns the reply with the same sequence.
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
                    Err(_) => break, // timed out: send again
                }
            }
        }
        Err(format!("no reply from {to} to opcode {:#06x}", sent.opcode))
    }
}

fn header(sequence: u16, opcode: u16) -> Header {
    Header {
        protocol: protocol::ARC,
        sequence,
        opcode,
        status: arc::status::REQUEST,
    }
}

fn main() {
    if let Err(e) = run() {
        eprintln!("route: {e}");
        std::process::exit(1);
    }
}

fn run() -> Result<(), String> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.len() < 2 {
        return Err(
            "usage: route TX_IP RX_IP [COUNT] [FIRST] | route CH@DEV[,...] RX_IP [FIRST] | route clear RX_IP COUNT [FIRST]"
                .into(),
        );
    }
    // An IP, at ARC port 4440, or IP:PORT for a device on other ports.
    let addr = |s: &str| -> Result<SocketAddr, String> {
        s.parse().or_else(|_| {
            Ok(SocketAddr::new(
                s.parse().map_err(|_| format!("bad address {s}"))?,
                arc::PORT,
            ))
        })
    };
    let rx = addr(&args[1])?;
    let number = |i: usize, default: u16| -> Result<u16, String> {
        args.get(i).map_or(Ok(default), |s| {
            s.parse().map_err(|_| format!("bad number {s}"))
        })
    };

    let mut arc = Arc::new().map_err(|e| e.to_string())?;
    let mut out = [0u8; arc::MAX_PACKET];
    let mut reply = [0u8; 2048];

    // Each receive channel's source; `None` clears it.
    let (sources, first): (Vec<Option<(String, String)>>, u16) = if args[0] == "clear" {
        let count = number(2, 0)?;
        if count == 0 {
            return Err("clear: how many channels?".into());
        }
        (vec![None; usize::from(count)], number(3, 1)?)
    } else if args[0].contains('@') {
        let sources = args[0]
            .split(',')
            .map(|s| {
                dante_proto::discovery::split_channel(s)
                    .map(|(c, d)| Some((c.to_owned(), d.to_owned())))
                    .ok_or(format!("bad source {s}"))
            })
            .collect::<Result<_, _>>()?;
        (sources, number(2, 1)?)
    } else {
        let tx = addr(&args[0])?;
        let (device, names) = tx_names(&mut arc, tx, &mut out, &mut reply)?;
        let count = number(2, names.len() as u16)?;
        if usize::from(count) > names.len() {
            return Err(format!("{device} has only {} channels", names.len()));
        }
        let sources = names
            .into_iter()
            .take(usize::from(count))
            .map(|n| Some((n, device.clone())))
            .collect();
        (sources, number(3, 1)?)
    };
    let count = sources.len() as u16;

    // Subscribe, at most SUBSCRIBE_CAPACITY routes per request.
    let routes: Vec<Route> = sources
        .iter()
        .enumerate()
        .map(|(i, source)| Route {
            rx_channel: first + i as u16,
            source: source.as_ref().map(|(c, d)| (c.as_str(), d.as_str())),
        })
        .collect();
    for chunk in routes.chunks(usize::from(arc::SUBSCRIBE_CAPACITY)) {
        let n = arc::encode_subscribe(&mut out, protocol::ARC, arc.next(), chunk)
            .map_err(|e| e.to_string())?;
        let r = arc.call(rx, &out[..n], &mut reply)?;
        let (h, _) = Header::parse(&reply[..r]).map_err(|e| e.to_string())?;
        if h.status != arc::status::SUCCESS {
            println!("rx {}..: result {:#06x}", chunk[0].rx_channel, h.status);
        }
    }

    // Show what the receiver reports.
    let wait = std::env::var("ROUTE_WAIT_MS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(500);
    std::thread::sleep(Duration::from_millis(wait));
    let mut seen = 0u16;
    loop {
        let n = arc::encode_range_request(
            &mut out,
            protocol::ARC,
            arc.next(),
            opcode::RX_CHANNELS,
            &[(seen + 1, 0)],
        )
        .map_err(|e| e.to_string())?;
        let r = arc.call(rx, &out[..n], &mut reply)?;
        let page = arc::RxChannelsPage::parse(&reply[..r]).map_err(|e| format!("0x3000: {e}"))?;
        for channel in page.iter() {
            seen = channel.number;
            if count == 0 || (channel.number >= first && channel.number < first + count) {
                println!(
                    "rx {:>3} {:<12} <- {}@{}  status {:#06x}",
                    channel.number,
                    channel.name,
                    channel.tx_channel.unwrap_or("-"),
                    channel.tx_device.unwrap_or("-"),
                    channel.subscription_status
                );
            }
        }
        if !page.more() || page.is_empty() {
            break;
        }
    }
    Ok(())
}

/// The transmit device's name and channel names, over ARC.
fn tx_names(
    arc: &mut Arc,
    tx: SocketAddr,
    out: &mut [u8],
    reply: &mut [u8],
) -> Result<(String, Vec<String>), String> {
    let n = arc::encode_header(out, header(arc.next(), opcode::DEVICE_NAME))
        .map_err(|e| e.to_string())?;
    let r = arc.call(tx, &out[..n], reply)?;
    let (_, device) = arc::parse_device_name(&reply[..r]).map_err(|e| e.to_string())?;
    let device = device.to_owned();

    let mut names: Vec<String> = Vec::new();
    loop {
        let first = names.len() as u16 + 1;
        let n = arc::encode_range_request(
            out,
            protocol::ARC,
            arc.next(),
            opcode::TX_CHANNELS,
            &[(first, 0)],
        )
        .map_err(|e| e.to_string())?;
        let r = arc.call(tx, &out[..n], reply)?;
        let page = arc::TxChannelsPage::parse(&reply[..r]).map_err(|e| format!("0x2000: {e}"))?;
        for channel in page.iter() {
            names.push(channel.name.unwrap_or("").to_owned());
        }
        if !page.more() || page.is_empty() {
            break;
        }
    }
    println!("{device}: {} transmit channels", names.len());
    Ok((device, names))
}
