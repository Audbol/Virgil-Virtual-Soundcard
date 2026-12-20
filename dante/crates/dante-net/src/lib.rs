//! Network side of virgil-dante: sockets, batched send/receive
//! (sendmmsg/recvmmsg on Linux), the real-time audio thread and PTP clock glue.
//!
//! Protocol logic belongs in `dante-proto`; this crate only moves bytes.

pub use dante_proto;

pub mod audio;
pub mod clock;
pub mod device;
pub mod mdns;
#[cfg(windows)]
pub mod rio;
pub mod sys;
