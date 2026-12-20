"""Lists every Dante control message in packet recordings, by kind.

    python -I tools/capture-inventory.py FILE.pcapng [FILE ...] > inventory.txt

Needs tshark (Wireshark). For each protocol id and opcode (ARC, flow
control, monitoring) and each status operation (the 0xFFFF messages to
8700, 8702 and 8703) it prints how many were seen, in how many files, their
lengths, their results, and who sent them to whom. Requests and answers
are told apart by the result field (0 in a request). M10 step 1 used it to
find what Dante Controller asks Audinate devices and not ours
(`docs/progress.md`, M10). Layouts: `docs/protocol-facts.md` sections 3, 4
and 7.
"""

import collections
import os
import shutil
import subprocess
import sys

TSHARK = shutil.which("tshark") or r"C:\Program Files\Wireshark\tshark.exe"
# Protocol ids in the first word (docs/protocol-facts.md sections 3 and 4).
PROTOCOLS = {0x27FF, 0x2729, 0x2801, 0x2809, 0x280C, 0x280F, 0x1200, 0x1102}
STATUS = 0xFFFF
SKIP = "udp && !(udp.port==5353) && !(udp.port==319) && !(udp.port==320) && !(udp.port==4321)"


def messages(path):
    out = subprocess.run(
        [TSHARK, "-r", path, "-Y", SKIP, "-T", "fields", "-e", "ip.src", "-e", "udp.srcport",
         "-e", "ip.dst", "-e", "udp.dstport", "-e", "udp.payload"],
        capture_output=True, text=True, check=False).stdout
    for line in out.splitlines():
        fields = line.split("\t")
        if len(fields) < 5 or not fields[4]:
            continue
        yield fields[0], int(fields[1]), fields[2], int(fields[3]), bytes.fromhex(fields[4].replace(":", ""))


def kind(dport, b):
    """(key, result) for a Dante control message, or None."""
    if len(b) < 10:
        return None
    proto = int.from_bytes(b[0:2], "big")
    if proto == STATUS and len(b) >= 28:
        return f"ffff op {int.from_bytes(b[26:28], 'big'):#06x} to {dport}", None
    if proto in PROTOCOLS:
        op, result = int.from_bytes(b[6:8], "big"), int.from_bytes(b[8:10], "big")
        return f"{proto:#06x} op {op:#06x} {'answer' if result else 'request'}", result
    return None


def main(paths):
    seen = collections.defaultdict(lambda: {"n": 0, "files": set(), "lengths": collections.Counter(),
                                            "results": collections.Counter(), "pairs": collections.Counter()})
    for path in paths:
        for src, _sport, dst, dport, b in messages(path):
            k = kind(dport, b)
            if k is None:
                continue
            key, result = k
            s = seen[key]
            s["n"] += 1
            s["files"].add(os.path.basename(path))
            s["lengths"][len(b)] += 1
            if result is not None:
                s["results"][f"{result:#06x}"] += 1
            s["pairs"][f"{src}>{dst}"] += 1
    for key in sorted(seen):
        s = seen[key]
        lengths = [length for length, _ in s["lengths"].most_common(3)]
        results = [r for r, _ in s["results"].most_common(3)]
        pairs = " ".join(p for p, _ in s["pairs"].most_common(5))
        print(f"{key:32} n={s['n']:6} files={len(s['files']):3} lengths={lengths} results={results} {pairs}")


if __name__ == "__main__":
    if len(sys.argv) < 2:
        sys.exit(__doc__)
    main(sys.argv[1:])
