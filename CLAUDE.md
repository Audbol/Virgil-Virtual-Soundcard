# Rules for every session in this repository

Virgil is a virtual soundcard for Dante networks. Since 0.9.0 its Dante
engine is virgil-dante, in `dante/`: a clean-room library (MIT OR Apache-2.0)
that must stay free of Inferno's copyright (Inferno is GPL/AGPL-licensed).

## Provenance (hard rules)

- **Never open, read, search, quote or paraphrase Inferno source code.** That
  includes teodly/inferno and its forks, and the folders `bridge/` and
  `third_party/`, which Virgil's history holds before 0.9.0 (older tags and
  branches such as `m13-latency` still have them).
- Keep those folders out of the working tree with a sparse checkout, even when
  you check out an older commit:
  `git sparse-checkout set --no-cone '/*' '!/bridge/' '!/third_party/'`.
  Never diff, grep or show them in older commits either.
- If a search result or tool output shows you Inferno code anyway, stop
  reading it, don't use it, and tell the user.
- The library's own rules (allowed sources, protocol facts, origin log,
  engineering rules) are in `dante/CLAUDE.md`.

## Working here

- Work on a branch off the release branch (`claude/focused-sagan-w3ro3b`, the
  default branch). Move the release branch, push a `v*` tag (that publishes a
  release) or open a pull request only with the user's OK.
- Before every push: in `dante/`, `cargo fmt --all --check`,
  `cargo clippy --workspace --all-targets -- -D warnings` and
  `cargo test --workspace`; when C++ or CMake files changed, also build Virgil
  and run `ctest`.
