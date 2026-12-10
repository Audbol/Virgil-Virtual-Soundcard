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
    let tx_ring = marked(4);
    let quiet = Arc::new(Ring::new(4, FRAMES));
    let rx_ring = Arc::new(Ring::new(4, FRAMES));
    let sockets: Vec<UdpSocket> = (0..2)
        .map(|_| UdpSocket::bind("127.0.0.1:0").unwrap())
        .collect();
    let destinations: Vec<SocketAddrV4> = sockets.iter().map(v4).collect();
    let tx_sockets: Vec<UdpSocket> = (0..2)
        .map(|_| UdpSocket::bind("127.0.0.1:0").unwrap())
        .collect();
    let sources: Vec<SocketAddrV4> = tx_sockets.iter().map(v4).collect();
    let sender = Audio::start(
        config(
            tx_ring.clone(),
            quiet.clone(),
            send_delay_ns,
            (offsets.0, 0),
        ),
        tx_sockets,
        Vec::new(),
    )
    .unwrap();
    let receiver = Audio::start(
        config(quiet, rx_ring.clone(), 0, (0, offsets.1)),
        Vec::new(),
        sockets,
    )
    .unwrap();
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
        tx_latency_ns: 20_000_000,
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

#[test]
fn late_packets_are_dropped() {
    let (_, rx_ring, mut sender, mut receiver) = run(0, 0);
    let now = frame_of(sys::tai_ns(), 48_000);
    sender.stop();
    receiver.stop();
    let rx = &receiver.shared().stats;
    assert_eq!(Stats::get(&rx.rx_packets), 0);
    assert!(Stats::get(&rx.late_packets) > 500);
    assert!((now - 7_200..now).all(|f| rx_ring.get(f, 0) == 0));
    // Still known, for keepalives.
    assert_ne!(receiver.shared().sources[1].load(Ordering::Relaxed), 0);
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
