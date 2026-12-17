use super::*;
use std::net::SocketAddr;
use std::time::Duration;

const FRAMES: usize = 16_384;

fn v4(socket: &UdpSocket) -> SocketAddrV4 {
    match socket.local_addr().unwrap() {
        SocketAddr::V4(a) => a,
        SocketAddr::V6(_) => panic!("IPv4"),
    }
}

/// A transmit ring whose every sample says where it is.
fn marked(channels: usize) -> Arc<Ring> {
    let ring = Ring::new(channels, FRAMES);
    for f in 0..FRAMES as u64 {
        for c in 0..channels {
            ring.set(f, c, ((f as i32) << 12 | (c as i32) << 8) & !0xFF);
        }
    }
    Arc::new(ring)
}

fn config(tx: Arc<Ring>, rx: Arc<Ring>, send_delay_ns: i64, offsets: (u64, u64)) -> Config {
    Config {
        sample_rate: 48_000,
        encoding: Encoding::Pcm24,
        clock: Arc::new(crate::clock::MediaClock::new()),
        tick_ns: 1_000_000,
        send_delay_ns,
        tx,
        rx,
        realtime: None,
        tx_ring_offset: offsets.0,
        rx_ring_offset: offsets.1,
        registered_io: None,
        spin_ns: 0,
    }
}

/// One endpoint sends three channels of `marked` in two flows to another.
fn run(rx_latency_ns: i64, send_delay_ns: i64) -> (Arc<Ring>, Arc<Ring>, Audio, Audio) {
    run_offset(rx_latency_ns, send_delay_ns, (0, 0))
}

/// As [`run`], the sender's ring `offsets.0` frames behind the stamps and
/// the receiver's `offsets.1` frames ahead of them.
fn run_offset(
    rx_latency_ns: i64,
    send_delay_ns: i64,
    offsets: (u64, u64),
) -> (Arc<Ring>, Arc<Ring>, Audio, Audio) {
    run_with(rx_latency_ns, send_delay_ns, offsets, false, 0)
}

/// A socket on 127.0.0.1; with `rio`, one for RIO.
fn bind(rio: bool) -> UdpSocket {
    #[cfg(windows)]
    if rio {
        let socket = crate::rio::socket().unwrap();
        let address = SocketAddrV4::new(Ipv4Addr::LOCALHOST, 0);
        socket.bind(&address.into()).unwrap();
        return socket.into();
    }
    assert!(!rio);
    UdpSocket::bind("127.0.0.1:0").unwrap()
}

/// As [`run_offset`]; with `rio`, both threads use RIO.
fn run_with(
    rx_latency_ns: i64,
    send_delay_ns: i64,
    offsets: (u64, u64),
    rio: bool,
    spin_ns: i64,
) -> (Arc<Ring>, Arc<Ring>, Audio, Audio) {
    let tx_ring = marked(4);
    let quiet = Arc::new(Ring::new(4, FRAMES));
    let rx_ring = Arc::new(Ring::new(4, FRAMES));
    let sockets: Vec<UdpSocket> = (0..2).map(|_| bind(rio)).collect();
    let destinations: Vec<SocketAddrV4> = sockets.iter().map(v4).collect();
    let tx_sockets: Vec<UdpSocket> = (0..2).map(|_| bind(rio)).collect();
    let sources: Vec<SocketAddrV4> = tx_sockets.iter().map(v4).collect();
    let registered = |n: usize| -> Config {
        let mut c = config(
            tx_ring.clone(),
            quiet.clone(),
            send_delay_ns,
            (offsets.0, 0),
        );
        c.registered_io = rio.then_some(n);
        c.spin_ns = spin_ns;
        c
    };
    let sender = Audio::start(registered(0), tx_sockets, Vec::new()).unwrap();
    let mut c = config(quiet.clone(), rx_ring.clone(), 0, (0, offsets.1));
    c.registered_io = rio.then_some(2);
    c.spin_ns = spin_ns;
    let receiver = Audio::start(c, Vec::new(), sockets).unwrap();
    receiver.set_plan(Plan {
        tx: Vec::new(),
        rx: vec![
            RxFlow {
                socket: 0,
                source: Ipv4Addr::LOCALHOST,
                channels: vec![1, 2],
                frames_per_packet: 32,
            },
            RxFlow {
                socket: 1,
                source: Ipv4Addr::LOCALHOST,
                channels: vec![4],
                frames_per_packet: 16,
            },
        ],
        rx_latency_ns,
        ..Plan::default()
    });
    sender.set_plan(Plan {
        tx: vec![
            TxFlow {
                key: (1, 1),
                socket: 0,
                destination: destinations[0],
                slots: vec![1, 2],
                frames_per_packet: 32,
            },
            TxFlow {
                key: (2, 2),
                socket: 1,
                destination: destinations[1],
                slots: vec![3],
                frames_per_packet: 16,
            },
        ],
        // Enough for frames sent late on purpose.
        tx_latency_ns: 20_000_000 + send_delay_ns.max(0),
        ..Plan::default()
    });
    std::thread::sleep(Duration::from_millis(400));
    // Each flow came from its own socket.
    for (i, source) in sources.iter().enumerate() {
        let got = unpack(receiver.shared().sources[i].load(Ordering::Relaxed));
        assert_eq!(got, Some(*source));
    }
    (tx_ring, rx_ring, sender, receiver)
}

#[test]
fn samples_arrive_where_they_were_sent() {
    let (tx_ring, rx_ring, mut sender, mut receiver) = run(60_000_000, 0);
    let now = frame_of(sys::tai_ns(), 48_000);
    sender.stop();
    receiver.stop();
    let rx = &receiver.shared().stats;
    let tx = &sender.shared().stats;
    assert!(Stats::get(&tx.tx_packets) > 500);
    assert!(Stats::get(&rx.rx_packets) > 500);
    assert_eq!(Stats::get(&rx.late_packets), 0);
    assert_eq!(Stats::get(&rx.gaps), 0);
    assert_eq!(Stats::get(&rx.recv_errors), 0);
    assert_eq!(Stats::get(&tx.send_errors), 0);
    assert!(rx.take_max_age() > 0);
    // 100 ms of frames that must have arrived by now, and are less than
    // half a ring old (older ones are cleared for reuse): channels 1 and 2
    // as sent; channel 4 holds transmit channel 3; channel 3 is silent.
    for f in now - 7_200..now - 2_400 {
        assert_eq!(rx_ring.get(f, 0), tx_ring.get(f, 0), "frame {f}");
        assert_eq!(rx_ring.get(f, 1), tx_ring.get(f, 1));
        assert_eq!(rx_ring.get(f, 2), 0);
        assert_eq!(rx_ring.get(f, 3), tx_ring.get(f, 2));
    }
    // The sources the control thread sends keepalives to.
    let source = unpack(receiver.shared().sources[0].load(Ordering::Relaxed));
    assert_eq!(source.map(|s| *s.ip()), Some(Ipv4Addr::LOCALHOST));
}

/// Through RIO the samples arrive as through ordinary sockets, and the
/// receiver's thread sends the keepalives that the sender's takes.
#[cfg(windows)]
#[test]
fn registered_io_carries_samples_and_keepalives() {
    let (tx_ring, rx_ring, mut sender, mut receiver) = run_with(60_000_000, 0, (0, 0), true, 0);
    std::thread::sleep(Duration::from_millis(300));
    let now = frame_of(sys::tai_ns(), 48_000);
    sender.stop();
    receiver.stop();
    let rx = &receiver.shared().stats;
    let tx = &sender.shared().stats;
    assert!(Stats::get(&tx.tx_packets) > 500);
    assert!(Stats::get(&rx.rx_packets) > 500);
    assert_eq!(Stats::get(&rx.late_packets), 0);
    assert_eq!(Stats::get(&rx.gaps), 0);
    assert_eq!(Stats::get(&rx.recv_errors), 0);
    assert_eq!(Stats::get(&tx.send_errors), 0);
    assert_eq!(Stats::get(&rx.send_errors), 0);
    // It woke for datagrams between its ticks, not only on them.
    assert!(Stats::get(&rx.arrivals) > 100);
    for f in now - 7_200..now - 2_400 {
        assert_eq!(rx_ring.get(f, 0), tx_ring.get(f, 0), "frame {f}");
        assert_eq!(rx_ring.get(f, 1), tx_ring.get(f, 1));
        assert_eq!(rx_ring.get(f, 2), 0);
        assert_eq!(rx_ring.get(f, 3), tx_ring.get(f, 2));
    }
    // Keepalives each way: from each receive socket to its flow's source,
    // where the sender saw them come from.
    assert!(Stats::get(&rx.keepalives_sent) >= 4);
    let shared = sender.shared();
    for k in 0..2 {
        assert!(shared.keepalives_heard[k].load(Ordering::Relaxed) >= 2);
        let from = unpack(shared.keepalives[k].load(Ordering::Relaxed)).unwrap();
        let to = unpack(receiver.shared().sources[k].load(Ordering::Relaxed)).unwrap();
        assert_eq!(*from.ip(), Ipv4Addr::LOCALHOST);
        assert_ne!(from, to);
    }
}

/// Waiting the last 0.25 ms busy before each wake-up (Windows), both
/// threads still carry every frame, and the receiver still wakes for
/// datagrams that arrive while it waits.
#[cfg(windows)]
#[test]
fn spinning_threads_carry_samples_and_wake_for_datagrams() {
    let (tx_ring, rx_ring, mut sender, mut receiver) =
        run_with(60_000_000, 0, (0, 0), true, 250_000);
    std::thread::sleep(Duration::from_millis(300));
    let now = frame_of(sys::tai_ns(), 48_000);
    sender.stop();
    receiver.stop();
    let rx = &receiver.shared().stats;
    assert!(Stats::get(&sender.shared().stats.tx_packets) > 500);
    assert!(Stats::get(&rx.rx_packets) > 500);
    assert_eq!(Stats::get(&rx.gaps), 0);
    assert!(Stats::get(&rx.arrivals) > 100);
    for f in now - 7_200..now - 2_400 {
        assert_eq!(rx_ring.get(f, 0), tx_ring.get(f, 0), "frame {f}");
        assert_eq!(rx_ring.get(f, 3), tx_ring.get(f, 2));
    }
}

#[test]
fn late_packets_are_counted_and_still_written() {
    // With no receive latency every packet is late, yet still written: a
    // caller reading the ring later than the latency (Virgil) still plays
    // it.
    let (tx_ring, rx_ring, mut sender, mut receiver) = run(0, 0);
    let now = frame_of(sys::tai_ns(), 48_000);
    sender.stop();
    receiver.stop();
    let rx = &receiver.shared().stats;
    assert!(Stats::get(&rx.rx_packets) > 500);
    assert!(Stats::get(&rx.late_packets) > 500);
    assert_eq!(Stats::get(&rx.gaps), 0);
    for f in now - 7_200..now - 2_400 {
        assert_eq!(rx_ring.get(f, 0), tx_ring.get(f, 0), "frame {f}");
        assert_eq!(rx_ring.get(f, 3), tx_ring.get(f, 2));
    }
}

#[test]
fn packets_half_a_ring_late_are_dropped() {
    // Sent 200 ms after their media time, more than half the 341 ms ring:
    // written, they would land on frames already cleared for later.
    let (_, rx_ring, mut sender, mut receiver) = run(60_000_000, 200_000_000);
    let now = frame_of(sys::tai_ns(), 48_000);
    sender.stop();
    receiver.stop();
    let rx = &receiver.shared().stats;
    assert_eq!(Stats::get(&rx.rx_packets), 0);
    assert!(Stats::get(&rx.late_packets) > 500);
    assert!((now - 16_384..now + 8_000).all(|f| rx_ring.get(f, 0) == 0));
    // Still known, for keepalives.
    assert_ne!(receiver.shared().sources[1].load(Ordering::Relaxed), 0);
}

#[test]
fn muted_audio_sends_nothing_and_takes_nothing_in() {
    let (_, rx_ring, mut sender, mut receiver) = run(60_000_000, 0);
    let (rx, tx) = (receiver.shared_handle(), sender.shared_handle());
    let (rx, tx) = (&rx.stats, &tx.stats);
    // The receiver mutes: what comes is dropped and counted only as muted,
    // and nothing plays.
    receiver.set_muted(true);
    assert!(receiver.muted());
    std::thread::sleep(Duration::from_millis(50));
    let used = Stats::get(&rx.rx_packets);
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(Stats::get(&rx.rx_packets), used);
    assert!(Stats::get(&rx.muted_packets) > 200);
    let now = frame_of(sys::tai_ns(), 48_000);
    assert!((now - 4_800..now - 480).all(|f| rx_ring.get(f, 0) == 0));
    // Still known, for keepalives.
    assert_ne!(receiver.shared().sources[0].load(Ordering::Relaxed), 0);
    // The sender mutes too: nothing goes out.
    sender.set_muted(true);
    std::thread::sleep(Duration::from_millis(50));
    let (sent, dropped) = (Stats::get(&tx.tx_packets), Stats::get(&rx.muted_packets));
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(Stats::get(&tx.tx_packets), sent);
    assert_eq!(Stats::get(&rx.muted_packets), dropped);
    // Both unmute: the flows start again from the media time, with no gap
    // or jump counted for the time muted.
    sender.set_muted(false);
    receiver.set_muted(false);
    std::thread::sleep(Duration::from_millis(300));
    sender.stop();
    receiver.stop();
    assert!(Stats::get(&rx.rx_packets) > used + 200);
    assert_eq!(Stats::get(&rx.gaps), 0);
    assert_eq!(Stats::get(&rx.late_packets), 0);
    assert_eq!(Stats::get(&tx.clock_jumps), 0);
    assert_eq!(Stats::get(&tx.late_wakeups), 0);
}

#[test]
fn packets_can_leave_before_their_media_time() {
    // Sent 20 ms ahead, they arrive before their media time, so even a
    // receiver with no latency at all keeps every one.
    let (tx_ring, rx_ring, mut sender, mut receiver) = run(0, -20_000_000);
    let now = frame_of(sys::tai_ns(), 48_000);
    sender.stop();
    receiver.stop();
    let rx = &receiver.shared().stats;
    assert!(Stats::get(&rx.rx_packets) > 500);
    assert_eq!(Stats::get(&rx.late_packets), 0);
    assert_eq!(rx.take_max_age(), 0);
    for f in now - 7_200..now - 2_400 {
        assert_eq!(rx_ring.get(f, 0), tx_ring.get(f, 0), "frame {f}");
        assert_eq!(rx_ring.get(f, 3), tx_ring.get(f, 2));
    }
}

#[test]
fn virgils_rings_are_offset_from_the_stamps() {
    // As Virgil's rings (`docs/protocol-facts.md` section 5): ring frame f
    // is stamped f + 480 (10 ms) and sent at media time f; a frame stamped
    // w is received into ring frame w + 240.
    let (tx_ring, rx_ring, mut sender, mut receiver) =
        run_offset(60_000_000, -10_000_000, (480, 240));
    let now = frame_of(sys::tai_ns(), 48_000);
    sender.stop();
    receiver.stop();
    let rx = &receiver.shared().stats;
    assert!(Stats::get(&rx.rx_packets) > 500);
    assert_eq!(Stats::get(&rx.late_packets), 0);
    assert_eq!(Stats::get(&rx.gaps), 0);
    for f in now - 7_200..now - 2_400 {
        assert_eq!(rx_ring.get(f, 0), tx_ring.get(f - 720, 0), "frame {f}");
        assert_eq!(rx_ring.get(f, 3), tx_ring.get(f - 720, 2));
    }
}

#[test]
fn the_receive_ring_offset_can_move_while_running() {
    // As when Dante Controller changes a Virgil's latency: received frames
    // go 240 frames after their stamps, then 720, then 240 again.
    let (tx_ring, rx_ring, mut sender, mut receiver) = run_offset(60_000_000, 0, (0, 240));
    for offset in [720, 240] {
        receiver.set_rx_ring_offset(offset);
        assert_eq!(receiver.rx_ring_offset(), offset);
        std::thread::sleep(Duration::from_millis(300));
        let now = frame_of(sys::tai_ns(), 48_000);
        for f in now - 7_200..now - 2_400 {
            let sent = f - offset;
            assert_eq!(
                rx_ring.get(f, 0),
                tx_ring.get(sent, 0),
                "offset {offset}, frame {f}"
            );
            assert_eq!(rx_ring.get(f, 3), tx_ring.get(sent, 2));
        }
    }
    sender.stop();
    receiver.stop();
    let rx = &receiver.shared().stats;
    assert_eq!(Stats::get(&rx.late_packets), 0);
    assert_eq!(Stats::get(&rx.early_packets), 0);
    assert_eq!(Stats::get(&rx.gaps), 0);
}

#[test]
fn packets_from_too_far_ahead_are_dropped() {
    // Stamped 200 ms ahead, past half the receive ring (8192 frames, 171
    // ms): they would wrap round onto frames still to be played.
    let (_, rx_ring, mut sender, mut receiver) = run(60_000_000, -200_000_000);
    sender.stop();
    receiver.stop();
    let rx = &receiver.shared().stats;
    assert_eq!(Stats::get(&rx.rx_packets), 0);
    assert!(Stats::get(&rx.early_packets) > 500);
    assert_eq!(Stats::get(&rx.late_packets), 0);
    assert!((0..FRAMES as u64).all(|f| rx_ring.get(f, 0) == 0 && rx_ring.get(f, 3) == 0));
    // Still known, for keepalives.
    assert_ne!(receiver.shared().sources[0].load(Ordering::Relaxed), 0);
}

#[test]
fn frames_and_packing() {
    assert_eq!(frame_of(1_000_000_000, 48_000), 48_000);
    assert_eq!(frame_of(1_500_000_000, 48_000), 72_000);
    assert_eq!(frame_of(-5, 48_000), 0);
    // TAI in 2026, at 96 kHz, does not overflow.
    let t = 1_800_000_000 * NS + 999_999_999;
    assert_eq!(frame_of(t, 96_000), 1_800_000_000 * 96_000 + 95_999);
    let a = SocketAddrV4::new(Ipv4Addr::new(10, 77, 0, 2), 51_451);
    assert_eq!(unpack(pack(a)), Some(a));
    assert_eq!(unpack(0), None);
    let ring = Ring::new(3, 1000);
    assert_eq!(ring.frames(), 1024);
    ring.set(1024 + 5, 2, 7);
    assert_eq!(ring.get(5, 2), 7);
}

#[test]
fn frames_sent_ahead_may_go_out_later() {
    // On time: as late as the latency receivers add.
    assert_eq!(late_limit(4_000_000, 0, 48_000), 192);
    // Virgil's rings on Windows: 1 ms advertised, frames due 2.5 ms before
    // their media time.
    assert_eq!(late_limit(1_000_000, -2_500_000, 48_000), 168);
    // Sent after their media time: less room, never none.
    assert_eq!(late_limit(1_000_000, 3_000_000, 48_000), 1);
}

/// Publishes a clock reading `target` ns now.
fn step_to(clock: &crate::clock::MediaClock, target: i64) {
    let at = sys::mono_ns();
    clock.publish(dante_proto::ptp::Clock {
        at,
        shift: target - at,
        rate: 0.0,
    });
}

#[test]
fn audio_keeps_running_through_clock_steps() {
    // Virgil steps its clock by decades when it locks to a Dante leader
    // (the computer's time to the leader's time since power-on). A step
    // that lands while the audio thread works between two sleeps must not
    // put it to sleep for those decades: step back and forth until one
    // does, then the thread must still wake and send.
    let receiver = UdpSocket::bind("127.0.0.1:0").unwrap();
    let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
    let config = config(marked(2), Arc::new(Ring::new(2, FRAMES)), 0, (0, 0));
    let clock = config.clock.clone();
    let leader = 1_000 * NS; // the leader's time since power-on
    let computer = 1_800_000_000 * NS; // TAI in 2026
    step_to(&clock, computer);
    let audio = Audio::start(config, vec![socket], Vec::new()).unwrap();
    audio.set_plan(Plan {
        tx: vec![TxFlow {
            key: (1, 1),
            socket: 0,
            destination: v4(&receiver),
            slots: vec![1, 2],
            frames_per_packet: 32,
        }],
        tx_latency_ns: 4_000_000,
        ..Plan::default()
    });
    std::thread::sleep(Duration::from_millis(50));
    for i in 0..600u64 {
        step_to(&clock, if i % 2 == 0 { leader } else { computer });
        // 0 to 1.2 ms apart, so the steps land all through the tick.
        let until = sys::mono_ns() + (i * 7_919 % 1_200) as i64 * 1_000;
        while sys::mono_ns() < until {
            std::hint::spin_loop();
        }
    }
    step_to(&clock, leader);
    std::thread::sleep(Duration::from_millis(50));
    let woke = audio.shared().stats.wakeups.load(Ordering::Relaxed);
    std::thread::sleep(Duration::from_millis(100));
    let woke_later = audio.shared().stats.wakeups.load(Ordering::Relaxed);
    // A packet sent after the steps: on the leader's timeline, past where
    // every step left it (1000 s and at most 1.2 ms).
    let fresh = 1_000 * 48_000 + 4_800..2_000 * 48_000;
    let mut buf = [0u8; 1500];
    receiver
        .set_read_timeout(Some(Duration::from_millis(200)))
        .unwrap();
    let end = sys::mono_ns() + 2 * NS;
    let mut sending = false;
    while !sending && sys::mono_ns() < end {
        let Ok(n) = receiver.recv(&mut buf) else {
            break;
        };
        sending = media::parse(&buf[..n])
            .ok()
            .and_then(|(header, _)| header.frame(48_000))
            .is_some_and(|f| fresh.contains(&f));
    }
    if woke_later <= woke || !sending {
        // Dropping it would wait for a thread asleep for decades.
        std::mem::forget(audio);
        panic!("the audio thread stopped after the clock steps (wakeups {woke} then {woke_later}, sending {sending})");
    }
}

#[test]
fn sleeps_follow_the_clock() {
    let tick = 1_000_000;
    // On time: sleep until the deadline.
    assert_eq!(next_sleep(5_000_000, 4_600_000, tick), (5_000_000, 400_000));
    // Late: no sleep, same deadline (the loop skips the missed ticks).
    assert_eq!(next_sleep(5_000_000, 7_300_000, tick), (5_000_000, 0));
    // The clock stepped back by decades after the deadline was set: the
    // ticks start again from now, not 57 years from now.
    let leader = 1_000 * NS + 300_000;
    let computer = 1_800_000_000 * NS;
    assert_eq!(
        next_sleep(computer, leader, tick),
        (1_000 * NS + tick, 700_000)
    );
    // And forward: no burst of decades of ticks either.
    assert_eq!(
        next_sleep(1_000 * NS, computer + 250_000, tick),
        (computer + tick, 750_000)
    );
    // A deadline within a second ahead, but more than two ticks: capped.
    assert_eq!(next_sleep(500_000_000, 0, tick), (500_000_000, 2 * tick));
}

#[test]
fn ns_of_is_where_frame_of_begins() {
    for rate in [44_100, 48_000, 88_200, 96_000] {
        for frame in (0..200_000u64)
            .chain(u64::from(rate) * 1_000_000_000..u64::from(rate) * 1_000_000_000 + 2_000)
        {
            let ns = ns_of(frame, rate);
            assert_eq!(frame_of(ns, rate), frame, "{rate} {frame}");
            assert_eq!(frame_of(ns - 1, rate) + 1, frame.max(1), "{rate} {frame}");
        }
    }
    assert_eq!(ns_of(u64::MAX, 48_000), i64::MAX);
}

/// The receiving thread wakes when a datagram arrives, between its ticks,
/// where the system can tell it (Linux; Windows through RIO, above).
#[cfg(target_os = "linux")]
#[test]
fn the_receiver_wakes_for_datagrams() {
    let (_, _, mut sender, mut receiver) = run(60_000_000, 0);
    std::thread::sleep(Duration::from_millis(300));
    sender.stop();
    receiver.stop();
    let rx = &receiver.shared().stats;
    assert!(Stats::get(&rx.rx_packets) > 500);
    assert!(Stats::get(&rx.arrivals) > 100);
}
