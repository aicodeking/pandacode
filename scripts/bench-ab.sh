#!/bin/sh
set -eu
# Compare a command in two checkouts using alternating runs and an interleaved A/A noise floor.
if [ "$#" -lt 4 ]; then echo "usage: $0 CHECKOUT_A CHECKOUT_B RUNS -- COMMAND [ARGS...]" >&2; exit 2; fi
A=$1 B=$2 RUNS=$3; shift 3
[ "$1" = -- ] || { echo 'expected -- before command' >&2; exit 2; }; shift
[ "$#" -gt 0 ] || { echo 'missing command' >&2; exit 2; }
case $RUNS in *[!0-9]*|'') echo 'RUNS must be a positive integer' >&2; exit 2;; esac
[ "$RUNS" -gt 0 ] || exit 2
if [ "${BENCH_AB_DRY_RUN:-0}" = 1 ]; then
  echo "dry-run: A=$A B=$B runs=$RUNS command=$*"
  exit 0
fi
cores=$(getconf _NPROCESSORS_ONLN 2>/dev/null || echo 1)
load=$(awk '{print $1}' /proc/loadavg 2>/dev/null || uptime | sed 's/.*load averages*:[ ]*//; s/,.*//')
awk -v l="$load" -v c="$cores" 'BEGIN { if (l > c * .75) { printf "WARN: load average %.2f exceeds 75%% of %d cores; results may be unreliable\n", l, c; exit 0 } }'
TMP=${TMPDIR:-/tmp}/bench-ab-$$; trap 'rm -f "$TMP"' EXIT HUP INT TERM
: > "$TMP"
run() { side=$1 dir=$2; shift 2; printf '%s ' "$side" >> "$TMP"; (cd "$dir" && /usr/bin/time -p "$@" >/dev/null) 2>&1 | awk '/^real /{print $2}' >> "$TMP"; }
i=1
while [ "$i" -le "$RUNS" ]; do run A "$A" "$@"; run B "$B" "$@"; run A "$A" "$@"; i=$((i+1)); done
awk 'function median(a,n, i,j,t){for(i=1;i<=n;i++)for(j=i+1;j<=n;j++)if(a[i]>a[j]){t=a[i];a[i]=a[j];a[j]=t}return a[int((n+1)/2)]} $1=="A"{a[++na]=$2} $1=="B"{b[++nb]=$2} END{printf "A median: %.3fs\nB median: %.3fs\nA/A spread: %.3fs\n",median(a,na),median(b,nb),a[na]-a[1]}' "$TMP"
