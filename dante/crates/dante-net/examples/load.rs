//! load: what the audio thread costs on this machine for a channel count,
//! with no Dante device around it, so that operating systems can be
//! compared on the same computer. Two audio threads in this process, A and
//! B, send each other CH channels each way on 127.0.0.1, shaped as a
//! device's unicast flows (`device::AudioSettings` defaults): 8 channels a
//! flow, each flow on its own socket each way, 32 frames a packet, 48 kHz
//! 24-bit, a 1 ms tick and real-time scheduling.
//!
//!     cargo run --release -p dante-net --example load -- [CH] [SECS] [--no-realtime] [--no-send]
//!
//! CH defaults to 64 and SECS to 30. It prints the CPU time of the whole
//! process (both threads, user and kernel; one device's share is half) as a
//! percentage of one core, counted exactly where the system can: cycles on
//! Windows (x86-64), `CLOCK_PROCESS_CPUTIME_ID` on Linux; elsewhere none.
//! Windows also gets its tick-sampled process times, as a check. Then the
//! packets each way and anything lost, late or refused, so a run that did
//! not carry its audio shows. `--no-send` plans the receive flows but
//! sends nothing: what waiting on the empty receive sockets costs.

use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4, UdpSocket};
use std::sync::Arc;
use std::time::{Duration, Instant};

use dante_net::audio::{Audio, Config, Plan, Ring, RxFlow, Stats, TxFlow};
use dante_net::clock::MediaClock;
use dante_net::dante_proto::media::Encoding;

/// Channels a flow, as the device asks of transmitters.
const SLOTS: usize = 8;
/// Frames a packet, as the device asks of transmitters.
const FRAMES_PER_PACKET: u16 = 32;
/// The device's ring size.
const RING_FRAMES: usize = 16_384;
/// Latency both ways, ns.
const LATENCY_NS: i64 = 4_000_000;
/// Seconds the flows run before the measurement starts.
const SETTLE_SECS: u64 = 2;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let realtime = !args.iter().any(|a| a == "--no-realtime");
    let send = !args.iter().any(|a| a == "--no-send");
    let mut numbers = args.iter().filter_map(|a| a.parse::<u64>().ok());
    let channels = numbers.next().unwrap_or(64).clamp(1, 1024) as usize;
    let secs = numbers.next().unwrap_or(30).max(1);
    let flows = channels.div_ceil(SLOTS);

    let clock = Arc::new(MediaClock::new());
    let (mut a, a_rx) = side(channels, flows, &clock, realtime);
    let (mut b, b_rx) = side(channels, flows, &clock, realtime);
    a.set_plan(plan(channels, &b_rx, send));
    b.set_plan(plan(channels, &a_rx, send));
    std::thread::sleep(Duration::from_secs(SETTLE_SECS));

    let before = [&a, &b].map(|s| counts(&s.shared().stats));
    for side in [&a, &b] {
        side.shared().stats.take_max_wakeup_lag();
    }
    let (cpu0, wall0) = (cpu::now(), Instant::now());
    std::thread::sleep(Duration::from_secs(secs));
    let (cpu1, wall1) = (cpu::now(), Instant::now());
    let after = [&a, &b].map(|s| counts(&s.shared().stats));
    let worst = [&a, &b]
        .map(|s| s.shared().stats.take_max_wakeup_lag())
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
        "{} {}, {channels} ch each way, {flows} flows each way{}, {secs} s, real-time {}",
        std::env::consts::OS,
        std::env::consts::ARCH,
        if send { "" } else { " (nothing sent)" },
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
}

/// One endpoint: its audio thread, and the addresses of its receive
/// sockets (flow k arrives on socket k).
fn side(
    channels: usize,
    flows: usize,
    clock: &Arc<MediaClock>,
    realtime: bool,
) -> (Audio, Vec<SocketAddrV4>) {
    let bind = || UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).expect("a socket on 127.0.0.1");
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
        },
        tx,
        rx,
    )
    .expect("audio thread");
    (audio, addresses)
}

/// Every channel to the other side, flow k from socket k to its socket k;
/// without `send`, only the receive flows.
fn plan(channels: usize, to: &[SocketAddrV4], send: bool) -> Plan {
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
                frames_per_packet: FRAMES_PER_PACKET,
            })
            .collect(),
        rx: (0..to.len())
            .map(|k| RxFlow {
                socket: k,
                source: Ipv4Addr::LOCALHOST,
                channels: of_flow(k),
                frames_per_packet: FRAMES_PER_PACKET,
            })
            .collect(),
        tx_latency_ns: LATENCY_NS,
        rx_latency_ns: LATENCY_NS,
    }
}

/// The counters printed: sent, received, late, gaps, receive errors, send
/// errors, late wake-ups.
fn counts(s: &Stats) -> [u64; 7] {
    [
        &s.tx_packets,
        &s.rx_packets,
        &s.late_packets,
        &s.gaps,
        &s.recv_errors,
        &s.send_errors,
        &s.late_wakeups,
    ]
    .map(Stats::get)
}

/// The process's CPU time.
mod cpu {
    /// A reading: CPU used and a reference clock in the same unit, and the
    /// tick-sampled user + kernel time in 100 ns units where there is one.
    #[derive(Clone, Copy)]
    #[cfg_attr(
        not(any(target_os = "linux", all(windows, target_arch = "x86_64"))),
        allow(dead_code)
    )]
    pub struct Reading {
        used: u64,
        reference: u64,
        sampled: Option<u64>,
    }

    /// CPU used over the reference clock between two readings, %.
    pub fn percent(a: Option<Reading>, b: Option<Reading>) -> Option<f64> {
        let (a, b) = (a?, b?);
        let span = b.reference.checked_sub(a.reference)?;
        (span > 0).then(|| 100.0 * b.used.saturating_sub(a.used) as f64 / span as f64)
    }

    /// The tick-sampled times between two readings over `secs`, %.
    pub fn sampled_percent(a: Option<Reading>, b: Option<Reading>, secs: f64) -> Option<f64> {
        let used = b?.sampled?.checked_sub(a?.sampled?)?;
        Some(100.0 * used as f64 / 1e7 / secs)
    }

    /// Cycles this process used and the time-stamp counter, which Windows
    /// counts thread cycles in; and its process times.
    #[cfg(all(windows, target_arch = "x86_64"))]
    pub fn now() -> Option<Reading> {
        use core::ffi::c_void;
        #[link(name = "kernel32")]
        extern "system" {
            fn GetCurrentProcess() -> *mut c_void;
            fn QueryProcessCycleTime(process: *mut c_void, cycles: *mut u64) -> i32;
            fn GetProcessTimes(
                process: *mut c_void,
                creation: *mut u64,
                exit: *mut u64,
                kernel: *mut u64,
                user: *mut u64,
            ) -> i32;
        }
        let (mut cycles, mut times) = (0u64, [0u64; 4]);
        // SAFETY: the pseudo-handle of this process; every pointer is to a
        // writable u64 (a FILETIME has the same size and layout).
        let (ok, sampled) = unsafe {
            let process = GetCurrentProcess();
            let ok = QueryProcessCycleTime(process, &mut cycles) != 0;
            let [c, e, k, u] = &mut times;
            let sampled = GetProcessTimes(process, c, e, k, u) != 0;
            (ok, sampled.then_some(times[2] + times[3]))
        };
        // SAFETY: reading the time-stamp counter has no preconditions on
        // x86-64.
        let reference = unsafe { core::arch::x86_64::_rdtsc() };
        ok.then_some(Reading {
            used: cycles,
            reference,
            sampled,
        })
    }

    /// CPU time this process used and the monotonic clock, ns.
    #[cfg(target_os = "linux")]
    pub fn now() -> Option<Reading> {
        let read = |clock| {
            let mut ts = libc::timespec {
                tv_sec: 0,
                tv_nsec: 0,
            };
            // SAFETY: `ts` is a valid, writable timespec.
            let r = unsafe { libc::clock_gettime(clock, &mut ts) };
            (r == 0).then(|| ts.tv_sec as u64 * 1_000_000_000 + ts.tv_nsec as u64)
        };
        Some(Reading {
            used: read(libc::CLOCK_PROCESS_CPUTIME_ID)?,
            reference: read(libc::CLOCK_MONOTONIC)?,
            sampled: None,
        })
    }

    /// Not counted here.
    #[cfg(not(any(target_os = "linux", all(windows, target_arch = "x86_64"))))]
    pub fn now() -> Option<Reading> {
        None
    }
}
