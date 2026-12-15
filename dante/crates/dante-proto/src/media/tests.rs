use super::*;
use crate::testutil::torture;

#[test]
fn keepalive() {
    assert!(is_keepalive(b"KEEPALIVE\0"));
    assert!(is_keepalive(b""));
    // Dante Virtual Soundcard's, without the NUL.
    assert!(is_keepalive(b"KEEPALIVE"));
    assert!(!is_keepalive(b"KEEPALIV"));
    assert!(!is_keepalive(b"KEEPALIVE\0\0"));
}

#[test]
fn header_round_trip() {
    let header = MediaHeader::from_frame(48_000 * 1_000 + 47_999, 48_000).unwrap();
    assert_eq!(
        header,
        MediaHeader {
            seconds: 1_000,
            sample: 47_999
        }
    );
    assert_eq!(header.frame(48_000), Some(48_000 * 1_000 + 47_999));
    assert_eq!(header.frame(44_100), None);
    assert_eq!(MediaHeader::from_frame(1, 0), None);
    assert_eq!(MediaHeader::from_frame(u64::MAX, 48_000), None);

    let mut packet = [0u8; HEADER_LEN + 6];
    assert_eq!(header.write(&mut packet), Ok(HEADER_LEN));
    assert_eq!(
        &packet[..HEADER_LEN],
        &[2, 0x00, 0x00, 0x03, 0xE8, 0x00, 0x00, 0xBB, 0x7F]
    );
    let (parsed, payload) = parse(&packet).unwrap();
    assert_eq!(parsed, header);
    assert_eq!(payload.len(), 6);
    assert_eq!(frames(payload, Encoding::Pcm24, 2), Ok(1));
    assert_eq!(frames(payload, Encoding::Pcm16, 3), Ok(1));
    assert_eq!(frames(payload, Encoding::Pcm16, 2), Err(Error::BadLength));
    assert_eq!(frames(payload, Encoding::Pcm32, 1), Err(Error::BadLength));
    assert_eq!(frames(payload, Encoding::Pcm24, 0), Err(Error::BadLength));
    torture(&packet, |p| {
        let _ = parse(p);
    });
}

#[test]
fn parse_errors() {
    assert_eq!(parse(&[2; 8]), Err(Error::Truncated));
    assert_eq!(parse(&[2; HEADER_LEN]), Err(Error::BadLength));
    assert_eq!(parse(&[3; 12]), Err(Error::WrongKind));
    assert_eq!(parse(KEEPALIVE), Err(Error::WrongKind));
    let big = vec![2u8; MAX_DATAGRAM + 1];
    assert_eq!(parse(&big), Err(Error::BadLength));
    assert!(parse(&big[..MAX_DATAGRAM]).is_ok());
    assert_eq!(
        MediaHeader {
            seconds: 0,
            sample: 0
        }
        .write(&mut [0; 8]),
        Err(Error::NoSpace)
    );
}

#[test]
fn pcm24_matches_netaudio() {
    // netaudio holds 24-bit samples right-justified; ours are the same value
    // shifted left by 8. The wire bytes must agree.
    for v in [0, 1, -1, 0x12_3456, -0x12_3456, 8_388_607, -8_388_608] {
        let mut wire = [0u8; 3];
        assert_eq!(encode24(&[v << 8], &mut wire), 1);
        assert_eq!(wire, v.to_be_bytes()[1..4]);
        let mut back = [0i32; 1];
        assert_eq!(decode24(&wire, &mut back), 1);
        assert_eq!(back[0], v << 8);
    }
    // Low 8 bits are dropped, not rounded.
    let mut wire = [0u8; 3];
    encode24(&[0x1234_56FF], &mut wire);
    assert_eq!(wire, [0x12, 0x34, 0x56]);
}

#[test]
fn conversions_round_trip() {
    let samples: Vec<i32> = (0..1000)
        .map(|i: i32| i.wrapping_mul(0x0123_4567).wrapping_add(i << 20))
        .collect();
    for encoding in [Encoding::Pcm16, Encoding::Pcm24, Encoding::Pcm32] {
        let bytes = encoding.bytes();
        let mask = !0i32 << (32 - 8 * bytes as u32);
        let mut wire = vec![0u8; samples.len() * bytes];
        assert_eq!(encode_samples(encoding, &samples, &mut wire), samples.len());
        let mut back = vec![0i32; samples.len()];
        assert_eq!(decode_samples(encoding, &wire, &mut back), samples.len());
        for (a, b) in samples.iter().zip(&back) {
            assert_eq!(a & mask, *b);
        }
        assert_eq!(Encoding::from_bits(encoding.bits()), Some(encoding));
    }
    assert_eq!(Encoding::from_bits(20), None);
}

#[test]
fn conversions_stop_at_the_shorter_slice() {
    let mut wire = [0u8; 7];
    assert_eq!(encode24(&[1 << 8, 2 << 8, 3 << 8], &mut wire), 2);
    assert_eq!(&wire, &[0, 0, 1, 0, 0, 2, 0]);
    let mut out = [0i32; 1];
    assert_eq!(decode24(&wire, &mut out), 1);
    assert_eq!(decode16(&wire[..1], &mut out), 0);
    assert_eq!(encode32(&[], &mut wire), 0);
    assert_eq!(decode32(&wire, &mut out), 1);
}
