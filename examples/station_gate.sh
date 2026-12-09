#!/usr/bin/env bash
# Gate every new episode video that appears in a folder, using `handcheck gate`.
#
#   examples/station_gate.sh <folder> [seconds_between_scans] [config.toml]
#
# Environment:
#   HANDCHECK   path to the binary                 (default: handcheck)
#   GATE_OUT    where reports and the log go       (default: <folder>/.handcheck_gate)
#   ONCE=1      scan once, then exit (use from cron or a test). Exit 2 if any video was rejected.
#
# It only reports. It never moves, renames or deletes your recordings.
set -u

DIR="${1:?usage: station_gate.sh <folder> [seconds_between_scans] [config.toml]}"
INTERVAL="${2:-5}"
CONFIG="${3:-}"
BIN="${HANDCHECK:-handcheck}"
OUT="${GATE_OUT:-$DIR/.handcheck_gate}"
LOG="$OUT/gate_log.csv"
SEEN="$OUT/seen.txt"

mkdir -p "$OUT/reports"
[ -f "$LOG" ] || echo "time,video,verdict,reject_codes" > "$LOG"
touch "$SEEN"

size_of() { stat -c %s "$1" 2>/dev/null || stat -f %z "$1" 2>/dev/null; }

any_reject=0

scan_once() {
  while IFS= read -r -d '' f; do
    grep -Fxq -- "$f" "$SEEN" && continue
    # Skip files that are still being written.
    s1="$(size_of "$f")"; sleep 1; s2="$(size_of "$f")"
    [ "$s1" = "$s2" ] || continue

    key="$(printf '%s' "$f" | tr '/ ' '__')"
    args=(gate "$f" --out "$OUT/reports/$key")
    [ -n "$CONFIG" ] && args+=(--config "$CONFIG")
    line="$("$BIN" "${args[@]}" 2>&1 </dev/null)"
    code=$?

    verdict="ERROR"; codes=""
    case "$code" in
      0) verdict="ACCEPT" ;;
      2) verdict="REJECT"; any_reject=1
         codes="$(printf '%s' "$line" | sed -n 's/.*reject: \([^|]*\) |.*/\1/p' | tr -d ' ' | tr ',' ' ')" ;;
    esac
    printf '%s,%s,%s,%s\n' "$(date +%FT%T)" "$f" "$verdict" "$codes" >> "$LOG"
    printf '%s\n' "$f" >> "$SEEN"

    if [ "$verdict" = "REJECT" ]; then
      echo "*** REJECT  $f  [$codes]  details: $OUT/reports/$key/gate.json"
    elif [ "$verdict" = "ERROR" ]; then
      echo "!!! ERROR   $f  $line" >&2
    else
      echo "ok ACCEPT   $f"
    fi
  done < <(find "$DIR" -path "$OUT" -prune -o -type f \( -iname '*.mp4' -o -iname '*.mov' -o -iname '*.mkv' \) -print0 | sort -z)
}

if [ "${ONCE:-0}" = "1" ]; then
  scan_once
  [ "$any_reject" = "1" ] && exit 2
  exit 0
fi

echo "Watching $DIR every ${INTERVAL}s. Log: $LOG (Ctrl-C to stop)"
while true; do
  scan_once
  sleep "$INTERVAL"
done
