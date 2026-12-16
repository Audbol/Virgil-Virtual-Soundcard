//! sine: a device that sends a sine on every transmit channel and checks
//! what it receives against the same sines, sample by sample. A bench tool
//! for M4, not part of the library.
//!
//!   sine [--rate HZ] [--tick US] [--delay US] [--latency US] [--slots N] [--no-sine] [--no-check] [--no-ptp] [--ptp-lead] [--sweep SECS] [--trace FILE] [--speed MBPS] [--ports FIRST] [--record FILE] IFACE_IP NAME TX RX SECS
//!
//! Transmit channel k (1-based) carries a sine of period 47 + k samples,
//! as a function of the media frame, so any receiver can tell what each
//! frame should hold. Route receive channels with the `route` example (or
//! Dante Controller); a receive channel routed to channel `NN` of any
//! device is checked against sine NN once its flow runs (unicast or
//! multicast): from another
//! `sine` device every frame must match at phase 0 (the samples arrived on
//! the frames they were sent from). From elsewhere (released Virgil playing
//! the same sines from an ALSA program) the checker first finds the phase,
//! then counts every frame that breaks it; a channel whose phase is never
//! found (near-silence) is counted as other.
//!
//! Prints one line a second and a summary: packets, late packets, gaps,
//! the oldest packet on arrival, wake-up lag, keepalives, and the frames
//! checked, off by one 24-bit step (released Virgil dithers what it
//! sends), wrong and silent. `--no-sine` sends silence and `--no-check`
//! skips the comparison, to measure the library's own CPU use.
//! `--trace FILE` writes every request a controller sends (ARC, cmc, the
//! control port and flow control; not mDNS) to FILE with our answer's
//! result, to find what a controller asks that goes unanswered.
//! The interface status answer carries the adapter's MAC and netmask and
//! `--speed` (Mbit/s; 0 shows as "Unavailable" in Dante Controller). The
//! device id stays the one made from the address.
//! The device follows the network's PTP leader (`--no-ptp`: TAI instead;
//! `--ptp-lead`: it leads, as released Virgil does, when no better leader
//! is heard for 3 s) and the status line shows the follower or the leader; on the bench, where released Virgil
//! leads with TAI, `tai` is how far our media clock is from it.
//! `--delay US` sends each frame at its media time + US (default 0, as the
//! device does; negative sends ahead). `--sweep SECS` steps it through -3, -1, 0,
//! +1, +2 and +3 ms, SECS seconds each, round and round: to see how a
//! receiver reports the timing (its heartbeat's flow latency).
//! `--latency US` sets the device's latency both ways (default 4 ms): a
//! packet older than it on arrival counts as late.
//! `--slots N` asks transmitters for N channels per flow (default 8, as
//! released Virgil asks). `--rate HZ` runs the device at 44100, 48000
//! (the default), 88200 or 96000 Hz; the sines are in samples, so their
//! pitch follows the rate.
//! `--ports FIRST` puts the cmc port at FIRST and the control port at
//! FIRST + 1 (as `device`), for a computer where another program holds
//! the standard ports and the alternates; with `--no-ptp` the example then
//! runs beside released Virgil or Dante Virtual Soundcard, on this
//! computer's clock (packets from a network on another time base count as
//! late).
//! `--record FILE` writes what the receive ring holds as the checker passes
//! it, for every receive channel: blocks of the first media frame (u64),
//! the frame count (u32) and the frames' samples (i32 per channel, as the
//! ring holds them), all little-endian. To compare a receiver's audio with
//! a capture of the packets.

use std::io::Write;
use std::net::Ipv4Addr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use dante_net::audio::{frame_of, Ring, Stats};
use dante_net::clock::MediaClock;
use dante_net::device::{Config, Device, Trace};
use dante_net::sys;
use dante_proto::conmon::{self, Query};
use dante_proto::receive::subscription;
use network_interface::{Addr, NetworkInterface, NetworkInterfaceConfig};

/// `--sweep SECS` steps the send delay through these, µs, SECS each.
const SWEEP_US: [i64; 6] = [-3000, -1000, 0, 1000, 2000, 3000];

/// How far ahead of the media clock the generator writes.
const LEAD_NS: i64 = 20_000_000;
/// Transmit channel numbers the checker has sines for.
const CHECKED: usize = 512;

/// One period of transmit channel `k`'s sine (1-based), 24-bit in the top
/// bits of an i32 so it survives the wire unchanged.
fn table(k: usize) -> Vec<i32> {
    let period = 47 + k;
    (0..period)
        .map(|i| {
            let x = (i as f64 / period as f64 * std::f64::consts::TAU).sin();
            ((x * 0.5 * 8_388_607.0).round() as i32) << 8
        })
        .collect()
}

/// One request for `--trace`: when, which socket, who, what we answered,
/// and its bytes.
fn trace_line(t: &Trace, at: f32) -> String {
    let word = |b: &[u8], i: usize| {
        b.get(i..i + 2)
            .map_or(0, |w| u16::from_be_bytes([w[0], w[1]]))
    };
    let answer = match (t.socket, &t.answer) {
        ("control", _) => match conmon::parse_query(&t.request) {
            Some(q @ (Query::Clock | Query::Statistics)) => format!("{q:?}, not answered"),
            Some(q) => format!("{q:?}, answered on 8702"),
            None => "not a status query, not answered".into(),
        },
        (_, Some(a)) => format!("answered {:#06x}, {} bytes", word(a, 8), a.len()),
        (_, None) => "not answered".into(),
    };
    let bytes: Vec<String> = t.request.iter().map(|b| format!("{b:02x}")).collect();
    format!(
        "{at:8.2} s  {} from {}: {} bytes, {answer}
           {}",
        t.socket,
        t.from,
        t.request.len(),
        bytes.join(" ")
    )
}

fn generate(
    ring: Arc<Ring>,
    rate: u32,
    delay_ns: i64,
    stop: Arc<AtomicBool>,
    clock: Arc<MediaClock>,
) {
    let tables: Vec<Vec<i32>> = (1..=ring.channels()).map(table).collect();
    let mut written = frame_of(clock.now() - delay_ns, rate);
    while !stop.load(Ordering::Relaxed) {
        let until = frame_of(clock.now() - delay_ns + LEAD_NS, rate);
        // Far ahead or behind (the clock moved to PTP time): start again.
        if until > written + ring.frames() / 2 || until + ring.frames() / 2 < written {
            written = until - ring.frames() / 4;
        }
        for (c, t) in tables.iter().enumerate() {
            let mut phase = (written % t.len() as u64) as usize;
            for f in written..until {
                ring.set(f, c, t[phase]);
                phase += 1;
                if phase == t.len() {
                    phase = 0;
                }
            }
        }
        written = until.max(written);
        std::thread::sleep(Duration::from_millis(2));
    }
}

/// What one receive channel is locked to.
#[derive(Clone, Copy)]
enum Lock {
    /// Not receiving.
    Off,
    /// Receiving from frame `.0` on; phase not found yet.
    Searching(u64),
    /// Expected sample of frame f is `table[(f + phase) % period]`.
    Phase(u64),
}

#[derive(Default)]
struct Check {
    frames: u64,
    /// Off by one 24-bit step: released Virgil dithers what it sends.
    near: u64,
    wrong: u64,
    silent: u64,
    other: u64,
}

/// The PTP follower's state: leader, path delay, the last Sync's offset
/// from the estimate and the rate; on the bench, where the leader's time is
/// TAI, also how far our media clock is from TAI.
fn ptp_text(d: &Device) -> String {
    let Some(f) = d.ptp() else {
        return "ptp off".into();
    };
    if let Some(lead) = d.ptp_lead().filter(|_| d.ptp_leading()) {
        let s = lead.stats();
        let u = lead.leader().source.uuid;
        return format!(
            "ptp Leading {:02x}{:02x}{:02x}{:02x}{:02x}{:02x} syncs {} delay 0.0 us offset +0.0 us rate +0.00 ppm steps {} answered {}",
            u[0], u[1], u[2], u[3], u[4], u[5],
            s.syncs,
            f.stats().steps,
            s.delay_resps,
        );
    }
    let s = f.stats();
    let leader = f.leader().map_or("none".into(), |l| {
        let u = l.source.uuid;
        format!(
            "{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
            u[0], u[1], u[2], u[3], u[4], u[5]
        )
    });
    let rate = f.clock().map_or(0.0, |c| c.rate * 1e6);
    let tai = d.clock().now() - sys::tai_ns();
    let vs_tai = if tai.abs() < 1_000_000_000 {
        format!(" tai {:+.1} us", tai as f64 / 1000.0)
    } else {
        String::new()
    };
    format!(
        "ptp {:?} {leader} syncs {} delay {:.1} us offset {:+.1} us rate {rate:+.2} ppm steps {}{vs_tai}",
        f.state(),
        s.syncs,
        s.delay_ns as f64 / 1000.0,
        s.offset_ns as f64 / 1000.0,
        s.steps,
    )
}

/// The MAC and netmask of the adapter that has `address`, for the status
/// answers.
fn adapter_of(address: Ipv4Addr) -> (Option<[u8; 6]>, Option<Ipv4Addr>) {
    let Ok(interfaces) = NetworkInterface::show() else {
        return (None, None);
    };
    let Some((interface, netmask)) = interfaces.iter().find_map(|i| {
        i.addr.iter().find_map(|a| match a {
            Addr::V4(v4) if v4.ip == address => Some((i, v4.netmask)),
            _ => None,
        })
    }) else {
        return (None, None);
    };
    let mac = interface.mac_addr.as_deref().and_then(|text| {
        let bytes: Vec<u8> = text
            .split([':', '-'])
            .map(|part| u8::from_str_radix(part, 16).ok())
            .collect::<Option<_>>()?;
        let mac: [u8; 6] = bytes.try_into().ok()?;
        (mac != [0; 6]).then_some(mac)
    });
    (mac, netmask)
}

fn main() {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let mut flag = |name: &str| {
        let i = args.iter().position(|a| a == name)?;
        args.remove(i);
        Some(())
    };
    let sine = flag("--no-sine").is_none();
    let check = flag("--no-check").is_none();
    let ptp = flag("--no-ptp").is_none();
    let ptp_lead = flag("--ptp-lead").is_some();
    let trace_file = args.iter().position(|a| a == "--trace").map(|i| {
        args.remove(i);
        args.remove(i)
    });
    let record_file = args.iter().position(|a| a == "--record").map(|i| {
        args.remove(i);
        args.remove(i)
    });
    let mut value = |name: &str| -> Option<i64> {
        let i = args.iter().position(|a| a == name)?;
        args.remove(i);
        Some(args.remove(i).parse().expect("a number"))
    };
    let tick_us = value("--tick").unwrap_or(1000);
    let delay_us = value("--delay");
    let latency_us = value("--latency");
    let sweep = value("--sweep").filter(|&s| s > 0);
    let speed = value("--speed").unwrap_or(0);
    let slots = value("--slots");
    let ports = value("--ports").map(|p| u16::try_from(p).expect("--ports: 1 to 65534"));
    let rate = match value("--rate").unwrap_or(48_000) {
        r @ (44_100 | 48_000 | 88_200 | 96_000) => r as u32,
        r => {
            eprintln!("sine: --rate {r}: 44100, 48000, 88200 or 96000");
            std::process::exit(2);
        }
    };
    if args.len() != 5 {
        eprintln!(
            "usage: sine [--rate HZ] [--tick US] [--delay US] [--latency US] [--slots N] [--no-sine] [--no-check] [--no-ptp] [--ptp-lead] [--sweep SECS] [--trace FILE] [--speed MBPS] [--ports FIRST] [--record FILE] IFACE_IP NAME TX RX SECS"
        );
        std::process::exit(2);
    }
    let interface: Ipv4Addr = args[0].parse().expect("an IPv4 address");
    let (tx, rx): (u16, u16) = (args[2].parse().unwrap(), args[3].parse().unwrap());
    let secs: u64 = args[4].parse().unwrap();

    let mut config = Config::new(interface, &args[1], tx, rx);
    config.audio.sample_rate = rate;
    config.audio.tick_ns = tick_us * 1000;
    if let Some(n) = slots {
        config.audio.flow_slots = u16::try_from(n).expect("--slots: 1 to 65535");
    }
    if let Some(us) = delay_us {
        config.audio.send_delay_ns = us * 1000;
    }
    if let Some(us) = latency_us {
        let ns = u32::try_from(us * 1000).expect("--latency: 1 to 4294967 us");
        config.tx_latency_ns = ns;
        config.rx_latency_ns = ns;
    }
    // The generator writes ahead of the earliest send.
    let send_delay_ns = if sweep.is_some() {
        SWEEP_US[0] * 1000
    } else {
        config.audio.send_delay_ns
    }
    .min(config.audio.send_delay_ns);
    config.trace = trace_file.is_some();
    config.ptp = ptp;
    config.ptp_lead = ptp_lead;
    if let Some(first) = ports {
        config.cmc_port = first;
        config.control_port = first.checked_add(1).expect("--ports: 1 to 65534");
    }
    config.link.speed_mbps = u32::try_from(speed).unwrap_or(0);
    let (mac, netmask) = adapter_of(interface);
    if let Some(mac) = mac {
        config.link.mac = mac;
    }
    if let Some(netmask) = netmask {
        config.link.netmask = netmask.octets();
    }
    let mut trace = trace_file.map(|path| {
        std::fs::File::create(&path).unwrap_or_else(|e| {
            eprintln!("sine: {path}: {e}");
            std::process::exit(1);
        })
    });
    let mut record = record_file.map(|path| {
        std::io::BufWriter::new(std::fs::File::create(&path).unwrap_or_else(|e| {
            eprintln!("sine: {path}: {e}");
            std::process::exit(1);
        }))
    });
    let mut device = Device::start(config).unwrap_or_else(|e| {
        eprintln!("sine: {e}");
        std::process::exit(1);
    });
    let stop = Arc::new(AtomicBool::new(false));
    let generator = sine.then(|| {
        let (ring, stop, clock) = (device.tx_ring().clone(), stop.clone(), device.clock());
        std::thread::spawn(move || generate(ring, rate, send_delay_ns, stop, clock))
    });

    // Any channel number a source may have: its channel NN is checked
    // against sine NN.
    let tables: Vec<Vec<i32>> = (1..=CHECKED).map(table).collect();
    let rx_ring = device.rx_ring().clone();
    // Per receive channel: whether and how it is locked to its sine.
    let mut locks = vec![Lock::Off; usize::from(rx)];
    let mut checked = 0u64;
    let mut phases: Vec<Option<u64>> = vec![None; usize::from(rx)];
    let mut total = Check::default();
    let start = Instant::now();
    // Wall-clock start, to line the status lines up with a capture.
    if let Ok(since) = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH) {
        println!(
            "start {:.3} s since 1970 (system clock)",
            since.as_secs_f64()
        );
    }
    let mut next_report = 1;
    let latency_ns = i64::from(device.control.rx_latency_ns);
    let clock = device.clock();
    if let Some(e) = device.ptp_error() {
        eprintln!("sine: no PTP: {e}");
    }
    let stats_line = |d: &Device, c: &Check, t: u64| {
        let s = d.audio_stats();
        let ms = |frames: u64| frames as f64 * 1000.0 / f64::from(rate);
        format!(
            "{t:>4} s  send_delay {} us  tx {} rx {} late {} gaps {} missing {} recv_err {} send_err {}  age {:.2} ms  send lag {:.3} ms, worst {:.2} ms  lag {:.2} ms (>1 ms {}, >2 ms {})  ka out {} in {}  check {} near {} wrong {} silent {} other {}  {}",
            d.send_delay_ns() / 1000,
            Stats::get(&s.tx_packets),
            Stats::get(&s.rx_packets),
            Stats::get(&s.late_packets),
            Stats::get(&s.gaps),
            Stats::get(&s.missing_samples),
            Stats::get(&s.recv_errors),
            Stats::get(&s.send_errors),
            ms(s.take_max_age()),
            ms(Stats::get(&s.send_lag_samples)) / Stats::get(&s.tx_packets).max(1) as f64,
            ms(s.take_max_send_lag()),
            ms(s.take_max_wakeup_lag()),
            Stats::get(&s.lag_over[1]),
            Stats::get(&s.lag_over[2]),
            d.stats.keepalives_sent,
            d.stats.keepalives_heard,
            c.frames,
            c.near,
            c.wrong,
            c.silent,
            c.other,
            ptp_text(d),
        )
    };
    while start.elapsed() < Duration::from_secs(secs) {
        if device.run_for(Duration::from_millis(10), None).is_err() || !device.audio_running() {
            eprintln!("sine: device stopped");
            break;
        }
        while let Some(t) = device.pop_trace() {
            if let (Some(file), false) = (trace.as_mut(), t.socket == "mdns") {
                let _ = writeln!(file, "{}", trace_line(&t, start.elapsed().as_secs_f32()));
            }
        }
        let now = frame_of(clock.now() - latency_ns - 2_000_000, rate);
        if checked == 0 || now + u64::from(rate) < checked {
            checked = now;
        }
        for (n, slot) in device.control.rx().iter().enumerate() {
            let receiving = matches!(slot.status, subscription::DYNAMIC | subscription::STATIC);
            locks[n] = match (receiving, locks[n]) {
                // Once its flow runs, plus a moment to settle.
                (true, Lock::Off) => Lock::Searching(now + u64::from(rate) / 10),
                (true, lock) => lock,
                (false, _) => Lock::Off,
            };
        }
        if check && now > checked {
            for (n, slot) in device.control.rx().iter().enumerate() {
                let k = slot
                    .source
                    .as_ref()
                    .and_then(|(c, _)| c.parse::<usize>().ok())
                    .filter(|k| (1..=CHECKED).contains(k));
                let first = match (locks[n], k) {
                    (Lock::Off, _) => continue,
                    (Lock::Searching(first), _) if first >= now => continue,
                    (Lock::Searching(first), Some(k)) => {
                        let t = &tables[k - 1];
                        let period = t.len() as u64;
                        let at = checked.max(first);
                        // Within one 24-bit step, for a dithering sender.
                        let fits = |p: u64| {
                            (at..at + 16).all(|f| {
                                let want = t[((f + p) % period) as usize];
                                (i64::from(rx_ring.get(f, n)) - i64::from(want)).abs() <= 256
                            })
                        };
                        match (0..period).find(|&p| fits(p)) {
                            Some(p) => {
                                locks[n] = Lock::Phase(p);
                                phases[n] = Some(p);
                                at
                            }
                            None => {
                                total.other += now - at;
                                continue;
                            }
                        }
                    }
                    (Lock::Searching(first), None) => {
                        total.other += now - checked.max(first);
                        continue;
                    }
                    (Lock::Phase(_), _) => checked,
                };
                let (Lock::Phase(p), Some(k)) = (locks[n], k) else {
                    continue;
                };
                let t = &tables[k - 1];
                for f in first..now {
                    let got = rx_ring.get(f, n);
                    total.frames += 1;
                    let want = t[((f + p) % t.len() as u64) as usize];
                    if got != want {
                        if got == 0 {
                            total.silent += 1;
                        } else if (i64::from(got) - i64::from(want)).abs() <= 256 {
                            total.near += 1;
                        } else {
                            total.wrong += 1;
                        }
                    }
                }
            }
        }
        if let Some(out) = record.as_mut().filter(|_| now > checked) {
            let count = now - checked;
            let mut block = Vec::with_capacity(12 + count as usize * usize::from(rx) * 4);
            block.extend_from_slice(&checked.to_le_bytes());
            block.extend_from_slice(&u32::try_from(count).unwrap_or(u32::MAX).to_le_bytes());
            for f in checked..checked + u64::from(u32::try_from(count).unwrap_or(u32::MAX)) {
                for n in 0..usize::from(rx) {
                    block.extend_from_slice(&rx_ring.get(f, n).to_le_bytes());
                }
            }
            if let Err(e) = out.write_all(&block) {
                eprintln!("sine: --record: {e}");
                record = None;
            }
        }
        checked = checked.max(now);
        let t = start.elapsed().as_secs();
        if let Some(every) = sweep.map(|s| s as u64) {
            let step = SWEEP_US[(t / every) as usize % SWEEP_US.len()] * 1000;
            if device.send_delay_ns() != step {
                device.set_send_delay_ns(step);
            }
        }
        if t >= next_report {
            next_report = t + 1;
            println!("{}", stats_line(&device, &total, t));
        }
    }
    if let Some(mut out) = record.take() {
        if let Err(e) = out.flush() {
            eprintln!("sine: --record: {e}");
        }
    }
    stop.store(true, Ordering::Relaxed);
    if let Some(g) = generator {
        let _ = g.join();
    }
    println!(
        "end   {}",
        stats_line(&device, &total, start.elapsed().as_secs())
    );
    let s = &device.stats;
    println!(
        "flows: {} out, {} in; requests in {} answered {}, out {} replies {}",
        device.tx_flows().len(),
        device.rx_flows().len(),
        s.flow_requests_in,
        s.flow_answers,
        s.flow_requests_out,
        s.flow_replies
    );
    for (n, slot) in device.control.rx().iter().enumerate() {
        if let Some((c, d)) = &slot.source {
            if n < 4 || !matches!(slot.status, subscription::DYNAMIC | subscription::STATIC) {
                let phase = phases[n].map_or("none".into(), |p| p.to_string());
                println!(
                    "  rx {:>2} <- {c}@{d}: status {:#06x}, phase {phase}",
                    n + 1,
                    slot.status
                );
            }
        }
    }
    device.shutdown();
}
