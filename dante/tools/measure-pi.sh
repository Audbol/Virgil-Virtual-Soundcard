#!/usr/bin/env bash
# measure-pi.sh: measure how much a running Dante endpoint costs on this machine.
#
# It is written for a Raspberry Pi 4 but works on any Linux. Start the endpoint
# (Virgil today, virgil-dante later), set up the routing you want to measure
# (for example 64 channels in, 64 out), then run:
#
#   sudo ./measure-pi.sh [process-name] [seconds] [label]
#   sudo ./measure-pi.sh virgild 60 virgil-0.8.8-64ch
#
# On the netns bench, run it inside the endpoint's namespace so the UDP
# counters are that namespace's, and name the process and interface:
#
#   sudo PID=<pid> IFACE=eth0 ip netns exec vd-b ./measure-pi.sh virgild 60 b-64ch
#
# It writes measure-<label>/ with a summary.txt. Run it once per channel count
# and send the folders back. Nothing is changed on the system; sudo is only
# needed to read the other process's stats and, if installed, run cyclictest.
set -euo pipefail

NAME=${1:-virgild}
SECS=${2:-60}
LABEL=${3:-$NAME-$(date +%Y%m%d-%H%M%S)}
OUT="measure-$LABEL"
mkdir -p "$OUT"

# PID=<pid> picks one of several processes with the same name (the netns bench).
PID=${PID:-$(pgrep -o -x "$NAME" || true)}
if [ -z "$PID" ]; then
  echo "No process called '$NAME' is running. Start it first (or pass its name)." >&2
  exit 1
fi
# IFACE=<name> picks the interface when there is no default route (a namespace).
IFACE=${IFACE:-$(ip route show default | awk '{print $5; exit}')}
HZ=$(getconf CLK_TCK)
NCPU=$(nproc)

# ---- system description -------------------------------------------------------
# Best effort: a missing tool or file only leaves its line out.
(
  set +e
  echo "label:    $LABEL"
  echo "date:     $(date -Is)"
  echo "process:  $NAME (pid $PID)"
  echo "kernel:   $(uname -a)"
  [ -r /proc/device-tree/model ] && echo "model:    $(tr -d '\0' </proc/device-tree/model)"
  echo "cpus:     $NCPU"
  for g in /sys/devices/system/cpu/cpu*/cpufreq/scaling_governor; do
    [ -r "$g" ] && echo "governor: $(basename "$(dirname "$(dirname "$g")")") $(cat "$g")"
  done
  command -v vcgencmd >/dev/null && echo "throttled: $(vcgencmd get_throttled)"
  echo "preempt:  $(uname -v | grep -o 'PREEMPT[_A-Z]*' || echo none)"
  ip -br addr
  echo "interface: $IFACE"
  command -v ethtool >/dev/null && { ethtool "$IFACE" 2>/dev/null | grep -E 'Speed|Duplex'; ethtool --show-eee "$IFACE" 2>/dev/null | head -3; }
  echo "threads of $NAME:"
  ps -L -o tid,cls,rtprio,ni,psr,comm -p "$PID"
) > "$OUT/system.txt" 2>&1

# ---- snapshots -----------------------------------------------------------------
snap() { # $1 = tag
  cat /proc/stat > "$OUT/stat.$1"
  cat /proc/softirqs > "$OUT/softirqs.$1"
  cat /proc/interrupts > "$OUT/interrupts.$1"
  cat /proc/net/snmp > "$OUT/snmp.$1"
  cat "/proc/$PID/stat" > "$OUT/pstat.$1"
  cat "/proc/$PID/status" > "$OUT/pstatus.$1"
  # Thread names may hold spaces: write them with '_', and read utime and
  # stime after the ")" that ends the name in the stat line.
  for t in /proc/$PID/task/*; do
    echo "$(basename "$t") $(tr ' ' '_' <"$t/comm") $(sed 's/.*) //' "$t/stat" | awk '{print $12, $13}') $(grep -E '^(voluntary|nonvoluntary)_ctxt' "$t/status" | awk '{print $2}' | tr '\n' ' ')"
  done > "$OUT/threads.$1"
  # Run time per thread in ns (schedstat), where the kernel has it: a check on
  # utime + stime above. /proc/stat's per-CPU times, behind "system busy", are
  # sampled at the timer tick and can miss short periodic work.
  for t in /proc/$PID/task/*; do
    [ -r "$t/schedstat" ] && echo "$(basename "$t") $(cut -d' ' -f1 "$t/schedstat")"
  done > "$OUT/schedstat.$1" 2>/dev/null || true
  if [ -n "$IFACE" ]; then
    ip -s link show "$IFACE" > "$OUT/link.$1"
  fi
}

echo "Measuring '$NAME' (pid $PID) for ${SECS}s ..."
snap start
T0=$(date +%s.%N)

# Optional: scheduling-latency test on one core at low priority vs. our RT thread.
if command -v cyclictest >/dev/null; then
  cyclictest -q -m -t1 -p 80 -i 1000 -D "${SECS}s" -h 2000 > "$OUT/cyclictest.txt" 2>&1 &
  CT=$!
fi
command -v pidstat >/dev/null && pidstat -t -u -w -p "$PID" 5 $((SECS / 5)) > "$OUT/pidstat.txt" 2>&1 &
sleep "$SECS"
wait || true
T1=$(date +%s.%N)
snap end

# ---- summary -------------------------------------------------------------------
ELAPSED=$(python3 -c "print($T1 - $T0)")
python3 - "$OUT" "$ELAPSED" "$HZ" "$NCPU" > "$OUT/summary.txt" <<'PY'
import sys, os
out, elapsed, hz, ncpu = sys.argv[1], float(sys.argv[2]), int(sys.argv[3]), int(sys.argv[4])
rd = lambda n: open(os.path.join(out, n)).read()
def proc_cpu(tag):
    f = rd("pstat." + tag).rsplit(")", 1)[1].split()
    return int(f[11]) + int(f[12])      # utime + stime
def ctx(tag):
    d = dict(l.split(":", 1) for l in rd("pstatus." + tag).splitlines() if ":" in l)
    return int(d["voluntary_ctxt_switches"]), int(d["nonvoluntary_ctxt_switches"])
def udp(tag):
    lines = [l.split() for l in rd("snmp." + tag).splitlines() if l.startswith("Udp:")]
    return dict(zip(lines[0][1:], map(int, lines[1][1:])))
def sys_busy(tag):
    f = list(map(int, rd("stat." + tag).splitlines()[0].split()[1:]))
    idle = f[3] + f[4]
    return sum(f), idle
cpu = (proc_cpu("end") - proc_cpu("start")) / hz / elapsed * 100
v0, n0 = ctx("start"); v1, n1 = ctx("end")
u0, u1 = udp("start"), udp("end")
t0, i0 = sys_busy("start"); t1, i1 = sys_busy("end")
print(f"elapsed            {elapsed:.1f} s")
print(f"process CPU        {cpu:.1f} % of one core (utime + stime)")
def schedstat(tag):
    try:
        return {p[0]: int(p[1]) for p in (l.split() for l in rd("schedstat." + tag).splitlines()) if len(p) == 2}
    except (OSError, ValueError):
        return {}
ss0, ss1 = schedstat("start"), schedstat("end")
if ss1:
    exact = sum(v - ss0.get(tid, 0) for tid, v in ss1.items()) / 1e9 / elapsed * 100
    print(f"process CPU exact  {exact:.1f} % of one core (schedstat)")
print(f"system busy        {100 * (1 - (i1 - i0) / (t1 - t0)):.1f} % of all {ncpu} cores (tick-sampled)")
print(f"ctx switches/s     voluntary {(v1 - v0) / elapsed:.0f}, involuntary {(n1 - n0) / elapsed:.0f}")
for k in ("InDatagrams", "OutDatagrams", "RcvbufErrors", "SndbufErrors", "InErrors"):
    if k in u0:
        print(f"UDP {k:14} {(u1[k] - u0[k]) / elapsed:.0f}/s  (total {u1[k] - u0[k]})")
print("\nper thread (CPU % of one core: utime + stime, schedstat; ctx switches/s):")
def threads(tag):
    r = {}
    for l in rd("threads." + tag).splitlines():
        p = l.split()
        if len(p) >= 6:
            n = [int(x) for x in p[-4:]]
            r[p[0]] = ("_".join(p[1:-4]), n[0] + n[1], n[2] + n[3])
    return r
a, b = threads("start"), threads("end")
for tid in b:
    if tid in a:
        name, c1, s1 = b[tid]; _, c0, s0 = a[tid]
        ex = (ss1[tid] - ss0.get(tid, 0)) / 1e9 / elapsed * 100 if tid in ss1 else float("nan")
        print(f"  {tid:>7} {name:16} {(c1 - c0) / hz / elapsed * 100:6.1f} % {ex:6.1f} %  {(s1 - s0) / elapsed:8.0f}/s")
if os.path.exists(os.path.join(out, "cyclictest.txt")):
    for l in rd("cyclictest.txt").splitlines():
        if l.startswith("# Max Latencies") or l.startswith("# Avg Latencies"):
            print("cyclictest", l[2:])
PY
cat "$OUT/summary.txt"
echo
echo "Results are in $OUT/ (send the whole folder)."
