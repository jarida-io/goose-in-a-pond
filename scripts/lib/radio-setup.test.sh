#!/usr/bin/env bash
# Tests for radio-setup.sh. Run: bash scripts/lib/radio-setup.test.sh   (also under /bin/bash 3.2)
#
# No root, no radios. Each test gets a scratch RADIO_ROOT standing in for / and fakes of iw,
# lsmod, dpkg, pactl, pgrep, systemctl, apt-get and bluetoothctl first on PATH; every fake call
# is logged to $W/calls, so a test reads what setup asked the host to do.
set -u

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
SCRATCH="$(mktemp -d "${TMPDIR:-/tmp}/radio-setup-test.XXXXXX")" && [ -d "$SCRATCH" ] || { echo "mktemp failed" >&2; exit 1; }
SCRATCH="$(cd "$SCRATCH" && pwd)" || exit 1
trap 'rm -rf "$SCRATCH"' EXIT

ORIG_PATH="$PATH"
PASSED=0; FAILED=0
t() {
  local name="$1" fn="$2" out rc
  out="$( ( "$fn" ) 2>&1 )"; rc=$?
  if [ "$rc" -eq 0 ]; then PASSED=$((PASSED + 1))
  else
    FAILED=$((FAILED + 1)); printf 'FAIL: %s\n' "$name"
    [ -n "$out" ] && printf '%s\n' "$out" | sed 's/^/      /'
  fi
}
eq()       { [ "$1" = "$2" ] || { printf 'expected [%s] got [%s]\n' "$2" "$1"; return 1; }; }
contains() { case "$1" in *"$2"*) return 0 ;; *) printf 'expected to contain [%s] in [%s]\n' "$2" "$1"; return 1 ;; esac; }
lacks()    { case "$1" in *"$2"*) printf 'expected NOT to contain [%s] in [%s]\n' "$2" "$1"; return 1 ;; *) return 0 ;; esac; }

ok()   { printf 'OK %s\n' "$*"; }
warn() { printf 'WARN %s\n' "$*"; }
unk()  { printf 'UNK %s\n' "$*"; }
info() { printf 'INFO %s\n' "$*"; }
note() { printf 'NOTE %s\n' "$*"; }

fake() { # fake <name> <body>: a script on PATH that logs its call
  printf '#!/bin/sh\necho "%s $*" >> "%s/calls"\n%s\n' "$1" "$W" "$2" > "$W/bin/$1"
  chmod +x "$W/bin/$1"
}

# host <country now> <loaded module> <bt package installed yes|no>
host() {
  W="$SCRATCH/w.$RANDOM$RANDOM"; mkdir -p "$W/root/usr/share/zoneinfo" "$W/bin"
  : > "$W/calls"
  export PATH="$W/bin:$ORIG_PATH" RADIO_ROOT="$W/root" RADIO_TIMEZONE="Africa/Nairobi"
  unset DRY_RUN
  printf '# comment\nKE\t-0117+03649\tAfrica/Nairobi\nDE\t+5230+01322\tEurope/Berlin\n' \
    > "$W/root/usr/share/zoneinfo/zone.tab"
  fake iw "case \"\$1 \$2\" in 'reg get') printf 'global\ncountry $1: DFS-UNSET\n' ;; esac"
  fake lsmod "printf 'Module Size Used\n$2 3272704 0\ncfg80211 765952 1\n'"
  if [ "$3" = yes ]; then fake dpkg "echo 'Status: install ok installed'"; else fake dpkg "exit 1"; fi
  fake pactl "case \"\$*\" in info) echo 'Server Name: pulseaudio' ;; 'list short modules') echo '25 module-bluetooth-policy' ;; esac"
  fake pgrep "echo '123 /usr/lib/bluetooth/bluetoothd -d --noplugin=audio,a2dp,avrcp'"
  fake systemctl ""
  fake apt-get ""
  fake bluetoothctl ""
}

. "$HERE/radio-setup.sh"

test_country_comes_from_the_timezone() {
  host 00 rtl8822ce yes
  eq "$(radio_country_for_timezone Africa/Nairobi)" KE
  eq "$(radio_country_for_timezone Europe/Berlin)" DE
  eq "$(radio_country_for_timezone Nowhere/Atall)" ""
}

test_the_realtek_driver_gets_the_country_too() {
  host 00 rtl8822ce yes
  local text; text="$(radio_wifi_dropin_text KE rtl8822ce)"
  contains "$text" "options cfg80211 ieee80211_regdom=KE"
  contains "$text" "options rtl8822ce rtw_country_code=KE"
  lacks "$(radio_wifi_dropin_text KE "")" "rtw_country_code"
}

test_setup_writes_the_country_and_applies_it_without_a_reload() {
  host 00 rtl8822ce yes
  radio_install_wifi_country >/dev/null || return 1
  contains "$(cat "$(radio_wifi_dropin_path)")" "rtw_country_code=KE"
  contains "$(cat "$W/calls")" "iw reg set KE"
  lacks "$(cat "$W/calls")" "modprobe"
}

test_a_driver_that_waits_for_a_reboot_is_said_to() {
  host 00 rtl8822ce yes
  local out; out="$(radio_install_wifi_country)"
  contains "$out" "takes KE only when it loads"
  lacks "$out" "OK Wi-Fi country KE applied"
}

test_a_country_already_set_is_left_as_it_is() {
  host KE rtl8822ce yes
  radio_install_wifi_country >/dev/null || return 1
  lacks "$(cat "$W/calls")" "iw reg set"
}

test_dry_run_changes_nothing() {
  host 00 rtl8822ce no
  DRY_RUN=true radio_install_wifi_country >/dev/null
  DRY_RUN=true radio_install_bluetooth >/dev/null
  [ ! -e "$(radio_wifi_dropin_path)" ] || { echo "wrote the modprobe file in a dry run"; return 1; }
  [ ! -e "$(radio_bt_dropin_path)" ] || { echo "wrote the bluetooth drop-in in a dry run"; return 1; }
  lacks "$(cat "$W/calls")" "apt-get"
}

test_bluetooth_setup_installs_writes_and_restarts() {
  host KE rtl8822ce no
  radio_install_bluetooth >/dev/null
  contains "$(cat "$W/calls")" "apt-get install -y pulseaudio-module-bluetooth"
  eq "$(radio_bt_dropin_state)" present
  contains "$(cat "$W/calls")" "systemctl restart bluetooth"
  contains "$(cat "$(radio_bt_dropin_path)")" "ExecStart="
}

test_a_pipewire_host_keeps_its_sound_server() {
  host KE rtl8822ce no
  fake pactl "case \"\$*\" in info) echo 'Server Name: PulseAudio (on PipeWire 1.0.5)' ;; esac"
  radio_install_bluetooth >/dev/null || return 1
  lacks "$(cat "$W/calls")" "apt-get" || return 1
  lacks "$(cat "$W/calls")" "load-module" || return 1
  lacks "$(radio_doctor)" "WARN PulseAudio" || return 1
}

test_pipewire_is_known_by_its_package_when_no_server_answers() {
  host KE rtl8822ce no
  fake pactl "exit 1"
  fake dpkg "[ \"\$2\" = pipewire-pulse ] && echo 'Status: install ok installed'"
  radio_install_bluetooth >/dev/null || return 1
  lacks "$(cat "$W/calls")" "apt-get"
}

test_a_hand_written_dropin_that_does_the_same_counts() {
  host KE rtl8822ce yes
  mkdir -p "$(dirname "$(radio_bt_dropin_path)")"
  printf '[Service]\nExecStart=\nExecStart=/usr/lib/bluetooth/bluetoothd\n' > "$(radio_bt_dropin_path)"
  eq "$(radio_bt_dropin_state)" present
}

test_doctor_warns_on_the_world_domain_and_missing_audio() {
  host 00 rtl8822ce no
  local out; out="$(radio_doctor)"
  contains "$out" "WARN no Wi-Fi country is set"
  contains "$out" "the timezone says KE"
  contains "$out" "WARN PulseAudio's Bluetooth modules are not installed"
  contains "$out" "WARN bluetoothd runs without its audio plugins"
}

test_a_self_managed_radio_still_on_the_world_domain_is_caught() {
  host KE rtl8822ce yes
  fake iw "case \"\$1 \$2\" in 'reg get') printf 'global\ncountry KE: DFS-ETSI\n\nphy#0 (self-managed)\ncountry 00: DFS-UNSET\n' ;; esac"
  eq "$(radio_current_country)" 00
  contains "$(radio_doctor)" "WARN no Wi-Fi country is set"
}

test_a_driver_that_ignores_its_country_is_a_note_not_a_warning() {
  host 00 rtl8822ce yes
  mkdir -p "$W/root/sys/module/rtl8822ce/parameters" "$(dirname "$(radio_bt_dropin_path)")"
  echo KE > "$W/root/sys/module/rtl8822ce/parameters/rtw_country_code"
  radio_bt_dropin_text > "$(radio_bt_dropin_path)"
  local out; out="$(radio_doctor)"
  lacks "$out" "WARN"
  contains "$out" "this driver build ignores its country"
}

test_doctor_is_quiet_on_a_set_up_pond() {
  host KE rtl8822ce yes
  mkdir -p "$(dirname "$(radio_bt_dropin_path)")"
  radio_bt_dropin_text > "$(radio_bt_dropin_path)"
  local out; out="$(radio_doctor)"
  lacks "$out" "WARN"
  contains "$out" "OK Wi-Fi country: KE"
}

t "the country comes from the timezone" test_country_comes_from_the_timezone
t "the Realtek driver gets the country too" test_the_realtek_driver_gets_the_country_too
t "setup writes the country and applies it without a reload" test_setup_writes_the_country_and_applies_it_without_a_reload
t "a driver that waits for a reboot is said to" test_a_driver_that_waits_for_a_reboot_is_said_to
t "a country already set is left as it is" test_a_country_already_set_is_left_as_it_is
t "a dry run changes nothing" test_dry_run_changes_nothing
t "Bluetooth setup installs, writes and restarts" test_bluetooth_setup_installs_writes_and_restarts
t "a PipeWire host keeps its sound server" test_a_pipewire_host_keeps_its_sound_server
t "PipeWire is known by its package when no server answers" test_pipewire_is_known_by_its_package_when_no_server_answers
t "a hand-written drop-in that does the same counts" test_a_hand_written_dropin_that_does_the_same_counts
t "doctor warns on the world domain and missing audio" test_doctor_warns_on_the_world_domain_and_missing_audio
t "a self-managed radio still on the world domain is caught" test_a_self_managed_radio_still_on_the_world_domain_is_caught
t "a driver that ignores its country is a note, not a warning" test_a_driver_that_ignores_its_country_is_a_note_not_a_warning
t "doctor is quiet on a set-up pond" test_doctor_is_quiet_on_a_set_up_pond

printf '%s passed, %s failed\n' "$PASSED" "$FAILED"
[ "$FAILED" -eq 0 ]
