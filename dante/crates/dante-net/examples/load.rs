//! load: what the audio thread costs on this machine for a channel count,
//! with no Dante device around it, so that operating systems can be
//! compared on the same computer. Two audio threads in this process, A and
//! B, send each other CH channels each way on 127.0.0.1, shaped as a
//! device's unicast flows (`device::AudioSettings` defaults): 8 channels a
//! flow, each flow on its own socket each way, 32 frames a packet, 48 kHz
//! 24-bit (`--fpp N` frames instead), a 1 ms tick and real-time scheduling.
//!
//!     cargo run --release -p dante-net --example load -- [CH] [SECS] [--latency US] [--fpp N] [--spin US] [--no-realtime] [--no-send] [--no-rio]
//!
//! CH defaults to 64 and SECS to 30. It prints the CPU time of the whole
//! process (both threads, user and kernel; one device's share is half) as a
//! percentage of one core, counted exactly where the system can: cycles on
//! Windows (x86-64), `CLOCK_PROCESS_CPUTIME_ID` on Linux; elsewhere none.
//! Windows also gets its tick-sampled process times, as a check. Then the
//! packets each way and anything lost, late or refused, so a run that did
//! not carry its audio shows. `--no-send` plans the receive flows but
//! sends nothing: what waiting on the empty receive sockets costs. On
//! Windows the sockets are RIO's where the system has it, as a device's
//! are; `--no-rio` makes them ordinary. The send lag is how long after
//! its last frame's send time each packet went, the mean and the worst.
//! The age is how old a packet's first frame was when the receiving
//! thread took it: the worst, and each second's worst; a packet older
//! than the latency (`--latency`, default 4 ms) counts as late.

#[path = "common/cpu.rs"]
mod cpu;

use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4, UdpSocket};
use std::sync::Arc;
use std::time::{Duration, Instant};

use dante_net::audio::{Audio, Config, Plan, Ring, RxFlow, Stats, TxFlow};
use dante_net::clock::MediaClock;
use dante_net::dante_proto::media::Encoding;

/// Channels a flow, as the device asks of transmitters.
const SLOTS: usize = 8;
/// Frames a packet unless `--fpp` says otherwise.
const FRAMES_PER_PACKET: u16 = 32;
/// The device's ring size.
const RING_FRAMES: usize = 16_384;
/// Latency both ways unless `--latency` says otherwise, ns.
const LATENCY_NS: i64 = 4_000_000;
/// Seconds the flows run before the measurement starts.
const SETTLE_SECS: u64 = 2;

fn main() {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let latency_ns = match args.iter().position(|a| a == "--latency") {
        Some(i) if i + 1 < args.len() => {
            args.remove(i);
            args.remove(i)
                .parse::<i64>()
                .expect("--latency: microseconds")
                * 1000
        }
        _ => LATENCY_NS,
    };
    let spin_ns = match args.iter().position(|a| a == "--spin") {
        Some(i) if i + 1 < args.len() => {
            args.remove(i);
            args.remove(i).parse::<i64>().expect("--spin: microseconds") * 1000
        }
        _ => 0,
    };
    let fpp = match args.iter().position(|a| a == "--fpp") {
        Some(i) if i + 1 < args.len() => {
            args.remove(i);
            args.remove(i).parse::<u16>().expect("--fpp: frames")
        }
        _ => FRAMES_PER_PACKET,
    };
    let realtime = !args.iter().any(|a| a == "--no-realtime");
    let send = !args.iter().any(|a| a == "--no-send");
    let rio = !args.iter().any(|a| a == "--no-rio") && rio_available();
    let mut numbers = args.iter().filter_map(|a| a.parse::<u64>().ok());
    let channels = numbers.next().unwrap_or(64).clamp(1, 1024) as usize;
    let secs = numbers.next().unwrap_or(30).max(1);
    let flows = channels.div_ceil(SLOTS);

    let clock = Arc::new(MediaClock::new());
    let (mut a, a_rx) = side(channels, flows, &clock, realtime, rio, spin_ns);
    let (mut b, b_rx) = side(channels, flows, &clock, realtime, rio, spin_ns);
    a.set_plan(plan(channels, &b_rx, send, latency_ns, fpp));
    b.set_plan(plan(channels, &a_rx, send, latency_ns, fpp));
    std::thread::sleep(Duration::from_secs(SETTLE_SECS));

    let before = [&a, &b].map(|s| counts(&s.shared().stats));
    for side in [&a, &b] {
        side.shared().stats.take_max_wakeup_lag();
        side.shared().stats.take_max_send_lag();
        side.shared().stats.take_max_age();
    }
    let (cpu0, wall0) = (cpu::now(), Instant::now());
    // Each second's oldest packet, either way.
    let mut ages: Vec<u64> = (0..secs)
        .map(|_| {
            std::thread::sleep(Duration::from_secs(1));
            [&a, &b]
                .map(|s| s.shared().stats.take_max_age())
                .into_iter()
                .max()
                .unwrap_or(0)
        })
        .collect();
    let (cpu1, wall1) = (cpu::now(), Instant::now());
    let after = [&a, &b].map(|s| counts(&s.shared().stats));
    let worst = [&a, &b]
        .map(|s| s.shared().stats.take_max_wakeup_lag())
        .into_iter()
        .max()
        .unwrap_or(0);
    let worst_send = [&a, &b]
        .map(|s| s.shared().stats.take_max_send_lag())
        .into_iter()
        .max()
        .unwrap_or(0);
    let granted = [a.realtime(), b.realtime()];
    a.stop();
    b.stop();

    let elapsed = (wall1 - wall0).as_secs_f64();
    let per_second = |i: usize| -> u64 {
        let total: u64 = (0..2).map(|s| after[s][i] - before[s][i]).sum();
        (total as f64 / elapsed).round() as u64
    };
    println!(
        "{} {}, {channels} ch each way, {flows} flows each way{}, {secs} s, {}, real-time {}",
        std::env::consts::OS,
        std::env::consts::ARCH,
        if send { "" } else { " (nothing sent)" },
        if rio { "RIO" } else { "ordinary sockets" },
        match granted {
            [Some(true), Some(true)] => "granted",
            _ if !realtime => "not asked",
            _ => "refused",
        }
    );
    match cpu::percent(cpu0, cpu1) {
        Some(p) => println!(
            "cpu      {p:.1} % of one core for both ({:.1} % a device)",
            p / 2.0
        ),
        None => println!("cpu      not counted on this system"),
    }
    if let Some(p) = cpu::sampled_percent(cpu0, cpu1, elapsed) {
        println!("sampled  {p:.1} % (tick-sampled process times, a check)");
    }
    println!(
        "packets  sent {}/s, received {}/s (both together)",
        per_second(0),
        per_second(1)
    );
    println!(
        "trouble  late {}, gaps {}, receive errors {}, send errors {}, late wake-ups {}; worst wake-up {:.2} ms late",
        per_second(2),
        per_second(3),
        per_second(4),
        per_second(5),
        per_second(6),
        worst as f64 / 48.0
    );
    println!(
        "send lag {:.3} ms a packet, worst {:.2} ms (from its last frame's send time to its going)",
        per_second(7) as f64 / per_second(0).max(1) as f64 / 48.0,
        worst_send as f64 / 48.0
    );
    println!(
        "wake-ups {}/s timed, {}/s for a datagram (both together)",
        per_second(8),
        per_second(9)
    );
    ages.sort_unstable();
    let at = |q: f64| ages[((ages.len() - 1) as f64 * q).round() as usize] as f64 / 48.0;
    let over = |ms: f64| ages.iter().filter(|&&a| a as f64 / 48.0 > ms).count();
    println!(
        "age      worst {:.2} ms; each second's worst: median {:.2}, 99 % {:.2} ms; seconds over 1, 1.5, 2 ms: {}, {}, {} of {} (latency {} us)",
        at(1.0),
        at(0.5),
        at(0.99),
        over(1.0),
        over(1.5),
        over(2.0),
        ages.len(),
        latency_ns / 1000
    );
}

/// One endpoint: its audio thread, and the addresses of its receive
/// sockets (flow k arrives on socket k).
fn side(
    channels: usize,
    flows: usize,
    clock: &Arc<MediaClock>,
    realtime: bool,
    rio: bool,
    spin_ns: i64,
) -> (Audio, Vec<SocketAddrV4>) {
    let bind = || socket(rio);
    let tx: Vec<UdpSocket> = (0..flows).map(|_| bind()).collect();
    let rx: Vec<UdpSocket> = (0..flows).map(|_| bind()).collect();
    let addresses = rx
        .iter()
        .map(|s| match s.local_addr() {
            Ok(SocketAddr::V4(a)) => a,
            _ => panic!("an IPv4 address"),
        })
        .collect();
    let audio = Audio::start(
        Config {
            sample_rate: 48_000,
            encoding: Encoding::Pcm24,
            clock: clock.clone(),
            tick_ns: 1_000_000,
            send_delay_ns: 0,
            tx: Arc::new(Ring::new(channels, RING_FRAMES)),
            rx: Arc::new(Ring::new(channels, RING_FRAMES)),
            realtime: realtime.then_some(60),
            tx_ring_offset: 0,
            rx_ring_offset: 0,
            registered_io: rio.then_some(flows),
            spin_ns,
        },
        tx,
        rx,
    )
    .expect("audio thread");
    (audio, addresses)
}

/// Whether RIO can be used here.
fn rio_available() -> bool {
    #[cfg(windows)]
    return dante_net::rio::available();
    #[cfg(not(windows))]
    false
}

/// A socket on 127.0.0.1, any port; with `rio`, one for RIO.
fn socket(rio: bool) -> UdpSocket {
    let address = SocketAddrV4::new(Ipv4Addr::LOCALHOST, 0);
    #[cfg(windows)]
    if rio {
        let socket = dante_net::rio::socket().expect("a RIO socket");
        socket.bind(&address.into()).expect("a socket on 127.0.0.1");
        return socket.into();
    }
    let _ = rio;
    UdpSocket::bind(address).expect("a socket on 127.0.0.1")
}

/// Every channel to the other side, flow k from socket k to its socket k;
/// without `send`, only the receive flows.
fn plan(channels: usize, to: &[SocketAddrV4], send: bool, latency_ns: i64, fpp: u16) -> Plan {
    let of_flow = |k: usize| -> Vec<u16> {
        (k * SLOTS + 1..=((k + 1) * SLOTS).min(channels))
            .map(|c| c as u16)
            .collect()
    };
    Plan {
        tx: to
            .iter()
            .filter(|_| send)
            .enumerate()
            .map(|(k, &destination)| TxFlow {
                key: (1, k as u32 + 1),
                socket: k,
                destination,
                slots: of_flow(k),
                frames_per_packet: fpp,
            })
            .collect(),
        rx: (0..to.len())
            .map(|k| RxFlow {
                socket: k,
                source: Ipv4Addr::LOCALHOST,
                channels: of_flow(k),
                frames_per_packet: fpp,
            })
            .collect(),
        tx_latency_ns: latency_ns,
        rx_latency_ns: latency_ns,
    }
}

/// The counters printed: sent, received, late, gaps, receive errors, send
/// errors, late wake-ups.
fn counts(s: &Stats) -> [u64; 10] {
    [
        &s.tx_packets,
        &s.rx_packets,
        &s.late_packets,
        &s.gaps,
        &s.recv_errors,
        &s.send_errors,
        &s.late_wakeups,
        &s.send_lag_samples,
        &s.wakeups,
        &s.arrivals,
    ]
    .map(Stats::get)
}
