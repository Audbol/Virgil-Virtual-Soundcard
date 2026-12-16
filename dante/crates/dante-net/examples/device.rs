//! device: run a device a controller can see: ARC, the cmc control address,
//! heartbeats, change notices and mDNS. No audio yet. A bench tool, not part
//! of the library.
//!
//!   device [--trace] [--rate-menu] [--rate HZ] [--leader HEX12] [--caps HEX8] [--id HEX16] [--speed MBPS] [--ports FIRST] IFACE_IP [NAME] [TX] [RX] [SECS]
//!
//! NAME defaults to `vd-<last octet of IFACE_IP>`, TX and RX to 4, SECS to
//! 0 (run until killed). Prints every change a controller makes, and at the
//! end the counters. `--trace` also prints every request received: ARC and
//! cmc requests with the answer's result, status queries, mDNS questions.
//! `--id` sets the 8-byte device id (16 hex digits) instead of the
//! interface's MAC + 0001. `--speed` sets the link speed the status answers
//! report (on Linux it is read from /sys/class/net when not given).
//! `--ports` puts the cmc port at FIRST and the control port at FIRST + 1,
//! for a computer where another program holds both the standard ports and
//! the alternates 24440 to 24443; controllers find them by mDNS and 0x1001.
//! `--rate` runs the device at another sample rate (44100, 48000, 88200 or
//! 96000; 48000 when not given). `--rate-menu` offers every sample rate in
//! Device Config's menu and prints the rate chosen there; the device stays
//! at its rate. Without it the menu shows the device's rate, fixed.
//! `--leader` does not run PTP and reports the clock as locked to the PTP
//! leader with that uuid (12 hex digits), as Virgil does when it runs PTP
//! itself (`Device::set_clock_leader`): for a computer where another
//! program holds PTP's ports 319 and 320.
//! `--caps` replaces the primary capability word of the Dante model answer
//! (8 hex digits), to see what Dante Controller offers for other bits.

use std::net::Ipv4Addr;
use std::time::{Duration, Instant};

use dante_net::device::{Config, Device, Trace};
use dante_proto::conmon::{self, Query};
use dante_proto::control::{Event, LatencyLimits};
use network_interface::{Addr, NetworkInterface, NetworkInterfaceConfig};

fn hex(bytes: &[u8]) -> String {
    bytes
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<Vec<_>>()
        .join(" ")
}

fn word(bytes: &[u8], at: usize) -> u16 {
    bytes
        .get(at..at + 2)
        .map_or(0, |w| u16::from_be_bytes([w[0], w[1]]))
}

/// One line per request: who, what, and the answer's result.
fn describe_trace(t: &Trace) -> String {
    let r = &t.request;
    match t.socket {
        "mdns" => {
            let questions = dante_proto::dns::Message::parse(r)
                .map(|m| {
                    m.questions()
                        .map(|q| format!("{} type {}", q.name, q.qtype))
                        .collect::<Vec<_>>()
                        .join(", ")
                })
                .unwrap_or_default();
            format!("mdns from {}: {questions}", t.from)
        }
        "control" => {
            let query = conmon::parse_query(r);
            let what = match query {
                Some(q @ (Query::Interface | Query::Clock | Query::Statistics)) => {
                    format!("{q:?}, answered on 8702 once known")
                }
                Some(q) => format!("{q:?}, answered on 8702"),
                None => match conmon::parse_setting(r) {
                    Some(s) => format!("{s:?}, answered on 8702"),
                    None => "not a status query".into(),
                },
            };
            format!(
                "control from {}: revision {:#06x} operation {:#06x}, {} bytes, {what}
           {}",
                t.from,
                word(r, 24),
                word(r, 26),
                r.len(),
                hex(r)
            )
        }
        socket => {
            // ARC and cmc share the 10-byte header: protocol at 0, opcode
            // at 6, result at 8.
            let result = t.answer.as_ref().map_or("no answer".into(), |a| {
                format!("answered {:#06x}, {} bytes", word(a, 8), a.len())
            });
            format!(
                "{socket} from {}: protocol {:#06x} opcode {:#06x}, {} bytes, {result}
           {}",
                t.from,
                word(r, 0),
                word(r, 6),
                r.len(),
                hex(r)
            )
        }
    }
}

/// 16 hex digits as an 8-byte id.
fn parse_id(hex: &str) -> Option<[u8; 8]> {
    if hex.len() != 16 {
        return None;
    }
    let mut id = [0u8; 8];
    for (i, byte) in id.iter_mut().enumerate() {
        *byte = u8::from_str_radix(hex.get(2 * i..2 * i + 2)?, 16).ok()?;
    }
    Some(id)
}

/// The adapter that holds `address`: its MAC (if it has one), the
/// address's netmask and the adapter's name.
fn adapter_of(address: Ipv4Addr) -> Option<(Option<[u8; 6]>, Option<Ipv4Addr>, String)> {
    let interfaces = NetworkInterface::show().ok()?;
    let (interface, netmask) = interfaces.iter().find_map(|i| {
        i.addr.iter().find_map(|a| match a {
            Addr::V4(v4) if v4.ip == address => Some((i, v4.netmask)),
            _ => None,
        })
    })?;
    let mac = interface.mac_addr.as_deref().and_then(|text| {
        let bytes: Vec<u8> = text
            .split([':', '-'])
            .map(|part| u8::from_str_radix(part, 16).ok())
            .collect::<Option<_>>()?;
        let mac: [u8; 6] = bytes.try_into().ok()?;
        (mac != [0; 6]).then_some(mac)
    });
    Some((mac, netmask, interface.name.clone()))
}

/// The link speed Linux reports for adapter `name`, Mbit/s.
fn speed_of(name: &str) -> Option<u32> {
    let text = std::fs::read_to_string(format!("/sys/class/net/{name}/speed")).ok()?;
    text.trim().parse().ok().filter(|&s| s > 0)
}

fn main() {
    if let Err(e) = run() {
        eprintln!("device: {e}");
        std::process::exit(1);
    }
}

fn describe(device: &Device, event: Event) -> String {
    let c = &device.control;
    let rx = |n: u16| &c.rx()[usize::from(n) - 1];
    match event {
        Event::DeviceName => format!("device renamed to {}", c.name()),
        Event::TxName(n) => format!("tx {n} renamed to {:?}", c.tx()[usize::from(n) - 1].name),
        Event::RxName(n) => format!("rx {n} renamed to {:?}", rx(n).name),
        Event::RxNameReset(n) => format!("rx {n} name reset to {:?}", rx(n).name),
        Event::Routed(n) => match &rx(n).source {
            Some((channel, device)) => format!("rx {n} routed to {channel}@{device}"),
            None => format!("rx {n} routed"),
        },
        Event::Unrouted(n) => format!("rx {n} route cleared"),
        Event::RxStatus(n) => format!("rx {n} status {:#06x}", rx(n).status),
        Event::Latency => format!("latency {} ns", c.latency_ns()),
        Event::Multicast(flow) => match c.multicast().iter().find(|f| f.flow == flow) {
            Some(f) => {
                let [a, b, cc, d] = f.group;
                format!(
                    "multicast flow {flow}: tx {:?} to {a}.{b}.{cc}.{d}:{}",
                    f.channels, f.port
                )
            }
            None => format!("multicast flow {flow} deleted"),
        },
        Event::SampleRate(rate) => format!(
            "sample rate {rate} Hz asked for (running at {} Hz)",
            c.format.sample_rate
        ),
        Event::PreferredLeader(true) => "Preferred Leader ticked".into(),
        Event::PreferredLeader(false) => "Preferred Leader unticked".into(),
        Event::Identify => "asked to identify itself".into(),
    }
}

fn run() -> Result<(), String> {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let trace = args.iter().any(|a| a == "--trace");
    args.retain(|a| a != "--trace");
    let rate_menu = args.iter().any(|a| a == "--rate-menu");
    args.retain(|a| a != "--rate-menu");
    let mut leader = None;
    if let Some(at) = args.iter().position(|a| a == "--leader") {
        let hex = args
            .get(at + 1)
            .ok_or("--leader needs 12 hex digits")?
            .clone();
        let uuid = (hex.len() == 12)
            .then(|| u64::from_str_radix(&hex, 16).ok())
            .flatten()
            .ok_or(format!("bad uuid {hex}: give 12 hex digits"))?;
        let mut bytes = [0; 6];
        bytes.copy_from_slice(&uuid.to_be_bytes()[2..]);
        leader = Some(bytes);
        args.drain(at..at + 2);
    }
    let mut caps = None;
    if let Some(at) = args.iter().position(|a| a == "--caps") {
        let hex = args.get(at + 1).ok_or("--caps needs 8 hex digits")?.clone();
        caps = Some(
            (hex.len() == 8)
                .then(|| u32::from_str_radix(&hex, 16).ok())
                .flatten()
                .ok_or(format!("bad capabilities {hex}: give 8 hex digits"))?,
        );
        args.drain(at..at + 2);
    }
    let mut id = None;
    if let Some(at) = args.iter().position(|a| a == "--id") {
        let hex = args.get(at + 1).ok_or("--id needs 16 hex digits")?.clone();
        id = Some(parse_id(&hex).ok_or(format!("bad id {hex}: give 16 hex digits"))?);
        args.drain(at..at + 2);
    }
    let mut speed = None;
    if let Some(at) = args.iter().position(|a| a == "--speed") {
        let text = args.get(at + 1).ok_or("--speed needs Mbit/s")?.clone();
        speed = Some(
            text.parse::<u32>()
                .map_err(|_| format!("bad speed {text}"))?,
        );
        args.drain(at..at + 2);
    }
    let mut rate = None;
    if let Some(at) = args.iter().position(|a| a == "--rate") {
        let text = args.get(at + 1).ok_or("--rate needs Hz")?.clone();
        rate = Some(
            text.parse::<u32>()
                .ok()
                .filter(|r| [44_100, 48_000, 88_200, 96_000].contains(r))
                .ok_or(format!("bad rate {text}"))?,
        );
        args.drain(at..at + 2);
    }
    let mut ports = None;
    if let Some(at) = args.iter().position(|a| a == "--ports") {
        let text = args.get(at + 1).ok_or("--ports needs a port")?.clone();
        ports = Some(
            text.parse::<u16>()
                .ok()
                .filter(|&p| (1..u16::MAX).contains(&p))
                .ok_or(format!("bad port {text}"))?,
        );
        args.drain(at..at + 2);
    }
    let Some(interface) = args.first() else {
        return Err(
            "usage: device [--trace] [--rate-menu] [--rate HZ] [--leader HEX12] [--caps HEX8] [--id HEX16] [--speed MBPS] [--ports FIRST] IFACE_IP [NAME] [TX] [RX] [SECS]"
                .into(),
        );
    };
    let interface: Ipv4Addr = interface
        .parse()
        .map_err(|_| format!("bad address {interface}"))?;
    let name = args
        .get(1)
        .cloned()
        .unwrap_or(format!("vd-{}", interface.octets()[3]));
    let number = |i: usize, default: u64| -> Result<u64, String> {
        args.get(i).map_or(Ok(default), |s| {
            s.parse().map_err(|_| format!("bad number {s}"))
        })
    };
    let tx = u16::try_from(number(2, 4)?).map_err(|_| "too many tx channels")?;
    let rx = u16::try_from(number(3, 4)?).map_err(|_| "too many rx channels")?;
    let secs = number(4, 0)?;

    let mut config = Config::new(interface, &name, tx, rx);
    config.trace = trace;
    config.rate_settable = rate_menu;
    config.ptp = leader.is_none();
    if let Some(caps) = caps {
        config.identity.capabilities = caps;
    }
    if let Some(rate) = rate {
        config.audio.sample_rate = rate;
    }
    // Virgil's range (as the C ABI gives it), so Dante Controller offers its
    // latency menu.
    config.latency_limits = Some(LatencyLimits {
        min_ns: 500_000,
        max_ns: 200_000_000,
    });
    if let Some(first) = ports {
        config.cmc_port = first;
        config.control_port = first + 1;
    }
    let (mac, netmask, adapter) = adapter_of(interface).unwrap_or_default();
    if let Some(mac) = mac {
        config = config.with_mac(mac);
    }
    match (id, mac) {
        // A given id keeps the adapter's MAC in the status answers.
        (Some(id), _) => config.id = id,
        (None, Some(_)) => {}
        (None, None) => eprintln!(
            "device: no MAC found for {interface}; the id is made from the address, which Dante Controller on this computer may refuse"
        ),
    }
    if let Some(netmask) = netmask {
        config.link.netmask = netmask.octets();
    }
    config.link.speed_mbps = speed.or_else(|| speed_of(&adapter)).unwrap_or(0);
    let mut device = Device::start(config).map_err(|e| e.to_string())?;
    if let Some(e) = device.ptp_error() {
        eprintln!("device: no PTP: {e}");
    }
    if leader.is_some() {
        device.set_clock_leader(leader, true);
    }
    let id: String = device
        .control
        .id()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    println!("device {name} ({tx} x {rx}) on {interface}, id {id}");
    let ports = device.config();
    println!(
        "ARC port {}, cmc port {}, control port {}{}",
        ports.arc_port,
        ports.cmc_port,
        ports.control_port,
        if ports.cmc_port != dante_proto::conmon::CMC_PORT
            || ports.control_port != dante_proto::conmon::CONTROL_PORT
        {
            " (other Dante software holds the standard ports)"
        } else {
            ""
        }
    );

    let start = Instant::now();
    loop {
        device
            .run_for(Duration::from_millis(250), None)
            .map_err(|e| e.to_string())?;
        while let Some(t) = device.pop_trace() {
            println!(
                "{:7.2} s  {}",
                start.elapsed().as_secs_f32(),
                describe_trace(&t)
            );
        }
        while let Some(event) = device.pop_event() {
            println!(
                "{:7.2} s  {}",
                start.elapsed().as_secs_f32(),
                describe(&device, event)
            );
        }
        if secs != 0 && start.elapsed() >= Duration::from_secs(secs) {
            break;
        }
    }
    let stats = device.stats;
    device.shutdown();
    println!(
        "arc {} in, {} out; cmc {} in, {} out; control {} in, {} status queries, \
         {} settings, {} answers; {} heartbeats, {} notices; {} mDNS conflicts, {} send errors",
        stats.arc_in,
        stats.arc_out,
        stats.cmc_in,
        stats.cmc_out,
        stats.control_in,
        stats.status_queries,
        stats.settings,
        stats.status_answers,
        stats.heartbeats,
        stats.notices,
        stats.conflicts,
        stats.send_errors
    );
    Ok(())
}
