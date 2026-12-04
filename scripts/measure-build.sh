#!/bin/sh
# Usage: scripts/measure-build.sh <out-dir> -- <build command...>
# Env: MAITRED (default: target/release/maitred), INTERVAL_MS (default: 100)
set -u

[ $# -ge 3 ] && [ "$2" = "--" ] || { echo "usage: $0 <out-dir> -- <command...>" >&2; exit 2; }
out=$1
shift 2
root=$(cd "$(dirname "$0")/.." && pwd)
maitred=${MAITRED:-$root/target/release/maitred}
interval=${INTERVAL_MS:-100}
[ -x "$maitred" ] || { echo "$maitred not found: run cargo build --release" >&2; exit 2; }
mkdir -p "$out"

snapshot() {
    {
        echo "# date"; date -u +%Y-%m-%dT%H:%M:%SZ
        echo "# maitred"; "$maitred" measure
        echo "# sysctl"; sysctl hw.memsize vm.swapusage kern.memorystatus_vm_pressure_level kern.memorystatus_level
        echo "# memory_pressure"; memory_pressure -Q
        echo "# top"; top -l 1 -n 0 | grep -E 'Load Avg|PhysMem'
        echo "# vm_stat"; vm_stat
        echo "# heavy processes"; pgrep -fl 'xcodebuild|GradleDaemon|KotlinCompileDaemon|gradlew|swift-frontend' || true
        echo "# booted simulators"; xcrun simctl list devices booted 2>/dev/null | grep -i '(booted)' || true
    } > "$1" 2>&1
}

snapshot "$out/before.txt"

top -l 0 -s 5 -o mem -n 25 -stats pid,ppid,command,mem > "$out/top.log" 2>&1 &
top_pid=$!
trap 'kill $top_pid 2>/dev/null' EXIT INT TERM

"$maitred" measure --interval-ms "$interval" --trace "$out/trace.csv" -- /usr/bin/time -l "$@" \
    > "$out/build.log" 2> "$out/stderr.log"
status=$?

{
    echo "# leftover cross-check"
    grep '^maitred measure: leftover=' "$out/stderr.log" | sed 's/.*leftover=//' | while read -r pid name bytes; do
        echo "## pid=$pid name=$name maitred_bytes=$bytes"
        ps -o pid=,rss=,command= -p "$pid" | cut -c1-200
        top -l 1 -pid "$pid" -stats pid,command,mem | tail -1
        footprint -p "$pid" -f bytes --noCategories 2>&1 | grep -E 'phys_footprint'
    done
} > "$out/crosscheck.txt" 2>&1

kill $top_pid 2>/dev/null
snapshot "$out/after.txt"

{
    echo "status=$status"
    grep '^maitred measure: ' "$out/stderr.log" | sed 's/^maitred measure: //'
    grep -E 'real|maximum resident set size|peak memory footprint' "$out/stderr.log" | sed 's/^ */time: /'
    awk -F, -v iv="$interval" '
        function lvl(p) { return p ~ /^[0-9]+$/ ? p + 0 : (p == "critical" ? 4 : (p == "warning" ? 2 : 1)) }
        BEGIN { split("1 5 10", ks, " ") }
        NR == 1 { next }
        {
            n = NR - 2
            for (i = 1; i <= 3; i++) if (n % ks[i] == 0 && $3 > peak[ks[i]]) peak[ks[i]] = $3
            if (NR == 2) { swap0 = $10; comp0 = $9; avail_min = $7 }
            if ($7 < avail_min) avail_min = $7
            if (lvl($6) > pmax) pmax = lvl($6)
            if ($10 > swap_max) swap_max = $10
            if ($9 > comp_max) comp_max = $9
            if ($8 > used_max) used_max = $8
            if ($5 > res_max) res_max = $5
            swap1 = $10
        }
        END {
            for (i = 1; i <= 3; i++) printf "peak_every_%dms=%d\n", iv * ks[i], peak[ks[i]]
            printf "resident_sum_max=%d\n", res_max
            printf "pressure_max=%d\navailable_percent_min=%d\nused_max=%d\n", pmax, avail_min, used_max
            printf "compressed_start=%d\ncompressed_max=%d\n", comp0, comp_max
            printf "swap_start=%d\nswap_max=%d\nswap_end=%d\n", swap0, swap_max, swap1
        }' "$out/trace.csv"
} > "$out/summary.txt"

cat "$out/summary.txt"
exit $status
