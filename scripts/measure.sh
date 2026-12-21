#!/usr/bin/env bash
# Measures idle RSS, thread count and CPU usage of a running Alloy instance.
#
# Usage: scripts/measure.sh [DIRECTORY]
#   APP=./target/release/alloy-fm   binary to run
#   SAMPLE=10                      seconds of idle sampling
#   GSK_RENDERER=cairo             forwarded to the app (recommended in VMs)
set -euo pipefail

APP=${APP:-./target/release/alloy-fm}
DIR=${1:-$HOME}
SAMPLE=${SAMPLE:-10}

"$APP" "$DIR" >/dev/null 2>&1 &
pid=$!
trap 'kill "$pid" 2>/dev/null || true' EXIT

# Let the window map and the directory load.
sleep 3

rss_kib=$(ps -o rss= -p "$pid" | tr -d ' ')
threads=$(ps -o nlwp= -p "$pid" | tr -d ' ')
ticks_before=$(awk '{print $14 + $15}' "/proc/$pid/stat")

sleep "$SAMPLE"

ticks_after=$(awk '{print $14 + $15}' "/proc/$pid/stat")
hz=$(getconf CLK_TCK)
cpu=$(awk -v delta="$((ticks_after - ticks_before))" -v hz="$hz" -v seconds="$SAMPLE" \
    'BEGIN { printf "%.2f", delta / hz / seconds * 100 }')

printf 'app:      %s\n' "$APP"
printf 'dir:      %s\n' "$DIR"
printf 'RSS:      %s MiB\n' "$((rss_kib / 1024))"
printf 'threads:  %s\n' "$threads"
printf 'idle CPU: %s %% (over %s s)\n' "$cpu" "$SAMPLE"
