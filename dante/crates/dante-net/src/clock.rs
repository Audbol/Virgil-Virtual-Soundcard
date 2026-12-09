//! The media clock the audio thread reads: PTP time as the last estimate
//! put it (`ptp = t + shift + (t - at) * rate` on [`sys::mono_ns`], the
//! model `vg_dante_set_clock` publishes), or [`sys::tai_ns`] until there is
//! one. Reading never locks: a sequence counter guards the three values.

use std::sync::atomic::{fence, AtomicBool, AtomicI64, AtomicU64, Ordering};

use dante_proto::ptp::Clock;

use crate::sys;

/// PTP time for the audio thread. One writer at a time: our PTP follower,
/// or the caller through [`MediaClock::publish`].
#[derive(Debug, Default)]
pub struct MediaClock {
    sequence: AtomicU64,
    at: AtomicI64,
    shift: AtomicI64,
    rate: AtomicU64,
    set: AtomicBool,
}

impl MediaClock {
    /// A clock that reads TAI until an estimate is published.
    pub fn new() -> Self {
        Self::default()
    }

    /// Publishes an estimate; every later read uses it.
    pub fn publish(&self, clock: Clock) {
        let s = self.sequence.load(Ordering::Relaxed);
        self.sequence.store(s.wrapping_add(1), Ordering::Relaxed);
        fence(Ordering::Release);
        self.at.store(clock.at, Ordering::Relaxed);
        self.shift.store(clock.shift, Ordering::Relaxed);
        self.rate.store(clock.rate.to_bits(), Ordering::Relaxed);
        self.set.store(true, Ordering::Relaxed);
        self.sequence.store(s.wrapping_add(2), Ordering::Release);
    }

    /// The estimate in use, if one was published.
    pub fn get(&self) -> Option<Clock> {
        loop {
            let before = self.sequence.load(Ordering::Acquire);
            if before % 2 == 1 {
                std::hint::spin_loop();
                continue;
            }
            let clock = Clock {
                at: self.at.load(Ordering::Relaxed),
                shift: self.shift.load(Ordering::Relaxed),
                rate: f64::from_bits(self.rate.load(Ordering::Relaxed)),
            };
            let set = self.set.load(Ordering::Relaxed);
            fence(Ordering::Acquire);
            if self.sequence.load(Ordering::Relaxed) == before {
                return set.then_some(clock);
            }
        }
    }

    /// Media time now, ns.
    pub fn now(&self) -> i64 {
        match self.get() {
            Some(clock) => clock.ptp(sys::mono_ns()),
            None => sys::tai_ns(),
        }
    }

    /// Whether the time comes from a PTP estimate rather than TAI.
    pub fn is_ptp(&self) -> bool {
        self.get().is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[test]
    fn reads_tai_until_published() {
        let clock = MediaClock::new();
        assert!(!clock.is_ptp());
        assert!((clock.now() - sys::tai_ns()).abs() < 1_000_000_000);
        let estimate = Clock {
            at: sys::mono_ns(),
            shift: 156_969_000_000_000 - sys::mono_ns(),
            rate: 10e-6,
        };
        clock.publish(estimate);
        assert_eq!(clock.get(), Some(estimate));
        let now = clock.now();
        assert!((now - 156_969_000_000_000).abs() < 1_000_000_000, "{now}");
    }

    #[test]
    fn a_reader_never_sees_half_an_estimate() {
        let clock = Arc::new(MediaClock::new());
        let writer = {
            let clock = clock.clone();
            std::thread::spawn(move || {
                for i in 0..200_000i64 {
                    clock.publish(Clock {
                        at: i,
                        shift: -i,
                        rate: i as f64,
                    });
                }
            })
        };
        let mut seen = 0;
        while !writer.is_finished() || seen == 0 {
            if let Some(c) = clock.get() {
                assert_eq!(c.shift, -c.at);
                assert_eq!(c.rate, c.at as f64);
                seen += 1;
            }
        }
        writer.join().unwrap();
    }
}
