//! PTPv1: the parser never panics and reads only what the message kind
//! holds; a follower and a leader fed any messages at any times never
//! panic, the follower's Delay_Req is always 124 bytes with our port
//! identity, and the leader's messages are always whole and ours.
#![no_main]
use dante_proto::ptp::{self, Body, Follower, Lead, PortId};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Ok(m) = ptp::parse(data) {
        let needed = match m.body {
            Body::Sync { .. } | Body::DelayReq { .. } => ptp::SYNC_LEN,
            Body::FollowUp { .. } => ptp::FOLLOW_UP_LEN,
            Body::DelayResp { .. } => ptp::DELAY_RESP_LEN,
        };
        assert!(data.len() >= needed);
    }
    // The rest: messages of up to 124 bytes, each after a 2-byte time step.
    let me = PortId {
        uuid: [2, 0, 0, 0, 0, 1],
        port: 1,
    };
    let mut f = Follower::new(me);
    let mut lead = Lead::new(me, 0);
    if data.first().is_some_and(|b| b & 1 == 1) {
        f.set_own(Some(lead.leader()));
    }
    let mut now: i64 = 0;
    let mut out = [0u8; 128];
    let mut rest = data;
    while rest.len() >= 3 {
        let step = i64::from(i16::from_be_bytes([rest[0], rest[1]]));
        now = now.wrapping_add(step * 1_000_000);
        let len = usize::from(rest[2]).min(rest.len() - 3);
        f.on_packet(now, &rest[3..3 + len]);
        lead.on_packet(now, &rest[3..3 + len]);
        if let Some(n) = lead.poll_sync(now, &mut out) {
            assert_eq!(n, ptp::SYNC_LEN);
            assert_eq!(lead.follow_up(now, &mut out), Some(ptp::FOLLOW_UP_LEN));
            assert_eq!(&out[22..28], &me.uuid);
        }
        while let Some(n) = lead.poll_delay_resp(&mut out) {
            assert_eq!(n, ptp::DELAY_RESP_LEN);
            assert_eq!(&out[22..28], &me.uuid);
        }
        if let Some(n) = f.poll_delay_req(now, &mut out) {
            assert_eq!(n, ptp::SYNC_LEN);
            assert_eq!(&out[22..28], &me.uuid);
        }
        if let Some(clock) = f.clock() {
            let _ = clock.ptp(now);
        }
        rest = &rest[3 + len..];
    }
});
