# Kickoff prompt for a new implementation session

Start a **new** Claude Code session with only the `Audbol/virgil-dante`
repository attached. Do not attach Virgil-Virtual-Soundcard. Paste the text
below as the first message. For later milestones, change only the milestone
number.

---

You are implementing virgil-dante, a clean-room, MIT/Apache-2.0 Dante-compatible
audio-over-IP library that will replace the Inferno-based Dante code in my
Virgil virtual soundcard.

First read `CLAUDE.md`, `PROVENANCE.md`, `docs/plan.md`, `docs/protocol-facts.md`
and `include/virgil_dante.h`. The provenance rules are absolute:

- never look at Inferno's source;
- never look at the `third_party/` or `bridge/` folders of the Virgil repository;
- every protocol fact you use must be written in `docs/protocol-facts.md` with its
  source first.

For protocol knowledge, clone https://github.com/chris-ritsen/network-audio-controller
(public domain) and read it. You don't need to build or run it.

Work on milestone **M0** and then **M1** from `docs/plan.md`. Commit and push to
`main` as you go. When a milestone's acceptance tests pass, update
`docs/progress.md` and tell me:

- what works;
- the numbers you measured;
- what you need from me (captures, hardware tests).

Don't start a milestone that needs hardware or captures I haven't given you; ask
instead.
