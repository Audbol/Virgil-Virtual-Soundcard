//! Sans-IO Dante protocol core.
//!
//! Pure functions over byte slices: parse and build discovery records, ARC
//! requests/responses, flow-control messages and media packets. No sockets,
//! clocks, threads or heap allocation on the audio path.
//!
//! Every protocol constant used here must be listed in `docs/protocol-facts.md`
//! with its source. See `PROVENANCE.md` before writing code.
#![cfg_attr(not(test), no_std)]
#![forbid(unsafe_code)]

#[cfg(test)]
mod tests {
    #[test]
    fn builds() {}
}
