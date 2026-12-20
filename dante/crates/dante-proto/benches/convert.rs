//! Sample conversion throughput (M1 acceptance: at least 1 GB/s).
//!
//! Throughput is counted in wire bytes (the packed big-endian side), the
//! smaller of the two sides, so the figure is conservative. The i32 side
//! moves 4/3 as many bytes for 24-bit.
//!
//! Run with `cargo bench -p dante-proto --bench convert`.

use criterion::{black_box, criterion_group, criterion_main, BenchmarkId, Criterion, Throughput};
use dante_proto::media::{decode_samples, encode_samples, Encoding};

/// 64 channels: one Dante packet of 48 frames, and a larger block that
/// shows the steady-state rate.
const SIZES: [(&str, usize); 2] = [("64ch_x_48", 64 * 48), ("64ch_x_1024", 64 * 1024)];

fn samples(n: usize) -> Vec<i32> {
    (0..n as i32)
        .map(|i| i.wrapping_mul(0x0123_4567).wrapping_add(i << 13))
        .collect()
}

fn bench(c: &mut Criterion) {
    for encoding in [Encoding::Pcm24, Encoding::Pcm16, Encoding::Pcm32] {
        let name = format!("pcm{}", encoding.bits());
        let mut group = c.benchmark_group(format!("encode_{name}"));
        for (label, n) in SIZES {
            let src = samples(n);
            let mut dst = vec![0u8; n * encoding.bytes()];
            group.throughput(Throughput::Bytes(dst.len() as u64));
            group.bench_function(BenchmarkId::from_parameter(label), |b| {
                b.iter(|| encode_samples(encoding, black_box(&src), black_box(&mut dst)))
            });
        }
        group.finish();

        let mut group = c.benchmark_group(format!("decode_{name}"));
        for (label, n) in SIZES {
            let mut src = vec![0u8; n * encoding.bytes()];
            encode_samples(encoding, &samples(n), &mut src);
            let mut dst = vec![0i32; n];
            group.throughput(Throughput::Bytes(src.len() as u64));
            group.bench_function(BenchmarkId::from_parameter(label), |b| {
                b.iter(|| decode_samples(encoding, black_box(&src), black_box(&mut dst)))
            });
        }
        group.finish();
    }
}

criterion_group!(benches, bench);
criterion_main!(benches);
