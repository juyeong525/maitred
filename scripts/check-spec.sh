#!/bin/sh
set -u

jar=${TLA2TOOLS:-}
[ -f "$jar" ] || { echo "usage: TLA2TOOLS=<tla2tools.jar> [JAVA=<java>] $0" >&2; exit 2; }
java=${JAVA:-java}
spec=$(cd "$(dirname "$0")/../docs/spec" && pwd)
meta=$(mktemp -d)
trap 'rm -rf "$meta"' EXIT
status=0

check() {
    out=$(cd "$spec" && "$java" -XX:+UseParallelGC -cp "$jar" tlc2.TLC -workers auto -noGenerateSpecTE \
        -metadir "$meta/$1" -config "$1.cfg" MCSeat.tla 2>&1)
    case $2 in
        pass) pattern='^Model checking completed. No error has been found.' ;;
        WaiterAdmitted) pattern="^Error: Temporal property $2 was violated." ;;
        *) pattern="^Error: Invariant $2 is violated." ;;
    esac
    if echo "$out" | grep -q "$pattern"; then
        echo "ok    $1: $2 ($(echo "$out" | grep -o '[0-9,]* distinct states found' | tail -1))"
    else
        echo "FAIL  $1: expected $2"
        echo "$out" | tail -30
        status=1
    fi
}

check MCSeat pass
check MCSeatPartial DeadlockFree
check MCSeatNoLone DeadlockFree
check MCSeatReleaseOnSeatDeath RunningCommandHoldsSeat
check MCSeatNoRestore WaiterAdmitted
check MCSeatSweepTakesHeld SweepExclusive
check MCSeatSeatTakesClosing SweepExclusive
check MCSeatOrphanFreesDevice SweepExclusive
check MCSeatReleaseOnReturn SweepExclusive
check MCSeatRetryForever WaiterAdmitted
exit $status
