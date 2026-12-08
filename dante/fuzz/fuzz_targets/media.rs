//! Media packets and sample conversion: never panic; decoding then encoding a
//! payload gives back the same bytes.
#![no_main]
use dante_proto::media::{self, Encoding};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let _ = media::is_keepalive(data);
    let Ok((header, payload)) = media::parse(data) else {
        return;
    };
    let mut head = [0u8; media::HEADER_LEN];
    header.write(&mut head).unwrap();
    assert_eq!(&head[..], &data[..media::HEADER_LEN]);
    for rate in [44_100, 48_000, 96_000] {
        if let Some(frame) = header.frame(rate) {
            assert_eq!(media::MediaHeader::from_frame(frame, rate), Some(header));
        }
    }
    for encoding in [Encoding::Pcm16, Encoding::Pcm24, Encoding::Pcm32] {
        for channels in [1, 2, 8, 64] {
            let _ = media::frames(payload, encoding, channels);
        }
        let mut samples = vec![0i32; payload.len() / encoding.bytes()];
        let n = media::decode_samples(encoding, payload, &mut samples);
        assert_eq!(n, samples.len());
        let mut wire = vec![0u8; n * encoding.bytes()];
        assert_eq!(media::encode_samples(encoding, &samples, &mut wire), n);
        assert_eq!(&wire[..], &payload[..wire.len()]);
    }
});
