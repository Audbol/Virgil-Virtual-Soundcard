#!/usr/bin/env bash
# pi-loop.sh: the AVIO loop (check 6d, M13) from a Linux computer where
# released Virgil runs as the `virgild` systemd service (the shop's Pi 4).
# Virgil on virgil-dante (VD_VIRGILD) runs under that service, so with its
# user, capabilities and limits, as device vd-virgil, at each setting in
# turn: vd_tone's tone out of TX 1 (AVIO-DAO2 CH1 subscribes to it), cabled
# into AVIO-DAI2 CH1 and routed to vd-virgil RX 1 by whoever drives the run.
#
#   sudo tools/pi-loop.sh VD_VIRGILD VD_TONE RUN_DIR TICK-RX-TX-SECS...
#
# It first waits for RUN_DIR/start (at most 3 hours), so it can be started
# while another vd-virgil is still on the network, and touches nothing
# before. A setting is the tick, receive and transmit latency in
# microseconds and the seconds to listen, for example 500-2000-3000-1800;
# N is its place in the list and TAG is N-TICK-RX-TX. For each one it starts the service with
# VD_VIRGILD and a config for it, starts vd_tone play, writes
# RUN_DIR/TAG.up once the PTP clock is locked and waits for RUN_DIR/TAG.go
# (made after routing RX 1, at most 15 minutes). Then it listens, keeps
# vd_tone's report, Virgil's diagnostics report, status and journal, and
# writes RUN_DIR/TAG.done. Everything it says goes to RUN_DIR/loop.log, so
# the terminal may close. At the end, on an error or a signal the service
# is put back as it was (the override removed, the service restarted if it
# ran) and RUN_DIR/restored written. Nothing else is left: the override is
# in /run, the copies in /opt/vd-loop are removed.
set -euo pipefail
if [ $# -lt 4 ] || [ "$(id -u)" -ne 0 ]; then
  sed -n '2,24p' "$0" | sed 's/^# \{0,1\}//'
  exit 2
fi
VD=$1
TONE=$2
RUN=$(mkdir -p "$3" && cd "$3" && pwd)
shift 3
SERVICE=virgild
COPY=/opt/vd-loop
CONF=$COPY/vd-loop.conf
OVERRIDE=/run/systemd/system/$SERVICE.service.d/zz-vd-loop.conf
SHM=vdloop
PANEL=http://127.0.0.1:8481
WAIT_SECS=900
[ -x "$VD" ] || { echo "no program at $VD" >&2; exit 1; }
[ -x "$TONE" ] || { echo "no program at $TONE" >&2; exit 1; }
for s in "$@"; do
  [[ $s =~ ^[0-9]+-[0-9]+-[0-9]+-[0-9]+$ ]] || { echo "not TICK-RX-TX-SECS: $s" >&2; exit 2; }
done
echo "running; it writes to $RUN/loop.log"
exec >>"$RUN/loop.log" 2>&1
trap '' HUP

say() { echo "[$(date +%H:%M:%S)] $*"; }
was_active=$(systemctl is-active "$SERVICE" || true)
touched=0
player=
restore() {
  local code=$?
  [ -z "$player" ] || kill "$player" 2>/dev/null || true
  if [ "$touched" = 1 ]; then
    rm -f "$OVERRIDE"
    systemctl daemon-reload
    if [ "$was_active" = active ]; then
      systemctl restart "$SERVICE"
    else
      systemctl stop "$SERVICE" || true
    fi
  fi
  rm -rf "$COPY"
  chown -R --reference="$RUN/.." "$RUN"
  say "service back as it was ($(systemctl is-active "$SERVICE" || true)); exit $code"
  touch "$RUN/restored"
  chown --reference="$RUN/.." "$RUN/restored"
}
trap restore EXIT
trap 'exit 130' INT TERM

rm -f "$RUN"/*.up "$RUN"/*.go "$RUN"/*.done "$RUN/restored"
say "waiting for $RUN/start"
waited=0
while [ ! -e "$RUN/start" ]; do
  sleep 1
  waited=$((waited + 1))
  [ "$waited" -lt 10800 ] || { say "no start after 3 hours"; exit 1; }
done
say "the loop at $* (service was $was_active)"
# The copies the service user can read (a home folder may be private).
mkdir -p "$COPY"
install -m 0755 "$VD" "$COPY/virgild-vd"

n=0
for s in "$@"; do
  IFS=- read -r tick rx tx secs <<<"$s"
  n=$((n + 1))
  tag=$n-$tick-$rx-$tx
  say "=== tick $tick us, receive $rx us, transmit $tx us, $secs s"
  printf '[device]\nname = vd-virgil\ninterface = eth0\nsample_rate = 48000\ntx_channels = 8\nrx_channels = 8\nshm_name = %s\ncontrol_port = 8481\ntick_us = %s\nlatency_us = %s\ntx_latency_us = %s\nclock = ptp\n\n[ptp]\nmaster_capable = false\nwifi = false\n' \
    "$SHM" "$tick" "$rx" "$tx" > "$CONF"
  chmod 0644 "$CONF"
  touched=1
  mkdir -p "$(dirname "$OVERRIDE")"
  # ExecStart replaced; routes not kept by virgil-dante (empty state
  # folder); no restarts, so a crash shows.
  printf '[Service]\nExecStart=\nExecStart=%s -c %s\nEnvironment=VIRGIL_DANTE_STATE_DIR=\nRestart=no\n' \
    "$COPY/virgild-vd" "$CONF" > "$OVERRIDE"
  systemctl daemon-reload
  since=$(date '+%Y-%m-%d %H:%M:%S')
  systemctl restart "$SERVICE"
  sleep 2
  systemctl is-active --quiet "$SERVICE" || { say "$SERVICE did not start"; exit 1; }
  VIRGIL_SHM_NAME=$SHM "$TONE" play $((secs + WAIT_SECS + 300)) > "$RUN/play-$tag.txt" 2>&1 &
  player=$!
  locked=0
  for _ in $(seq 240); do
    sleep 1
    st=$("$COPY/virgild-vd" --status -c "$CONF" 2>&1 || true)
    if [[ $st == *ptp-locked* ]]; then locked=1; break; fi
  done
  say "locked: $locked; waiting for $RUN/$tag.go"
  touch "$RUN/$tag.up"
  waited=0
  while [ ! -e "$RUN/$tag.go" ]; do
    sleep 1
    waited=$((waited + 1))
    [ "$waited" -lt "$WAIT_SECS" ] || { say "no go after $WAIT_SECS s"; exit 1; }
    systemctl is-active --quiet "$SERVICE" || { say "$SERVICE stopped"; exit 1; }
  done
  sleep 8
  say "listening $secs s"
  VIRGIL_SHM_NAME=$SHM "$TONE" listen "$secs" > "$RUN/listen-$tag.txt" 2>&1 || true
  grep -E '^rx +[12] ' "$RUN/listen-$tag.txt" || true
  curl -s -m 10 "$PANEL/api/diagnostics/report" > "$RUN/diag-$tag.txt" || say "no diagnostics report"
  "$COPY/virgild-vd" --status -c "$CONF" > "$RUN/status-$tag.txt" 2>&1 || true
  journalctl -u "$SERVICE" --since "$since" --no-pager > "$RUN/journal-$tag.txt" 2>&1 || true
  grep -E 'late|lost|woke|older' "$RUN/diag-$tag.txt" | head -8 || true
  systemctl is-active --quiet "$SERVICE" || { say "$SERVICE stopped during the run"; exit 1; }
  kill "$player" 2>/dev/null || true
  wait "$player" 2>/dev/null || true
  player=
  touch "$RUN/$tag.done"
done
say "all settings done"
