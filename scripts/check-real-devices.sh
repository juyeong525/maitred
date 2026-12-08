#!/bin/sh
set -u

root=$(cd "$(dirname "$0")/.." && pwd)
bin=${MAITRED:-$root/target/debug/maitred}
[ -x "$bin" ] || { echo "usage: [MAITRED=<maitred>] $0 [<simulator UDID>] [<AVD>]" >&2; exit 2; }
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
mkdir "$work/tools"

find_tool() {
	command -v "$1" 2>/dev/null && return
	for sdk in ${ANDROID_HOME:-} "$HOME/Library/Android/sdk"; do
		[ -x "$sdk/$2/$1" ] && { echo "$sdk/$2/$1"; return; }
	done
}
adb=$(find_tool adb platform-tools)
emulator=$(find_tool emulator emulator)

guard() {
	name=$1 real=$2 allowed=$3
	[ -n "$real" ] || return 0
	cat > "$work/tools/$name" <<EOF
#!/bin/sh
echo "$name \$*" >> '$work/calls'
case "\$*" in
$allowed) exec '$real' "\$@" ;;
esac
echo "blocked $name \$*" >> '$work/calls'
exit 64
EOF
	chmod +x "$work/tools/$name"
}
guard xcrun /usr/bin/xcrun '"simctl list devices --json"|"devicectl list devices "*'
guard adb "$adb" '"devices -l"|"-s emulator-"*" emu avd name"'
guard emulator "$emulator" '"-list-avds"'

sim=${1:-$(xcrun simctl list devices available 2>/dev/null | sed -n 's/.*(\([0-9A-F-]\{36\}\)) (Shutdown).*/\1/p' | head -1)}
avd=${2:-$([ -n "$emulator" ] && "$emulator" -list-avds 2>/dev/null | grep -v '[ |]' | head -1)}

status=0
seat() {
	(cd "$work" && MAITRED_STATE_DIR="$work/state" MAITRED_DEVICE_TOOLS="$work/tools" MAITRED_PRESSURE=normal \
		"$bin" seat --device "$1" "$2" -- /usr/bin/true)
	code=$?
	echo "seat --device $1 $2: exit $code"
	[ "$code" -eq 0 ] || status=1
}
[ -n "$sim" ] && seat "$sim" ios-sim || echo "skip: no shut-down simulator"
[ -n "$avd" ] && seat "$avd" android-emu || echo "skip: no AVD"

echo "tool calls:"
sed 's/^/  /' "$work/calls"
if grep -q '^blocked' "$work/calls"; then
	echo "FAIL: maitred tried a call other than a listing"
	status=1
fi
exit $status
