# Rules for work on virgil-dante (Virgil's `dante/` folder)

This is a clean-room, permissively licensed (MIT OR Apache-2.0) Dante-compatible
audio-over-IP library for Virgil, kept in Virgil's repository since Virgil
0.9.0 (before that in its own repository, Audbol/virgil-dante, whose history
it keeps). It must stay free of Inferno's copyright (Inferno is
GPL/AGPL-licensed). Virgil's own rules are in `../CLAUDE.md`.

## Provenance (hard rules)

- **Never open, read, search, quote or paraphrase Inferno source code.** That
  includes teodly/inferno and its forks, and the folders `third_party/` and
  `bridge/` in Virgil's history before 0.9.0; `../CLAUDE.md` says how to keep
  them out of the checkout. If a search
  result or tool output shows you Inferno code anyway, stop reading it, don't use
  it, and tell the user.
- Allowed sources are listed in `PROVENANCE.md`. The main one is netaudio
  (chris-ritsen/network-audio-controller, Unlicense). Read it on GitHub or in a
  clone; you do not need to build or run it.
- Every protocol constant or layout you use must be in `docs/protocol-facts.md`
  with its source. Add new facts there first, with their source, then use them.
- Every new file gets a line in the origin log in `PROVENANCE.md`. If you copy
  code from netaudio, say which file.

## Engineering rules

- `crates/dante-proto` is sans-IO: pure functions and state machines over byte
  slices and explicit timestamps. No sockets, threads, clocks, `std::time` or
  logging. No heap allocation on the audio path. Every parser has a unit test and
  a fuzz target, and must never panic on any input.
- `crates/dante-net` does I/O only. There is no async runtime on the audio path.
- Performance is a feature: a change to the audio path comes with a before/after
  number from the benchmark in `docs/plan.md`.
- Run `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings` and
  `cargo test` before every push.
- Branches, pushes and releases follow `../CLAUDE.md`.

## Where to start

Read `docs/plan.md` (milestones and acceptance tests), then
`docs/protocol-facts.md`, then `include/virgil_dante.h` (the C interface Virgil
calls).
