//! discover: publish a device over mDNS and list the Dante devices and
//! channels on the network. A bench tool, not part of the library.
//!
//!   discover IFACE_IP [NAME] [CHANNELS] [SECS]
//!
//! Publishes NAME (default `vd-<last octet of IFACE_IP>`) with CHANNELS
//! transmit channels `01`, `02`, ... (default 4); NAME `-` publishes nothing.
//! Browses arc and chan, prints what it finds whenever that changes, and
//! after SECS seconds (default 10; 0 runs until killed) prints the list once
//! more and withdraws its records.

use std::net::Ipv4Addr;
use std::time::{Duration, Instant};

use dante_net::mdns::{Discovery, MdnsSocket};
use dante_proto::discovery::{self, split_channel, ChanInfo, Device, TxChannel};
use dante_proto::dns::Dotted;
use dante_proto::mdns::{Browser, Responder};

fn main() {
    if let Err(e) = run() {
        eprintln!("discover: {e}");
        std::process::exit(1);
    }
}

fn listing(browser: &Browser) -> String {
    let mut out = String::new();
    let mut devices = browser.instances(&discovery::ARC);
    devices.sort_by(|a, b| a.label.cmp(&b.label));
    let mut channels = browser.instances(&discovery::CHAN);
    channels.sort_by(|a, b| a.label.cmp(&b.label));
    for device in &devices {
        let address = device
            .address
            .map_or("?".to_string(), |a| Ipv4Addr::from(a).to_string());
        let host = device
            .host
            .as_deref()
            .map_or("?".to_string(), |h| Dotted(h).to_string());
        out += &format!(
            "device {} at {address}:{} ({host})\n",
            device.label,
            device.port.unwrap_or(0)
        );
        for channel in &channels {
            let Some((name, owner)) = split_channel(&channel.label) else {
                continue;
            };
            if !owner.eq_ignore_ascii_case(&device.label) {
                continue;
            }
            let info = channel
                .txt()
                .map(|t| ChanInfo::parse(&t))
                .unwrap_or_default();
            out += &format!(
                "  chan {name:<12} id {:>3} {}{} rate {} enc {} fpp {} latency {} port {}\n",
                info.id.map_or("?".into(), |i| i.to_string()),
                if info.default_name { "(default) " } else { "" },
                if channel.is_resolved() {
                    ""
                } else {
                    "(unresolved) "
                },
                info.rate.map_or("?".into(), |r| r.to_string()),
                info.encoding.map_or("?".into(), |e| e.to_string()),
                info.fpp.map_or("?".into(), |f| format!("{f:?}")),
                info.latency_ns
                    .map_or("?".into(), |ns| format!("{} us", ns / 1000)),
                channel.port.unwrap_or(0),
            );
        }
    }
    let orphans = channels
        .iter()
        .filter(|c| {
            split_channel(&c.label).map_or(true, |(_, owner)| {
                !devices.iter().any(|d| d.label.eq_ignore_ascii_case(owner))
            })
        })
        .count();
    if orphans > 0 {
        out += &format!("({orphans} channels of devices without an arc record)\n");
    }
    out
}

fn run() -> Result<(), String> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some(interface) = args.first() else {
        return Err("usage: discover IFACE_IP [NAME] [CHANNELS] [SECS]".into());
    };
    let interface: Ipv4Addr = interface
        .parse()
        .map_err(|_| format!("bad address {interface}"))?;
    let octets = interface.octets();
    let default_name = format!("vd-{}", octets[3]);
    let name = args.get(1).cloned().unwrap_or(default_name);
    let number = |i: usize, default: u64| -> Result<u64, String> {
        args.get(i).map_or(Ok(default), |s| {
            s.parse().map_err(|_| format!("bad number {s}"))
        })
    };
    let count = number(2, 4)?;
    let secs = number(3, 10)?;

    let socket = MdnsSocket::bind(interface).map_err(|e| format!("mDNS socket: {e}"))?;
    let seed = u64::from(u32::from(interface)) ^ u64::from(std::process::id());
    let responder = if name == "-" {
        None
    } else {
        let names: Vec<String> = (1..=count).map(|i| format!("{i:02}")).collect();
        let channels: Vec<TxChannel> = names
            .iter()
            .map(|n| TxChannel {
                default_name: n,
                name: n,
            })
            .collect();
        let id = [b'v', b'd', 0, 0, octets[0], octets[1], octets[2], octets[3]];
        let device = Device::new(&name, id, "virgil-dante", "virgil-dante", &channels);
        let mut responder =
            Responder::new(&name, octets, seed).map_err(|e| format!("name {name}: {e}"))?;
        device
            .publish(&mut responder, 0)
            .map_err(|e| format!("publish: {e}"))?;
        println!("publishing {name} with {count} channels on {interface}");
        Some(responder)
    };
    let mut browser = Browser::new(seed.rotate_left(17));
    for service in [discovery::ARC, discovery::CHAN] {
        browser.browse(&service, 0).map_err(|e| e.to_string())?;
    }
    let mut discovery = Discovery::new(socket, responder, browser);

    let start = Instant::now();
    let mut last = String::new();
    loop {
        let step = Duration::from_millis(500);
        discovery.run_for(step).map_err(|e| e.to_string())?;
        if let Some(r) = discovery.responder.as_mut() {
            while let Some(event) = r.pop_event() {
                println!("conflict: {event:?}");
            }
        }
        let now = listing(&discovery.browser);
        if now != last {
            println!("--- at {:.1} s", start.elapsed().as_secs_f32());
            print!("{now}");
            last = now;
        }
        if secs != 0 && start.elapsed() >= Duration::from_secs(secs) {
            break;
        }
    }
    println!("--- final, at {:.1} s", start.elapsed().as_secs_f32());
    print!("{last}");
    discovery.shutdown();
    if discovery.send_errors > 0 {
        println!("{} datagrams could not be sent", discovery.send_errors);
    }
    Ok(())
}
