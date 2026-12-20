#!/usr/bin/env bash
# measure-pi-ab.sh: measures released Virgil and Virgil on virgil-dante
# (vd-virgil) one after the other, with tools/measure-pi.sh, on a Linux
# computer where released Virgil runs as the `virgild` systemd service (the
# shop's Pi 4). Both run under that service, so with its own user,
# capabilities and limits, and with a copy of /etc/virgil/virgil.conf set to
# CHANNELS each way.
#
#   sudo tools/measure-pi-ab.sh VD_VIRGILD CHANNELS SECS RUN_DIR
#
# For each phase, "released" (/usr/bin/virgild) and then "vd" (VD_VIRGILD),
# it starts the service with that program, writes RUN_DIR/<phase>.up, waits
# for RUN_DIR/<phase>.go (made by whoever routes the channels, at most 15
# minutes), measures SECS seconds into RUN_DIR/measure-<phase>-<CHANNELS>ch/
# and writes RUN_DIR/<phase>.done. At the end, on an error or on Ctrl-C the
# service is put back as it was (the override removed and the service
# restarted if it ran) and RUN_DIR/restored written. Nothing else is left:
# the override is in /run, the copies in /opt/vd-measure are removed.
set -euo pipefail
if [ $# -ne 4 ] || [ "$(id -u)" -ne 0 ]; then
  sed -n '2,18p' "$0" | sed 's/^# \{0,1\}//'
  exit 2
fi
VD=$1
CH=$2
SECS=$3
RUN=$(cd "$4" && pwd)
HERE=$(cd "$(dirname "$0")" && pwd)
SERVICE=virgild
CONF=/etc/virgil/virgil.conf
COPY=/opt/vd-measure
OVERRIDE=/run/systemd/system/$SERVICE.service.d/zz-vd-measure.conf
WAIT_SECS=900

say() { echo "[$(date +%H:%M:%S)] $*" | tee -a "$RUN/ab.log"; }
was_active=$(systemctl is-active "$SERVICE" || true)
touched=0
restore() {
  local code=$?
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
  chown -R --reference="$RUN" "$RUN"
  say "service back as it was ($(systemctl is-active "$SERVICE" || true)); exit $code"
  touch "$RUN/restored"
  chown --reference="$RUN" "$RUN/restored"
}
trap restore EXIT
trap 'exit 130' INT TERM

[ -x "$VD" ] || { echo "no program at $VD" >&2; exit 1; }
rm -f "$RUN"/*.up "$RUN"/*.go "$RUN"/*.done "$RUN/restored"
say "measuring $SERVICE at $CH ch each way, $SECS s a phase (service was $was_active)"

# The copies the service user can read (a home folder may be private).
mkdir -p "$COPY"
install -m 0755 "$VD" "$COPY/virgild-vd"
sed -E "s/^([[:space:]]*tx_channels[[:space:]]*=).*/\1 $CH/; s/^([[:space:]]*rx_channels[[:space:]]*=).*/\1 $CH/" \
  "$CONF" > "$COPY/virgil.conf"
chmod 0644 "$COPY/virgil.conf"
[ "$(grep -cE "^[[:space:]]*(tx|rx)_channels[[:space:]]*= $CH$" "$COPY/virgil.conf")" -eq 2 ] ||
  { echo "$CONF has no tx_channels and rx_channels lines to set" >&2; exit 1; }

phase() { # NAME PROGRAM
  local name=$1 program=$2 waited=0 pid
  touched=1
  mkdir -p "$(dirname "$OVERRIDE")"
  # ExecStart replaced; routes not kept by virgil-dante (empty state
  # folder); no restarts, so a crash shows.
  printf '[Service]\nExecStart=\nExecStart=%s -c %s\nEnvironment=VIRGIL_DANTE_STATE_DIR=\nRestart=no\n' \
    "$program" "$COPY/virgil.conf" > "$OVERRIDE"
  systemctl daemon-reload
  systemctl restart "$SERVICE"
  sleep 2
  systemctl is-active --quiet "$SERVICE" || { say "$name: $SERVICE did not start"; exit 1; }
  pid=$(systemctl show -p MainPID --value "$SERVICE")
  say "$name: $program running (pid $pid); waiting for $RUN/$name.go"
  touch "$RUN/$name.up"
  while [ ! -e "$RUN/$name.go" ]; do
    sleep 1
    waited=$((waited + 1))
    [ "$waited" -lt "$WAIT_SECS" ] || { say "$name: no go after $WAIT_SECS s"; exit 1; }
    systemctl is-active --quiet "$SERVICE" || { say "$name: $SERVICE stopped"; exit 1; }
  done
  say "$name: measuring $SECS s"
  (cd "$RUN" && PID=$pid bash "$HERE/measure-pi.sh" virgild "$SECS" "$name-${CH}ch" > "$RUN/$name.out" 2>&1)
  systemctl is-active --quiet "$SERVICE" || { say "$name: $SERVICE stopped during the measurement"; exit 1; }
  grep -E "process CPU|UDP (In|Out)Datagrams|RcvbufErrors" "$RUN/measure-$name-${CH}ch/summary.txt" | tee -a "$RUN/ab.log"
  touch "$RUN/$name.done"
}

phase released /usr/bin/virgild
phase vd "$COPY/virgild-vd"
say "both measured"
