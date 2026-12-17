#!/usr/bin/env sh
# Battery-life watch: probe the pendant every 30 s and log reachability, so the
# time it dies on battery can be read from the log afterwards. The pendant's
# stack does not answer ICMP ping, so the probe is a TCP connect to port 80:
# "connection refused" (or a connect) means it is alive, a timeout means not.
#   tools/battery-watch.sh <pendant-ip> [logfile]
# Stops after 10 missed probes in a row (5 minutes) and prints the run time,
# counted from the start of this script: unplug USB right when you start it.
set -u
IP="${1:?usage: $0 <pendant-ip> [logfile]}"
LOG="${2:-target/battery-$(date +%Y%m%d-%H%M%S).log}"
mkdir -p "$(dirname "$LOG")"
start=$(date +%s); last_ok=$start; misses=0
echo "start $(date -Is) ip $IP" | tee -a "$LOG"
while :; do
  now=$(date +%s)
  out=$(timeout 4 bash -c "exec 3<>/dev/tcp/$IP/80" 2>&1); rc=$?
  if [ "$rc" -eq 0 ] || echo "$out" | grep -q "refused"; then
    last_ok=$now; misses=0; state=up
  else
    misses=$((misses + 1)); state=down
  fi
  echo "$(date -Is) $state elapsed_min=$(( (now - start) / 60 ))" >> "$LOG"
  if [ "$misses" -ge 10 ]; then
    run=$((last_ok - start))
    echo "dead: last reply $(date -d "@$last_ok" -Is), run time $((run / 3600))h $(((run % 3600) / 60))m" | tee -a "$LOG"
    exit 0
  fi
  sleep 30
done
