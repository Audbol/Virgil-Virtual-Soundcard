# Provenance

This library must stay free of the Inferno project's copyright (Inferno is
GPL/AGPL-licensed). Interoperability facts such as port numbers, field offsets
and opcode values are not copyrightable. Code, structure and comments are. We
keep a clean record anyway, so that nobody has to take our word for it.

## Allowed sources

1. **netaudio** (chris-ritsen/network-audio-controller), released under the
   Unlicense (public domain). Its code may be read and reused. When you copy
   code from it, note that in the origin log.
2. **Packet captures** of real Dante devices (Dante Controller, RedNet, AVIO,
   Tio, Dante Virtual Soundcard). Store them under `captures/`, or reference
   them by name if they are too large or private.
3. **Logs** from Virgil running against real devices (virgil.log, diagnostic
   reports).
4. **Virgil's own C++ code** (`src/`, `include/`, `tools/` in
   Virgil-Virtual-Soundcard). Audbol wrote it and it is not Inferno-derived.
   This does **not** include anything under `third_party/inferno/`, including
   the Rust bridge that links to it.
5. Public standards: IEEE 1588 (PTP), RFC 6762/6763 (mDNS/DNS-SD), and
   AES67 where it applies.

## Forbidden sources

* Anything in `third_party/inferno/` of the Virgil repo, or the upstream Inferno
  repositories (teodly/inferno and forks). Do not open them while working here.
* Decompiled or disassembled Audinate software.

## Who writes the code

Code here should be written by people or sessions that have **not** studied
Inferno's source. The person who set up this repository (including the AI
session that maintained Virgil's Inferno fork) wrote only this skeleton,
`docs/protocol-facts.md` (facts only, each with a non-Inferno source) and
`tools/measure-pi.sh`. Implementation starts in fresh sessions.

## Origin log

One line per file: path, author, sources used.

| File | Author | Sources |
|---|---|---|
| LICENSE-MIT, LICENSE-APACHE | standard texts | opensource.org, apache.org |
| README.md, PROVENANCE.md | setup | none |
| docs/protocol-facts.md | setup | netaudio, Virgil logs, RedNet/Tio captures |
| tools/measure-pi.sh | setup | none (Linux /proc and standard tools) |
| Cargo.toml, crates/*/Cargo.toml, crates/*/src/lib.rs | setup | none (empty stubs) |
