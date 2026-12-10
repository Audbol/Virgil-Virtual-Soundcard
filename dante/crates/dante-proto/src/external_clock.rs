//! Whether a clock another program steers has locked to its PTP leader,
//! judged only from what that program tells us: the leader it follows and
//! each estimate it publishes. Virgil keeps its own lock test to itself,
//! and a Dante device mutes until it has locked (`docs/protocol-facts.md`
//! section 6, "Muting until locked"), so a device on Virgil's clock uses
//! this to know when to pass audio.
//!
//! Virgil's first estimate against a new leader steps its clock (by decades
//! against an AVIO) when it is more than 1 ms off, and later estimates come
//! about once a second. So the clock counts as locked once, following a
//! leader, [`AGREEING`] estimates in a row have each moved it by less than
//! [`AGREE_NS`]: those come after the step. A new leader, losing the leader,
//! or a jump of [`TIMELINE_NS`] or more (a leader that restarted on another
//! timeline) starts over. A smaller step while locked is Virgil realigning
//! to the same leader, which Virgil counts as still locked; so does this.

use crate::ptp::Clock;

/// Estimates that move the clock by less than this agree: Virgil's step
/// threshold, 1 ms.
pub const AGREE_NS: u64 = 1_000_000;

/// A jump this large while locked is another timeline.
pub const TIMELINE_NS: u64 = 1_000_000_000;

/// Agreeing estimates in a row that make a lock.
pub const AGREEING: u8 = 2;

/// The lock of a clock someone else steers.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ExternalLock {
    leader: Option<[u8; 6]>,
    last: Option<Clock>,
    agreeing: u8,
    locked: bool,
}

impl ExternalLock {
    /// No leader and no estimate yet.
    pub const fn new() -> Self {
        ExternalLock {
            leader: None,
            last: None,
            agreeing: 0,
            locked: false,
        }
    }

    /// The leader the clock follows (its PTPv1 uuid), `None` without one.
    /// Another leader, or none, starts over.
    pub fn set_leader(&mut self, leader: Option<[u8; 6]>) {
        if leader != self.leader {
            self.leader = leader;
            self.agreeing = 0;
            self.locked = false;
        }
    }

    /// The leader [`ExternalLock::set_leader`] gave.
    pub fn leader(&self) -> Option<[u8; 6]> {
        self.leader
    }

    /// A new estimate of the clock, as it was published.
    pub fn estimate(&mut self, clock: Clock) {
        // How far it moves the clock, at the moment it refers to.
        let jump = self
            .last
            .map(|last| clock.ptp(clock.at).saturating_sub(last.ptp(clock.at)));
        self.last = Some(clock);
        if self.leader.is_none() {
            return;
        }
        match jump.map(i64::unsigned_abs) {
            Some(jump) if jump < AGREE_NS => {
                self.agreeing = self.agreeing.saturating_add(1);
                if self.agreeing >= AGREEING {
                    self.locked = true;
                }
            }
            Some(jump) if self.locked && jump < TIMELINE_NS => {}
            _ => {
                self.agreeing = 0;
                self.locked = false;
            }
        }
    }

    /// Whether the clock has locked to its leader.
    pub fn locked(&self) -> bool {
        self.locked
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const S: i64 = 1_000_000_000;
    const AVIO: [u8; 6] = [0x00, 0x1d, 0xc1, 0x61, 0xb6, 0xac];

    /// Virgil's estimate at monotonic `at` putting PTP time at `ptp`, 20 ppm
    /// fast.
    fn at(at: i64, ptp: i64) -> Clock {
        Clock {
            at,
            shift: ptp - at,
            rate: 20e-6,
        }
    }

    /// The PC's time (57 years) before the step, the AVIO's (43 h) after.
    const PC: i64 = 1_796_921_187 * S;
    const AVIO_TIME: i64 = 156_969 * S;

    #[test]
    fn locks_after_the_step_to_an_avio() {
        let mut lock = ExternalLock::new();
        lock.estimate(at(0, PC)); // at start, before any leader
        assert!(!lock.locked());
        lock.set_leader(Some(AVIO));
        lock.estimate(at(10 * S, AVIO_TIME)); // the step
        assert!(!lock.locked());
        lock.estimate(at(11 * S, AVIO_TIME + S + 20_000 + 30_000));
        assert!(!lock.locked(), "one agreeing estimate is not enough");
        lock.estimate(at(12 * S, AVIO_TIME + 2 * S + 40_000 + 10_000));
        assert!(lock.locked());
    }

    #[test]
    fn locks_without_a_step_on_the_same_timeline() {
        // Another Virgil leading on its PC's time: within 1 ms already.
        let mut lock = ExternalLock::new();
        lock.estimate(at(0, PC));
        lock.set_leader(Some(AVIO));
        lock.estimate(at(5 * S, PC + 5 * S + 300_000));
        assert!(!lock.locked());
        lock.estimate(at(6 * S, PC + 6 * S + 120_000));
        assert!(lock.locked());
    }

    #[test]
    fn estimates_without_a_leader_never_lock() {
        let mut lock = ExternalLock::new();
        for i in 0..10 {
            lock.estimate(at(i * S, PC + i * S));
        }
        assert!(!lock.locked());
        assert_eq!(lock.leader(), None);
    }

    #[test]
    fn a_new_or_lost_leader_starts_over() {
        let mut lock = ExternalLock::new();
        lock.set_leader(Some(AVIO));
        for i in 0..3 {
            lock.estimate(at(i * S, AVIO_TIME + i * S));
        }
        assert!(lock.locked());
        lock.set_leader(Some(AVIO)); // the same one again: no change
        assert!(lock.locked());
        let mut other = AVIO;
        other[5] ^= 1;
        lock.set_leader(Some(other));
        assert!(!lock.locked());
        for i in 3..6 {
            lock.estimate(at(i * S, AVIO_TIME + i * S));
        }
        assert!(lock.locked());
        lock.set_leader(None);
        assert!(!lock.locked());
        lock.estimate(at(6 * S, AVIO_TIME + 6 * S));
        assert!(!lock.locked());
    }

    #[test]
    fn a_small_step_keeps_the_lock_and_a_new_timeline_does_not() {
        let mut lock = ExternalLock::new();
        lock.set_leader(Some(AVIO));
        for i in 0..3 {
            lock.estimate(at(i * S, AVIO_TIME + i * S));
        }
        assert!(lock.locked());
        // Virgil realigning to the same leader by 8 ms.
        lock.estimate(at(3 * S, AVIO_TIME + 3 * S + 8_000_000));
        assert!(lock.locked());
        // The leader restarted: its time is back at 1000 s.
        lock.estimate(at(4 * S, 1000 * S));
        assert!(!lock.locked());
        lock.estimate(at(5 * S, 1001 * S));
        lock.estimate(at(6 * S, 1002 * S));
        assert!(lock.locked());
    }

    #[test]
    fn a_middling_step_before_the_lock_starts_over() {
        let mut lock = ExternalLock::new();
        lock.set_leader(Some(AVIO));
        lock.estimate(at(0, AVIO_TIME));
        lock.estimate(at(S, AVIO_TIME + S));
        lock.estimate(at(2 * S, AVIO_TIME + 2 * S + 5_000_000));
        assert!(!lock.locked());
        lock.estimate(at(3 * S, AVIO_TIME + 3 * S + 5_000_000));
        assert!(!lock.locked());
        lock.estimate(at(4 * S, AVIO_TIME + 4 * S + 5_000_000));
        assert!(lock.locked());
    }

    #[test]
    fn extreme_estimates_do_not_panic() {
        let mut lock = ExternalLock::new();
        lock.set_leader(Some(AVIO));
        for clock in [
            Clock {
                at: i64::MIN,
                shift: i64::MAX,
                rate: f64::NAN,
            },
            Clock {
                at: i64::MAX,
                shift: i64::MIN,
                rate: f64::INFINITY,
            },
            Clock {
                at: 0,
                shift: 0,
                rate: -1e300,
            },
        ] {
            lock.estimate(clock);
        }
        assert!(!lock.locked());
    }
}
