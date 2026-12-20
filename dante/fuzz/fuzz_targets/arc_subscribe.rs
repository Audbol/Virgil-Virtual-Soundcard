//! 0x3010 subscribe requests: never panic; a request that parses and fits the
//! encoder (two routes or fewer, channels from 1) re-encodes to the same routes.
#![no_main]
use dante_proto::arc::{encode_subscribe, Route, SubscribeRequest, SUBSCRIBE_CAPACITY};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let Ok(request) = SubscribeRequest::parse(data) else {
        return;
    };
    let routes: Vec<Route> = request.iter().collect();
    assert_eq!(routes.len(), request.len());
    if routes.is_empty()
        || routes.len() > usize::from(SUBSCRIBE_CAPACITY)
        || routes.iter().any(|r| r.rx_channel == 0)
    {
        return;
    }
    let mut buf = vec![0u8; usize::from(u16::MAX)];
    let n = encode_subscribe(
        &mut buf,
        request.header.protocol,
        request.header.sequence,
        &routes,
    )
    .unwrap();
    let again = SubscribeRequest::parse(&buf[..n]).unwrap();
    assert_eq!(again.header, request.header);
    assert!(again.iter().eq(routes.iter().copied()));
});
