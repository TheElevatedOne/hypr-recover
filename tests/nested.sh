#!/usr/bin/env bash
# End-to-end test: crashes a throwaway Hyprland and checks what hypr-recover makes of it.
#
#   tests/nested.sh [case ...]        all cases at once by default, about a minute
#   BIN=path/to/hypr-recover          target/release/hypr-recover by default
#   KEEP=1                            keep the directories of the cases, with their logs
#
# Every case has its own home, runtime directory, D-Bus and Hyprland, which draws into a kwin without a screen. The real
# session is not touched and nothing shows up on it. Needs start-hyprland, hyprland-dialog, kwin_wayland, foot and
# hyprlock.
set -u
cases=(dialog loader broken button loop nodialog apps alone startup locked)
here=$(cd "$(dirname "$0")/.." && pwd)
BIN=$(realpath "${BIN:-$here/target/release/hypr-recover}")

if [ "${1-}" != --inside ]; then
	[ -x "$BIN" ] || { echo "no $BIN, run make first" >&2; exit 2; }
	[ $# -gt 0 ] && cases=("$@")
	logs=$(mktemp -d)
	trap 'rm -r "$logs"' EXIT
	# a bus that starts no services: portals and bars have no business here
	cat >"$logs/bus.conf" <<-XML
		<!DOCTYPE busconfig PUBLIC "-//freedesktop//DTD D-Bus Bus Configuration 1.0//EN"
		 "http://www.freedesktop.org/standards/dbus/1.0/busconfig.dtd">
		<busconfig><type>session</type><listen>unix:tmpdir=/tmp</listen><auth>EXTERNAL</auth>
		<policy context="default"><allow send_destination="*"/><allow receive_sender="*"/><allow own="*"/></policy>
		</busconfig>
	XML
	run=${XDG_RUNTIME_DIR:-/run/user/$(id -u)}
	pids=()
	for name in "${cases[@]}"; do
		# sockets have to fit into 108 characters, so the directory gets a short path
		dir=$(mktemp -d "$run/hrt-XXXX")
		env -i BIN="$BIN" KEEP="${KEEP-}" T="$dir" USER="${USER-}" LANG=en_US.UTF-8 PATH=/usr/local/bin:/usr/bin \
			HOME="$dir/home" XDG_RUNTIME_DIR="$dir" XDG_CURRENT_DESKTOP=Hyprland XDG_DATA_DIRS=/usr/local/share:/usr/share \
			GIO_USE_VFS=local dbus-run-session --config-file="$logs/bus.conf" -- "$0" --inside "$name" >"$logs/$name" 2>&1 &
		pids+=($!)
	done
	failed=0
	for i in "${!cases[@]}"; do
		if wait "${pids[$i]}"; then
			echo "ok      ${cases[$i]}"
		else
			failed=1
			echo "FAILED  ${cases[$i]}"
			sed 's/^/        /' "$logs/${cases[$i]}"
		fi
	done
	exit $failed
fi

# ---- one case ----

name=$2
conf=$HOME/.config/hypr
mkdir -p "$conf/lib" "$HOME/.config/hypr-recover" "$HOME/.local/share/applications" "$T/bin"
prlimit --pid $$ --core=1:1 # 1 keeps the kernel from starting systemd-coredump
parent="" wm="" service="" sig="" pid=""

fail() {
	echo "$*"
	tail -12 "$T/service.log" 2>/dev/null | sed 's/^/service: /'
	exit 1
}
cleanup() {
	[ -n "$service" ] && kill "$service" 2>/dev/null
	[ -n "$wm" ] && kill "$wm" 2>/dev/null && wait "$wm" 2>/dev/null
	[ -n "$parent" ] && kill "$parent" 2>/dev/null && wait "$parent" 2>/dev/null
	[ -n "$KEEP" ] || rm -rf --one-file-system "$T"
}
trap cleanup EXIT
# wait_for <seconds> <what for> <command ...>
wait_for() {
	local end=$((SECONDS + $1)) what=$2
	shift 2
	until "$@"; do
		[ $SECONDS -lt $end ] || fail "waited in vain for $what"
		sleep 0.1
	done
}
logged() { [ "$(grep -c -- "$1" "$T/service.log")" -ge "${2:-1}" ]; }
lua() { HYPRLAND_INSTANCE_SIGNATURE=$sig hyprctl repl "$1"; }
normal() { [[ $(lua 'return package.path') == "$conf/"* ]]; }
safe() { [[ $(lua 'return package.path') == "$T/hypr/$sig/"* ]]; }
sessions() { wc -l <"$HOME/sessions" 2>/dev/null || echo 0; }
told() { cat "$T"/told.* 2>/dev/null; }
told_times() { find "$T" -maxdepth 1 -name 'told.*' | wc -l; }
status() { "$BIN" status; }
expect() { [ "$2" = "$3" ] || fail "$1: $2 instead of $3"; }

# the running Hyprland, once it is ready
newer() {
	local lock
	for lock in "$T"/hypr/*/hyprland.lock; do
		[ -e "$lock" ] || continue
		local new
		new=$(basename "$(dirname "$lock")")
		[[ " $old " != *" $new "* ]] && { sig=$new pid=$(head -1 "$lock"); return; }
	done
	return 1
}
old=""
crash() {
	grep -qz "^XDG_RUNTIME_DIR=$T$" "/proc/$pid/environ" || fail "pid $pid is not the Hyprland of this test"
	old+=" $sig"
	kill -SEGV "$pid"
	wait_for 20 "Hyprland to come back" newer
}
window() { HYPRLAND_INSTANCE_SIGNATURE=$sig hyprctl clients -j | python3 -Ic '
import json, sys
for w in json.load(sys.stdin):
    if w["class"] == sys.argv[1]: print(w["pid"], w["workspace"]["name"])' "$1"; }
# the process of the Safe Mode dialog
dialog() {
	local p
	for p in $(pgrep -f 'hyprland-dialog --title Safe Mode'); do
		grep -qz "^HYPRLAND_INSTANCE_SIGNATURE=$sig$" "/proc/$p/environ" 2>/dev/null && echo "$p"
	done
}
has_window() { [ -n "$(window "$1")" ]; }
no_window() { normal && [ -z "$(window "$1")" ]; }
run() { HYPRLAND_INSTANCE_SIGNATURE=$sig hyprctl eval "hl.exec_cmd('$1', { workspace = '$2 silent' })" >/dev/null; }
open_app() { run "$T/bin/$1 --app-id=$1" "$2" && wait_for 15 "$1" has_window "$1"; }
window_pid() { window "$1" | cut -d' ' -f1; }

cat >"$conf/hyprland.lua" <<LUA
hl.config({ misc = { disable_hyprland_logo = true }, animations = { enabled = false } })
require("lib.extra")
LUA
echo 'extra = 1' >"$conf/lib/extra.lua"
# the autostart example, with a function that writes a line and starts an app in the case about apps
{
	echo 'local function autostart()'
	echo "	local file = io.open('$HOME/sessions', 'a') file:write('start\\n') file:close()"
	[ "$name" = apps ] && echo "	hl.exec_cmd('$T/bin/hr-two --app-id=hr-two')"
	echo 'end'
	sed '/^local function autostart/,/^end/d' "$here/data/autostart.lua"
} >"$conf/lib/start.lua"
echo 'require("lib.start")' >>"$conf/hyprland.lua"

printf '#!/bin/sh\nprintf "%%s\\n" "$@" >"%s/told.$$"\nexit $(cat "%s/told-exit" 2>/dev/null || echo 0)\n' "$T" "$T" >"$T/bin/notify-send"
chmod +x "$T/bin/notify-send"
PATH=$T/bin:$PATH
case $name in
loader) # a dialog that was closed at once
	printf '#!/bin/sh\n' >"$T/bin/hyprland-dialog"
	chmod +x "$T/bin/hyprland-dialog"
	;;
nodialog)
	mkdir "$T/all" && ln -s /usr/bin/* "$T/all" && rm "$T/all/hyprland-dialog"
	PATH=$T/bin:$T/all
	;;
esac
# apps are told apart by their executable, so these are nobody else's
for app in hr-one hr-two hr-stranger; do
	cp /usr/bin/foot "$T/bin/$app"
	[ $app = hr-stranger ] || printf '[Desktop Entry]\nType=Application\nName=%s\nExec=%s --app-id=%s %%U\n' \
		$app "$T/bin/$app" $app >"$HOME/.local/share/applications/$app.desktop"
done
[[ $name = alone || $name = startup ]] && echo 'stable_secs = 8' >"$HOME/.config/hypr-recover/config.toml"

kwin_wayland --virtual --width 800 --height 600 --no-lockscreen --no-global-shortcuts --socket parent >"$T/kwin.log" 2>&1 &
parent=$!
wait_for 15 "the kwin to draw into" test -S "$T/parent"
WAYLAND_DISPLAY=$T/parent start-hyprland >"$T/hyprland.log" 2>&1 &
wm=$!
wait_for 20 "Hyprland" newer
"$BIN" daemon 2>"$T/service.log" &
service=$!
wait_for 5 "the service" logged 'watching Hyprland'
wait_for 5 "the first session start" test -s "$HOME/sessions"

case $name in
dialog) # the usual way out, and nothing happens twice
	normal || fail "the normal config does not run"
	crash
	wait_for 15 "the recovery" logged 'normal config loaded'
	normal || fail "still in safe mode"
	sleep 1
	[ -z "$(dialog)" ] || fail "the dialog is still open"
	grep -q 'written by hypr-recover' "$T/hypr/$sig/recoverycfg.lua" && fail "it did not use the dialog"
	expect "session starts" "$(sessions)" 2
	status | grep -q 'normal config, back from a crash' || fail "$(status)"
	# a service that starts now finds everything done
	kill "$service"; wait "$service" 2>/dev/null
	"$BIN" daemon 2>"$T/service.log" &
	service=$!
	wait_for 5 "the service" logged 'watching Hyprland'
	logged 'attempt' && fail "it recovered a second time"
	"$BIN" daemon 2>/dev/null && fail "two services at once"
	expect "session starts" "$(sessions)" 2
	expect "answer" "$("$BIN")" "Hyprland already runs the normal config."
	expect "notifications" "$(told_times)" 0
	;;
loader) # no dialog to answer
	crash
	wait_for 25 "the recovery" logged 'normal config loaded'
	normal || fail "still in safe mode"
	grep -q 'written by hypr-recover' "$T/hypr/$sig/recoverycfg.lua" || fail "where did the dialog come from"
	sleep 1
	expect "session starts" "$(sessions)" 2
	expect "module" "$(lua 'return extra')" 1
	;;
broken) # five attempts, one notification, and by hand once the config is right
	echo 'extra = = 1' >"$conf/lib/extra.lua"
	crash
	wait_for 45 "the end of the attempts" logged 'Hyprland recovery failed'
	sleep 7
	expect "attempts" "$(grep -c 'attempt . of 5' "$T/service.log")" 5
	expect "notifications" "$(told_times)" 1
	told | grep -q 'lib/extra.lua:1:' || fail "the notification does not name the mistake: $(told)"
	safe || fail "a broken config was loaded"
	status | grep -q 'given up on' || fail "$(status)"
	"$BIN" && fail "a broken config was accepted"
	echo 'extra = 2' >"$conf/lib/extra.lua"
	expect "answer" "$("$BIN")" "Normal config loaded."
	normal || fail "still in safe mode"
	expect "module" "$(lua 'return extra')" 2
	status | grep -q '0 of 5' || fail "$(status)"
	# and the service is back at work
	crash
	wait_for 15 "another recovery" logged 'normal config loaded'
	;;
button) # given up on, then the user presses the button in the dialog
	echo 'extra = = 1' >"$conf/lib/extra.lua"
	crash
	wait_for 45 "the end of the attempts" logged 'Hyprland recovery failed'
	echo 'extra = 2' >"$conf/lib/extra.lua"
	press=$(dialog)
	[ -n "$press" ] || fail "the dialog is not there any more"
	printf 'Load config' >"/proc/$press/fd/1" && kill "$press"
	wait_for 5 "the service to notice" logged 'somebody else recovered'
	normal || fail "still in safe mode"
	status | grep -q '0 of 5' || fail "$(status)"
	crash
	wait_for 15 "another recovery" logged 'normal config loaded'
	;;
loop) # Hyprland crashes after every recovery; nobody takes notifications
	echo 1 >"$T/told-exit"
	crash
	for n in 1 2 3 4 5; do
		wait_for 15 "recovery $n" logged 'normal config loaded' $n
		crash
	done
	wait_for 15 "the end of the attempts" logged 'Hyprland recovery failed'
	sleep 6
	expect "attempts" "$(grep -c 'attempt . of 5' "$T/service.log")" 5
	expect "notifications" "$(told_times)" 1
	logged 'notification' && fail "Hyprland did not show the notification either"
	safe || fail "it did not stop"
	crash
	sleep 3
	expect "attempts after another crash" "$(grep -c 'attempt . of 5' "$T/service.log")" 5
	expect "notifications after another crash" "$(told_times)" 1
	;;
nodialog) # without the program for the dialog safe mode itself crashes, again and again
	crash
	wait_for 40 "the end of the attempts" logged 'Hyprland recovery failed'
	sleep 5
	expect "attempts" "$(grep -c 'attempt . of 5' "$T/service.log")" 5
	expect "notifications" "$(told_times)" 1
	;;
apps) # what was open comes back once, where it was
	open_app hr-one 3
	open_app hr-stranger 4
	wait_for 5 "the app in the autostart" has_window hr-two
	status | grep -q 'hr-one, hr-two$' || fail "$(status)"
	crash
	wait_for 25 "the app" has_window hr-one
	expect "workspace" "$(window hr-one | cut -d' ' -f2)" 3
	sleep 2
	expect "windows of the app" "$(window hr-one | wc -l)" 1
	expect "windows of the app in the autostart" "$(window hr-two | wc -l)" 1
	no_window hr-stranger || fail "a window without a desktop entry came back"
	# the second crash in a row may be the fault of an app
	crash
	wait_for 15 "the second recovery" logged 'normal config loaded' 2
	sleep 8
	no_window hr-one || fail "apps were started although Hyprland crashed again"
	;;
alone) # an app crashes while Hyprland runs
	open_app hr-one 3
	kill -SEGV "$(window_pid hr-one)"
	wait_for 5 "a word about the short run" logged 'hr-one crashed after only'
	no_window hr-one || fail "it was started after a short run"
	open_app hr-one 3
	sleep 8
	for n in 1 2 3 4 5; do
		kill -SEGV "$(window_pid hr-one)"
		wait_for 10 "start $n" logged 'started hr-one on workspace 3' $n
		wait_for 10 "window $n" has_window hr-one
		expect "workspace" "$(window hr-one | cut -d' ' -f2)" 3
		sleep 0.2
	done
	kill -SEGV "$(window_pid hr-one)"
	wait_for 10 "the end of the attempts" logged 'hr-one keeps crashing'
	sleep 3
	no_window hr-one || fail "it did not stop"
	expect "notifications" "$(told_times)" 1
	# closing and killing are no crashes, nor is a crash after its window was closed
	open_app hr-one 3
	open_app hr-two 4
	open_app hr-stranger 4
	sleep 8
	kill -TERM "$(window_pid hr-one)"
	kill -KILL "$(window_pid hr-two)"
	kill -SEGV "$(window_pid hr-stranger)"
	sleep 4
	no_window hr-one || fail "it came back after SIGTERM"
	no_window hr-two || fail "it came back after SIGKILL"
	no_window hr-stranger || fail "a window without a desktop entry came back"
	normal || fail "Hyprland did not survive the test"
	;;
startup) # an app that does not come up again
	open_app hr-one 3
	sleep 8
	crashing=$(window_pid hr-one)
	rm "$T/bin/hr-one" && cp /usr/bin/false "$T/bin/hr-one"
	kill -SEGV "$crashing"
	wait_for 75 "the end of the attempts" logged 'hr-one keeps crashing'
	expect "starts" "$(grep -c 'started hr-one' "$T/service.log")" 5
	expect "notifications" "$(told_times)" 1
	;;
locked) # a session that was locked stays locked
	cp /usr/share/hypr/hyprlock.conf "$conf/"
	run hyprlock 1
	locked() { [ "$(HYPRLAND_INSTANCE_SIGNATURE=$sig hyprctl locked)" = true ]; }
	wait_for 10 "the lock screen" locked
	crash
	locked || fail "Hyprland itself came back unlocked"
	wait_for 25 "the recovery" logged 'normal config loaded'
	normal || fail "still in safe mode"
	sleep 2
	locked || fail "the recovery unlocked the session"
	;;
*) fail "no such case" ;;
esac
