#!/usr/bin/env bash
# Battery-life watch: probe the pendant every 30 s and log reachability, so the
# time it dies on battery can be read from the log afterwards. The pendant's
# stack does not answer ICMP ping, so the probe is a TCP connect to port 80:
# "connection refused" (or a connect) means it is alive, a timeout means not.
#
#   [PENDANT_MAC=aa:bb:cc:dd:ee:ff] [START=<epoch>] tools/battery-watch.sh <pendant-ip> [logfile]
#
# PENDANT_MAC: if the pendant reconnects to Wi-Fi it may get a new DHCP
#   address. With the MAC set, a failed probe sweeps the /24 once and follows
#   the pendant to its new address (logged as "moved").
# START: epoch seconds the run began (to resume a run after restarting this
#   script); default now. Unplug USB right when you start a new run.
#
# Stops after 10 missed probes in a row (5 minutes) and prints the run time up
# to the last reply.
set -u
IP="${1:?usage: $0 <pendant-ip> [logfile]}"
LOG="${2:-target/battery-$(date +%Y%m%d-%H%M%S).log}"
MAC="$(printf '%s' "${PENDANT_MAC:-}" | tr 'A-F' 'a-f')"
mkdir -p "$(dirname "$LOG")"
start="${START:-$(date +%s)}"; last_ok=$(date +%s); misses=0

alive() {
  local out rc
  out=$(timeout 4 bash -c "exec 3<>/dev/tcp/$1/80" 2>&1); rc=$?
  [ "$rc" -eq 0 ] || printf '%s' "$out" | grep -q "refused"
}

# Touch every host in the /24 so the ARP cache fills, then look up the MAC.
find_by_mac() {
  local net=${IP%.*} i
  for i in $(seq 1 254); do (timeout 1 bash -c "exec 3<>/dev/tcp/$net.$i/80" >/dev/null 2>&1 &); done
  sleep 3
  ip neigh | awk -v m="$MAC" 'tolower($0) ~ m && $1 ~ /^[0-9.]+$/ && !/FAILED|INCOMPLETE/ {print $1; exit}'
}

echo "start $(date -d "@$start" -Is) ip $IP${MAC:+ mac $MAC}" | tee -a "$LOG"
while :; do
  now=$(date +%s)
  if alive "$IP"; then
    last_ok=$now; misses=0; state=up
  elif [ -n "$MAC" ] && new=$(find_by_mac) && [ -n "$new" ] && [ "$new" != "$IP" ] && alive "$new"; then
    echo "$(date -Is) moved $IP -> $new" | tee -a "$LOG"
    IP=$new; last_ok=$now; misses=0; state=up
  else
    misses=$((misses + 1)); state=down
  fi
  echo "$(date -Is) $state ip=$IP elapsed_min=$(( (now - start) / 60 ))" >> "$LOG"
  if [ "$misses" -ge 10 ]; then
    run=$((last_ok - start))
    echo "dead: last reply $(date -d "@$last_ok" -Is), run time $((run / 3600))h $(((run % 3600) / 60))m" | tee -a "$LOG"
    exit 0
  fi
  sleep 30
done
