//! device: run a device a controller can see: ARC, the cmc control address,
//! heartbeats, change notices and mDNS. No audio yet. A bench tool, not part
//! of the library.
//!
//!   device IFACE_IP [NAME] [TX] [RX] [SECS]
//!
//! NAME defaults to `vd-<last octet of IFACE_IP>`, TX and RX to 4, SECS to
//! 0 (run until killed). Prints every change a controller makes, and at the
//! end the counters.

use std::net::Ipv4Addr;
use std::time::{Duration, Instant};

use dante_net::device::{Config, Device};
use dante_proto::control::Event;
use network_interface::{Addr, NetworkInterface, NetworkInterfaceConfig};

/// The MAC of the adapter that holds `address`.
fn mac_of(address: Ipv4Addr) -> Option<[u8; 6]> {
    let interfaces = NetworkInterface::show().ok()?;
    let interface = interfaces.iter().find(|i| {
        i.addr
            .iter()
            .any(|a| matches!(a, Addr::V4(v4) if v4.ip == address))
    })?;
    let text = interface.mac_addr.as_deref()?;
    let bytes: Vec<u8> = text
        .split([':', '-'])
        .map(|part| u8::from_str_radix(part, 16).ok())
        .collect::<Option<_>>()?;
    let mac: [u8; 6] = bytes.try_into().ok()?;
    (mac != [0; 6]).then_some(mac)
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
    }
}

fn run() -> Result<(), String> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some(interface) = args.first() else {
        return Err("usage: device IFACE_IP [NAME] [TX] [RX] [SECS]".into());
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
    match mac_of(interface) {
        Some(mac) => config = config.with_mac(mac),
        None => eprintln!(
            "device: no MAC found for {interface}; the id is made from the address,              which Dante Controller on this computer may refuse"
        ),
    }
    let mut device = Device::start(config).map_err(|e| e.to_string())?;
    let id: String = device
        .control
        .id()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    println!("device {name} ({tx} x {rx}) on {interface}, id {id}");
    let ports = device.config();
    println!(
        "ARC port {}, cmc port {}{}, control port {}",
        ports.arc_port,
        ports.cmc_port,
        if ports.cmc_port != dante_proto::conmon::CMC_PORT {
            " (8800 is taken, so it is published there instead)"
        } else {
            ""
        },
        ports.control_port
    );

    let start = Instant::now();
    loop {
        device
            .run_for(Duration::from_millis(250), None)
            .map_err(|e| e.to_string())?;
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
        "arc {} in, {} out; cmc {} in, {} out; {} heartbeats, {} notices; \
         {} mDNS conflicts, {} send errors",
        stats.arc_in,
        stats.arc_out,
        stats.cmc_in,
        stats.cmc_out,
        stats.heartbeats,
        stats.notices,
        stats.conflicts,
        stats.send_errors
    );
    Ok(())
}
