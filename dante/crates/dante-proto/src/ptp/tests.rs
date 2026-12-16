use super::*;
use crate::testutil::{torture, udp_payloads, MEDIA_2CH};

/// From `captures/owner-shop/elite1-2026-12-09-ptp-10s.pcapng`: AVIO-DAI2
/// leading (a Sync and its Follow_Up), released Virgil on a Pi following
/// (a Delay_Req and the AVIO's Delay_Resp to it), and AVIO-DAO2 following.
const AVIO_SYNC: &str = "000100015f44464c5400000000000000000000000101001dc161b6ac000170fc0000000c00000000000275ed03245f5f000000000001001dc161b6ac000070fc0000009d44464c5400007060000100010000fffe00007060000000000000009d44464c540001001dc161b6ac00000000000000000000000000000000";
const AVIO_FOLLOW_UP: &str = "000100015f44464c5400000000000000000000000201001dc161b6ac000170fc0200000c00000000000070fc000275ed0325fd49";
const VIRGIL_DELAY_REQ: &str = "000100015f44464c5400000000000000000000000101dca63251d97d00014fcb01000000000000000000000000000000000000000001001dc161b6ac000070fc000000ff44464c5400007060000100010000007f0000706000000000000000ff44464c540001001dc161b6ac00000001000000000000000000000000";
const AVIO_DELAY_RESP: &str = "000100015f44464c5400000000000000000000000201001dc161b6ac0001b3e70300000c00000000000275ed11fe2fd30001dca63251d97d00014fcb";
const AVIO_DELAY_REQ: &str = "000100015f44464c5400000000000000000000000101001dc12fc3a00001063a0100000c00000000000275ee2b6faa88000000000001001dc161b6ac000071020000009d44464c5400007060000100010000fffe00007060000000010000009f44464c540001001dc161b6ac00000001000000000000000000000000";

const AVIO: [u8; 6] = [0x00, 0x1d, 0xc1, 0x61, 0xb6, 0xac];
const PI4: [u8; 6] = [0xdc, 0xa6, 0x32, 0x51, 0xd9, 0x7d];

fn hex(text: &str) -> Vec<u8> {
    (0..text.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&text[i..i + 2], 16).unwrap())
        .collect()
}

fn leader_of(sync: &[u8]) -> Leader {
    let m = parse(sync).unwrap();
    match m.body {
        Body::Sync {
            grandmaster,
            interval,
            ..
        } => Leader {
            source: m.header.source,
            grandmaster,
            interval,
        },
        other => panic!("not a Sync: {other:?}"),
    }
}

#[test]
fn parses_an_avio_leading() {
    let sync = parse(&hex(AVIO_SYNC)).unwrap();
    assert!(is_default_subdomain(&sync.header.subdomain));
    assert_eq!(
        sync.header.source,
        PortId {
            uuid: AVIO,
            port: 1
        }
    );
    assert_eq!(sync.header.sequence, 0x70fc);
    assert_eq!(sync.header.flags, 0x0c);
    let Body::Sync {
        origin,
        grandmaster,
        interval,
    } = sync.body
    else {
        panic!("{:?}", sync.body)
    };
    assert_eq!(origin, 161_261 * NS + 0x0324_5f5f);
    assert_eq!(interval, -2);
    assert_eq!(
        grandmaster,
        Grandmaster {
            technology: 1,
            uuid: AVIO,
            port: 0,
            sequence: 0x70fc,
            stratum: 157,
            identifier: *b"DFLT",
            variance: 28768,
            preferred: true,
            boundary: true,
        }
    );
    let follow_up = parse(&hex(AVIO_FOLLOW_UP)).unwrap();
    assert_eq!(
        follow_up.body,
        Body::FollowUp {
            associated: 0x70fc,
            precise: 161_261 * NS + 0x0325_fd49,
        }
    );
    // The precise time is about 49 us after the Sync's own.
    let resp = parse(&hex(AVIO_DELAY_RESP)).unwrap();
    assert_eq!(
        resp.body,
        Body::DelayResp {
            receipt: 161_261 * NS + 0x11fe_2fd3,
            requester: PortId { uuid: PI4, port: 1 },
            requester_sequence: 0x4fcb,
        }
    );
    let req = parse(&hex(AVIO_DELAY_REQ)).unwrap();
    assert_eq!(req.header.flags, 0x0c);
    assert_eq!(
        req.body,
        Body::DelayReq {
            origin: 161_262 * NS + 0x2b6f_aa88,
            parent: PortId {
                uuid: AVIO,
                port: 1
            },
        }
    );
}

#[test]
fn writes_the_delay_req_released_virgil_sends() {
    // On the shop network, to the AVIO.
    let leader = leader_of(&hex(AVIO_SYNC));
    let mut out = [0xAA; 200];
    let me = PortId { uuid: PI4, port: 1 };
    assert_eq!(write_delay_req(&mut out, me, 0x4fcb, &leader), Ok(124));
    assert_eq!(&out[..124], &hex(VIRGIL_DELAY_REQ)[..]);
    assert_eq!(out[124], 0xAA);
    // On the bench, to released Virgil 0.8.7.
    let event = udp_payloads(MEDIA_2CH, EVENT_PORT);
    let sync = event.iter().find(|p| p[32] == 0).unwrap();
    let req = event.iter().find(|p| p[32] == 1).unwrap();
    let me = parse(req).unwrap().header.source;
    let sequence = parse(req).unwrap().header.sequence;
    assert_eq!(
        write_delay_req(&mut out, me, sequence, &leader_of(sync)),
        Ok(124)
    );
    assert_eq!(&out[..124], *req);
    assert_eq!(
        write_delay_req(&mut [0; 123], me, 1, &leader_of(sync)),
        Err(Error::NoSpace)
    );
}

#[test]
fn parses_the_bench_capture() {
    let mut kinds = [0; 4];
    let mut last_sync = None;
    for port in [EVENT_PORT, GENERAL_PORT] {
        for packet in udp_payloads(MEDIA_2CH, port) {
            let m = parse(packet).unwrap();
            assert!(is_default_subdomain(&m.header.subdomain));
            match m.body {
                Body::Sync { origin, .. } => {
                    assert_eq!(origin, 0, "released Virgil leaves it to the Follow_Up");
                    assert_eq!(m.header.flags, ASSIST);
                    kinds[0] += 1;
                    last_sync = Some(m.header.sequence);
                }
                Body::DelayReq { .. } => kinds[1] += 1,
                Body::FollowUp { precise, .. } => {
                    // TAI on the bench: past 2026.
                    assert!(precise > 1_790_000_000 * NS);
                    kinds[2] += 1;
                }
                Body::DelayResp { .. } => kinds[3] += 1,
            }
        }
    }
    assert!(last_sync.is_some());
    assert_eq!(kinds, [39, 10, 39, 10]);
}

#[test]
fn refuses_what_is_not_ptpv1() {
    let sync = hex(AVIO_SYNC);
    assert_eq!(parse(&sync[..39]), Err(Error::Truncated));
    assert_eq!(parse(&sync[..123]), Err(Error::Truncated));
    assert_eq!(parse(&hex(AVIO_FOLLOW_UP)[..51]), Err(Error::Truncated));
    let mut v2 = sync.clone();
    v2[1] = 2;
    assert_eq!(parse(&v2), Err(Error::WrongKind));
    let mut management = sync.clone();
    management[32] = 4;
    assert_eq!(parse(&management), Err(Error::WrongKind));
    let mut other = [0u8; 16];
    other[..4].copy_from_slice(b"_ALT");
    assert!(!is_default_subdomain(&other));
    let mut padded = [0u8; 16];
    padded[..5].copy_from_slice(SUBDOMAIN);
    padded[10] = 1;
    assert!(!is_default_subdomain(&padded));
}

#[test]
fn survives_damaged_messages() {
    for text in [
        AVIO_SYNC,
        AVIO_FOLLOW_UP,
        VIRGIL_DELAY_REQ,
        AVIO_DELAY_RESP,
        AVIO_DELAY_REQ,
    ] {
        torture(&hex(text), |p| {
            let _ = parse(p);
            let mut f = Follower::new(PortId { uuid: PI4, port: 1 });
            f.on_packet(0, p);
            f.on_packet(i64::MAX, p);
            f.on_packet(i64::MIN, p);
        });
    }
}

/// A leader on a simulated network: its PTP clock runs `rate` faster than
/// the follower's monotonic clock and is `offset` ahead; messages take
/// `delay` each way plus whatever lag the test adds.
struct Sim {
    sync: Vec<u8>,
    follow_up: Vec<u8>,
    resp: Vec<u8>,
    rate: f64,
    offset: i64,
    delay: i64,
    sequence: u16,
    /// Simple xorshift for the receive lag.
    seed: u64,
}

impl Sim {
    fn new(rate: f64, offset: i64, delay: i64) -> Self {
        Sim {
            sync: hex(AVIO_SYNC),
            follow_up: hex(AVIO_FOLLOW_UP),
            resp: hex(AVIO_DELAY_RESP),
            rate,
            offset,
            delay,
            sequence: 0,
            seed: 0x9E37_79B9_7F4A_7C15,
        }
    }

    fn ptp(&self, mono: i64) -> i64 {
        mono + self.offset + (mono as f64 * self.rate) as i64
    }

    fn random(&mut self) -> u64 {
        self.seed ^= self.seed << 13;
        self.seed ^= self.seed >> 7;
        self.seed ^= self.seed << 17;
        self.seed
    }

    /// A receive lag: up to `jitter`, and one Sync in 50 some ms late.
    fn lag(&mut self, jitter: i64) -> i64 {
        let r = self.random();
        if jitter > 0 && r % 50 == 0 {
            2_000_000 + (r >> 8) as i64 % 5_000_000
        } else if jitter > 0 {
            (r >> 8) as i64 % jitter
        } else {
            0
        }
    }

    fn put_time(packet: &mut [u8], at: usize, ns: i64) {
        packet[at..at + 4].copy_from_slice(&((ns / NS) as u32).to_be_bytes());
        packet[at + 4..at + 8].copy_from_slice(&((ns % NS) as i32).to_be_bytes());
    }

    /// The Sync sent at monotonic `mono` and its Follow_Up.
    fn send_sync(&mut self, mono: i64) -> (Vec<u8>, Vec<u8>) {
        self.sequence = self.sequence.wrapping_add(1);
        let (mut sync, mut follow_up) = (self.sync.clone(), self.follow_up.clone());
        sync[30..32].copy_from_slice(&self.sequence.to_be_bytes());
        follow_up[30..32].copy_from_slice(&self.sequence.to_be_bytes());
        follow_up[42..44].copy_from_slice(&self.sequence.to_be_bytes());
        Self::put_time(&mut sync, 40, self.ptp(mono) - 49_000);
        Self::put_time(&mut follow_up, 44, self.ptp(mono));
        (sync, follow_up)
    }

    /// The Delay_Resp to `request`, which reached the leader at monotonic
    /// `mono`.
    fn answer(&self, request: &[u8], mono: i64) -> Vec<u8> {
        let mut resp = self.resp.clone();
        Self::put_time(&mut resp, 40, self.ptp(mono));
        resp[50..58].copy_from_slice(&request[22..30]);
        resp[58..60].copy_from_slice(&request[30..32]);
        resp
    }

    /// Runs the network from `from` to `to` (monotonic ns), Syncs every
    /// 250 ms, with receive lag up to `jitter`. Returns the worst error of
    /// the follower's clock after `settle`, ns.
    fn run(&mut self, f: &mut Follower, from: i64, to: i64, jitter: i64, settle: i64) -> i64 {
        let mut worst = 0;
        let mut out = [0u8; 128];
        let mut t = from;
        while t < to {
            let (sync, follow_up) = self.send_sync(t);
            let arrive = t + self.delay + self.lag(jitter);
            f.on_packet(arrive, &sync);
            f.on_packet(arrive + 100_000, &follow_up);
            let now = arrive + 150_000;
            if let Some(n) = f.poll_delay_req(now, &mut out) {
                assert_eq!(n, 124);
                let reached = now + self.lag(jitter) + self.delay;
                let resp = self.answer(&out[..n], reached);
                f.on_packet(reached + self.delay, &resp);
            }
            if t >= settle {
                let probe = t + 200_000;
                let error = f.clock().unwrap().ptp(probe) - self.ptp(probe);
                worst = worst.max(error.abs());
            }
            t += 250_000_000;
        }
        worst
    }
}

fn me() -> PortId {
    PortId {
        uuid: [2, 0, 0, 0, 0, 1],
        port: 1,
    }
}

#[test]
fn locks_to_a_leader() {
    // 20 ppm fast, 43 hours ahead, 30 us away, no lag.
    let mut sim = Sim::new(20e-6, 156_969 * NS, 30_000);
    let mut f = Follower::new(me());
    assert_eq!(f.state(), State::Listening);
    assert_eq!(f.clock(), None);
    let worst = sim.run(&mut f, 5 * NS, 11 * NS, 0, 10 * NS);
    assert_eq!(f.state(), State::Locked, "within 6 s");
    assert!(worst < 2_000, "error {worst} ns");
    assert_eq!(f.leader().unwrap().source.uuid, AVIO);
    let worst = sim.run(&mut f, 11 * NS, 60 * NS, 0, 11 * NS);
    assert!(worst < 2_000, "error {worst} ns");
    let s = f.stats();
    assert_eq!(s.steps, 0);
    assert!((29_000..=31_000).contains(&s.delay_ns), "{s:?}");
    assert!(s.delay_resps > 40, "{s:?}");
}

#[test]
fn rides_out_late_receive_times() {
    // Up to 100 us of lag on every message, and one in 50 2 to 7 ms late,
    // as on a busy Windows PC.
    let mut sim = Sim::new(-35e-6, 1_796_820_416 * NS, 40_000);
    let mut f = Follower::new(me());
    let worst = sim.run(&mut f, 0, 10 * NS, 100_000, 10 * NS);
    assert_eq!(f.state(), State::Locked);
    let worst = worst.max(sim.run(&mut f, 10 * NS, 120 * NS, 100_000, 10 * NS));
    assert!(worst < 50_000, "error {worst} ns");
    assert_eq!(f.stats().steps, 0, "{:?}", f.stats());
}

#[test]
fn follows_a_step_of_the_leader() {
    let mut sim = Sim::new(10e-6, 1000 * NS, 20_000);
    let mut f = Follower::new(me());
    sim.run(&mut f, 0, 20 * NS, 0, 20 * NS);
    sim.offset += 10_000_000;
    // Two seconds off the line are left out; the third is a step.
    sim.run(&mut f, 20 * NS, 23 * NS, 0, 30 * NS);
    assert_eq!(f.stats().steps, 0);
    let worst = sim.run(&mut f, 23 * NS, 40 * NS, 0, 30 * NS);
    assert_eq!(f.stats().steps, 1, "{:?}", f.stats());
    assert_eq!(f.state(), State::Locked);
    assert!(worst < 2_000, "error {worst} ns");
}

#[test]
fn takes_a_one_step_leader() {
    // No assist flag: the Sync carries the time itself.
    let mut f = Follower::new(me());
    let mut sync = hex(AVIO_SYNC);
    sync[34..36].copy_from_slice(&0u16.to_be_bytes());
    assert!(f.on_packet(1_000, &sync));
    let clock = f.clock().unwrap();
    assert_eq!(clock.ptp(1_000), 161_261 * NS + 0x0324_5f5f);
}

#[test]
fn pairs_a_follow_up_that_comes_first() {
    let mut f = Follower::new(me());
    let (sync, follow_up) = (hex(AVIO_SYNC), hex(AVIO_FOLLOW_UP));
    // Before any Sync, nobody leads: the Follow_Up is ignored.
    assert!(!f.on_packet(500, &follow_up));
    assert!(!f.on_packet(1_000, &sync));
    assert!(f.clock().is_none());
    assert!(f.on_packet(2_000, &follow_up));
    assert_eq!(f.clock().unwrap().ptp(1_000), 161_261 * NS + 0x0325_fd49);
    // Next one: Follow_Up first.
    let mut sync2 = sync.clone();
    let mut follow_up2 = follow_up.clone();
    sync2[30..32].copy_from_slice(&0x70fdu16.to_be_bytes());
    follow_up2[42..44].copy_from_slice(&0x70fdu16.to_be_bytes());
    follow_up2[44..52].copy_from_slice(&hex("000275ed1325fd49"));
    assert!(!f.on_packet(250_000_000, &follow_up2));
    assert!(f.on_packet(250_001_000, &sync2));
    assert_eq!(f.stats().syncs, 2);
}

#[test]
fn chooses_the_preferred_leader_and_forgets_a_silent_one() {
    let mut f = Follower::new(me());
    let avio = hex(AVIO_SYNC);
    // Released Virgil leading on the bench: stratum 254, not preferred.
    let bench = udp_payloads(MEDIA_2CH, EVENT_PORT);
    let virgil = bench.iter().find(|p| p[32] == 0).unwrap().to_vec();
    let mut virgil_one_step = virgil.clone();
    virgil_one_step[34..36].copy_from_slice(&0u16.to_be_bytes());
    virgil_one_step[40..44].copy_from_slice(&5u32.to_be_bytes());
    assert!(f.on_packet(0, &virgil_one_step));
    assert_ne!(f.leader().unwrap().source.uuid, AVIO);
    assert_eq!(f.stats().steps, 0);
    let mut one_step = avio.clone();
    one_step[34..36].copy_from_slice(&0u16.to_be_bytes());
    assert!(f.on_packet(100_000_000, &one_step));
    assert_eq!(f.leader().unwrap().source.uuid, AVIO);
    assert_eq!(f.stats().steps, 1);
    // The other one keeps sending: still the AVIO.
    assert!(!f.on_packet(200_000_000, &virgil_one_step));
    assert_eq!(f.leader().unwrap().source.uuid, AVIO);
    // The AVIO falls silent: after 3 s nobody leads, the clock stays.
    let mut out = [0u8; 128];
    assert!(f.poll_delay_req(3_200_000_000, &mut out).is_none());
    assert_eq!(f.leader(), None);
    assert_eq!(f.state(), State::Listening);
    assert!(f.clock().is_some());
}

#[test]
fn answers_only_to_its_own_delay_req() {
    let mut sim = Sim::new(0.0, 100 * NS, 50_000);
    let mut f = Follower::new(PortId { uuid: PI4, port: 1 });
    sim.run(&mut f, 0, 3 * NS, 0, 10 * NS);
    let mut out = [0u8; 128];
    let t = f.next_delay_req().unwrap();
    let n = f.poll_delay_req(t, &mut out).unwrap();
    // Our own Delay_Req looped back is not a message from anyone.
    assert!(!f.on_packet(t + 10, &out[..n]));
    // Another device's answer, or ours with the wrong sequence, is ignored.
    let mut other = sim.answer(&out[..n], t + 50_000);
    other[50] ^= 1;
    assert!(!f.on_packet(t + 100_000, &other));
    let mut stale = sim.answer(&out[..n], t + 50_000);
    stale[59] ^= 1;
    assert!(!f.on_packet(t + 100_000, &stale));
    let before = f.stats().delay_resps;
    assert!(f.on_packet(t + 100_000, &sim.answer(&out[..n], t + 50_000)));
    assert_eq!(f.stats().delay_resps, before + 1);
    // One answer per Delay_Req.
    assert!(!f.on_packet(t + 100_000, &sim.answer(&out[..n], t + 50_000)));
    // Not due again for a second.
    assert!(f.poll_delay_req(t + 500_000_000, &mut out).is_none());
    assert!(f.poll_delay_req(t + NS, &mut out).is_some());
}

/// Released Virgil 0.8.7's uuid when it led on the bench.
const BENCH_LEADER: [u8; 6] = [0x96, 0x85, 0xd2, 0x2d, 0x37, 0xe3];

#[test]
fn writes_what_released_virgil_leads_with() {
    let me = PortId {
        uuid: BENCH_LEADER,
        port: 1,
    };
    let mut out = [0u8; 128];
    let mut counts = [0; 3];
    for port in [EVENT_PORT, GENERAL_PORT] {
        for packet in udp_payloads(MEDIA_2CH, port) {
            let m = parse(packet).unwrap();
            if m.header.source != me {
                continue;
            }
            let n = match m.body {
                Body::Sync { .. } => {
                    counts[0] += 1;
                    write_sync(&mut out, &leader_of(packet)).unwrap()
                }
                Body::FollowUp {
                    associated,
                    precise,
                } => {
                    counts[1] += 1;
                    write_follow_up(&mut out, me, associated, precise).unwrap()
                }
                Body::DelayResp {
                    receipt,
                    requester,
                    requester_sequence,
                } => {
                    counts[2] += 1;
                    write_delay_resp(&mut out, me, receipt, requester, requester_sequence).unwrap()
                }
                Body::DelayReq { .. } => unreachable!("the leader asks nobody"),
            };
            assert_eq!(&out[..n], packet, "{:?}", m.body);
        }
    }
    assert_eq!(counts, [39, 39, 10]);
    // Our own leader fields are released Virgil's.
    let lead = Lead::new(me, 0);
    let sync = udp_payloads(MEDIA_2CH, EVENT_PORT)
        .into_iter()
        .find(|p| p[32] == 0)
        .unwrap();
    let mut theirs = leader_of(sync);
    theirs.grandmaster.sequence = 0;
    assert_eq!(lead.leader(), theirs);
    assert_eq!(write_sync(&mut [0; 123], &theirs), Err(Error::NoSpace));
}

#[test]
fn leads_four_times_a_second_and_answers_delay_req() {
    let me = me();
    let mut lead = Lead::new(me, 1_000);
    let mut out = [0u8; 128];
    assert_eq!(lead.next_timeout(), 1_000);
    assert!(lead.poll_sync(999, &mut out).is_none());
    // No Follow_Up before a Sync.
    assert!(lead.follow_up(5, &mut out).is_none());
    let n = lead.poll_sync(1_000, &mut out).unwrap();
    let sync = parse(&out[..n]).unwrap();
    assert_eq!((sync.header.source, sync.header.flags), (me, ASSIST));
    let n = lead.follow_up(7 * NS + 3, &mut out).unwrap();
    assert_eq!(
        parse(&out[..n]).unwrap().body,
        Body::FollowUp {
            associated: sync.header.sequence,
            precise: 7 * NS + 3
        }
    );
    assert!(lead.follow_up(8, &mut out).is_none(), "one per Sync");
    assert_eq!(lead.next_timeout(), 1_000 + NS / 4);
    assert!(lead.poll_sync(NS / 4, &mut out).is_none());
    assert!(lead.poll_sync(1_000 + NS / 4, &mut out).is_some());
    // After a long pause the next one is 250 ms after now.
    assert!(lead.poll_sync(10 * NS, &mut out).is_some());
    assert_eq!(lead.next_timeout(), 10 * NS + NS / 4);
    assert_eq!(lead.stats().syncs, 3);

    // A Delay_Req to us is answered with when it came; one to another
    // leader, or our own, is not.
    let mut f = Follower::new(PortId { uuid: PI4, port: 1 });
    let mut req = [0u8; 128];
    let n = write_delay_req(&mut req, PortId { uuid: PI4, port: 1 }, 9, &lead.leader()).unwrap();
    assert!(lead.on_packet(42 * NS, &req[..n]));
    assert_eq!(lead.next_timeout(), i64::MIN);
    let n2 = write_delay_req(
        &mut out,
        PortId { uuid: PI4, port: 1 },
        10,
        &leader_of(&hex(AVIO_SYNC)),
    )
    .unwrap();
    assert!(!lead.on_packet(43 * NS, &out[..n2]));
    let mine = write_delay_req(&mut out, me, 11, &lead.leader()).unwrap();
    assert!(!lead.on_packet(43 * NS, &out[..mine]));
    let n = lead.poll_delay_resp(&mut out).unwrap();
    assert_eq!(
        parse(&out[..n]).unwrap().body,
        Body::DelayResp {
            receipt: 42 * NS,
            requester: PortId { uuid: PI4, port: 1 },
            requester_sequence: 9
        }
    );
    assert!(lead.poll_delay_resp(&mut out).is_none());
    // Bounded.
    for i in 0..10 {
        let n =
            write_delay_req(&mut req, PortId { uuid: PI4, port: 1 }, i, &lead.leader()).unwrap();
        lead.on_packet(i64::from(i), &req[..n]);
    }
    let s = lead.stats();
    assert_eq!((s.delay_resps, s.dropped), (1, 2));
    assert_eq!(
        core::iter::from_fn(|| lead.poll_delay_resp(&mut out)).count(),
        8
    );
    // Nothing for a follower in our Delay_Resp to someone else.
    assert!(!f.on_packet(0, &out[..60]));
}

#[test]
fn a_follower_locks_to_our_leader() {
    // Our leader's PTP time runs 30 ppm fast against the follower's
    // monotonic clock and 5 s ahead; 40 us each way, receive lag up to
    // 20 us.
    let ptp = |mono: i64| mono + 5 * NS + (mono as f64 * 30e-6) as i64;
    let me = PortId {
        uuid: [2, 0, 0, 0, 0, 9],
        port: 1,
    };
    let mut lead = Lead::new(me, 0);
    let mut f = Follower::new(PortId { uuid: PI4, port: 1 });
    let mut out = [0u8; 128];
    let mut seed = 0x9E37_79B9_7F4A_7C15u64;
    let mut lag = move || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed >> 8) as i64 % 20_000
    };
    let mut worst = 0;
    let mut t = 0;
    while t < 30 * NS {
        let n = lead.poll_sync(t, &mut out).unwrap();
        let arrive = t + 40_000 + lag();
        f.on_packet(arrive, &out[..n]);
        let n = lead.follow_up(ptp(t), &mut out).unwrap();
        f.on_packet(arrive + 50_000, &out[..n]);
        let now = arrive + 100_000;
        if let Some(n) = f.poll_delay_req(now, &mut out) {
            let reached = now + 40_000 + lag();
            assert!(lead.on_packet(ptp(reached), &out[..n]));
            let n = lead.poll_delay_resp(&mut out).unwrap();
            f.on_packet(reached + 40_000 + lag(), &out[..n]);
        }
        if t > 12 * NS {
            let error = f.clock().unwrap().ptp(t) - ptp(t);
            worst = worst.max(error.abs());
        }
        t = lead.next_timeout();
    }
    assert_eq!(f.state(), State::Locked);
    assert_eq!(f.leader().unwrap().source, me);
    assert!(worst < 10_000, "error {worst} ns");
    assert!(
        (35_000..=45_000).contains(&f.stats().delay_ns),
        "{:?}",
        f.stats()
    );
}

#[test]
fn a_leader_follows_only_better_leaders() {
    // We lead as released Virgil does (stratum 254): an AVIO (157) is
    // better, a released Virgil with a higher uuid is not.
    let lead = Lead::new(me(), 0);
    let mut f = Follower::new(me());
    f.set_own(Some(lead.leader()));
    let bench = udp_payloads(MEDIA_2CH, EVENT_PORT);
    let mut virgil = bench.iter().find(|p| p[32] == 0).unwrap().to_vec();
    virgil[34..36].copy_from_slice(&0u16.to_be_bytes());
    virgil[40..44].copy_from_slice(&5u32.to_be_bytes());
    assert!(!f.on_packet(0, &virgil));
    assert_eq!(f.leader(), None);
    let mut avio = hex(AVIO_SYNC);
    avio[34..36].copy_from_slice(&0u16.to_be_bytes());
    assert!(f.on_packet(1_000, &avio));
    assert_eq!(f.leader().unwrap().source.uuid, AVIO);
    // Without our own fields any leader will do; with them set again while
    // following a worse one, it is dropped.
    let mut g = Follower::new(me());
    assert!(g.on_packet(0, &virgil));
    g.set_own(Some(lead.leader()));
    assert_eq!((g.leader(), g.state()), (None, State::Listening));
    // A released Virgil with a lower uuid than ours wins the tie.
    let mut low = virgil.clone();
    low[22..28].copy_from_slice(&[0, 0, 0, 0, 0, 1]);
    low[54..60].copy_from_slice(&[0, 0, 0, 0, 0, 1]);
    assert!(g.on_packet(2_000, &low));
    assert_eq!(g.leader().unwrap().source.uuid, [0, 0, 0, 0, 0, 1]);
}

#[test]
fn a_preferred_leader_wins_before_stratum() {
    // Dante Controller's Preferred Leader ticked on us: our Syncs say
    // grandmasterPreferred, which wins before stratum
    // (`docs/protocol-facts.md` section 6, "Choosing a leader").
    let mut lead = Lead::new(me(), 0);
    assert!(!lead.preferred());
    lead.set_preferred(true);
    assert!(lead.preferred());
    let mut out = [0u8; 256];
    let n = lead.poll_sync(0, &mut out).unwrap();
    assert_eq!(out[77], 1);
    assert!(leader_of(&out[..n]).grandmaster.preferred);
    let mut f = Follower::new(me());
    f.set_own(Some(lead.leader()));
    // The AVIO leading at the shop, one-step, then not preferred: worse than
    // us although its stratum (157) is better.
    let mut preferred_avio = hex(AVIO_SYNC);
    preferred_avio[34..36].copy_from_slice(&0u16.to_be_bytes());
    let mut avio = preferred_avio.clone();
    avio[77] = 0;
    assert!(!f.on_packet(0, &avio));
    assert_eq!(f.leader(), None);
    // Preferred as well, its stratum decides.
    assert!(f.on_packet(1_000, &preferred_avio));
    assert_eq!(f.leader().unwrap().source.uuid, AVIO);
    // Unticked, we follow the AVIO that is not preferred too.
    lead.set_preferred(false);
    let mut g = Follower::new(me());
    g.set_own(Some(lead.leader()));
    assert!(g.on_packet(0, &avio));
    assert_eq!(g.leader().unwrap().source.uuid, AVIO);
}
