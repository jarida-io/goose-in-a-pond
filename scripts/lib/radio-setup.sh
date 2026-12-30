#!/usr/bin/env bash
# The radios of a Linux pond: Bluetooth audio and the Wi-Fi country. What `giap.sh doctor` says
# about them, and what `giap.sh radios` sets up. Sourced by giap.sh and radio-setup.test.sh.
#
# Bluetooth audio. A phone plays through the pond, and the pond plays through speakers and
# headsets, only when PulseAudio has its Bluetooth modules and bluetoothd runs its audio plugins.
# Neither is true on a stock Jetson: pulseaudio-module-bluetooth is not installed, and NVIDIA's
# drop-in (nv-bluetooth-service.conf) starts bluetoothd with `--noplugin=audio,a2dp,avrcp`. Ours
# starts it plainly and sorts after NVIDIA's, so it wins. PulseAudio's default.pa already loads
# module-bluetooth-policy and module-bluetooth-discover `.ifexists`, so once the package is in, every
# PulseAudio start loads them; setup also loads them into the running one.
#
# Wi-Fi country. With no country set the radio uses the world domain, which scans 5 GHz channels
# passively or not at all, so a scan from the pond lists few networks and no 5 GHz ones. Setup
# takes the country from the pond's timezone (zone.tab), sets it for the kernel and for Realtek's
# own driver (which keeps its own regulatory table). A radio that follows the kernel takes it at
# once; Realtek's reads its country only when it loads, so it takes it at the next boot. The driver
# is never reloaded here: that would drop the Wi-Fi the pond is reached over.
#
# RADIO_ROOT stands in for / in tests, and makes the privileged steps run without sudo.

RADIO_BT_PACKAGE="pulseaudio-module-bluetooth"
RADIO_BT_DROPIN_NAME="pond-audio.conf"
RADIO_WIFI_DROPIN_NAME="50-giap-wifi-country.conf"
# Realtek drivers that keep their own regulatory table and take rtw_country_code.
RADIO_REALTEK_MODULES="rtl8822ce rtl88x2ce 88x2bu rtl8821ce"

radio_as_root() {
  if [ -n "${RADIO_ROOT:-}" ] || [ "$(id -u)" = 0 ]; then "$@"; else sudo "$@"; fi
}

radio_bt_dropin_path() {
  printf '%s/etc/systemd/system/bluetooth.service.d/%s\n' "${RADIO_ROOT:-}" "$RADIO_BT_DROPIN_NAME"
}

radio_bt_dropin_text() {
  printf '%s\n' \
    "# Written by: bash scripts/giap.sh radios" \
    "# Starts bluetoothd with its audio plugins, which NVIDIA's drop-in turns off, so phones can" \
    "# play through the pond and the pond through Bluetooth speakers and headsets." \
    "[Service]" \
    "ExecStart=" \
    "ExecStart=$(radio_bluetoothd_path)"
}

radio_bluetoothd_path() {
  local p
  for p in /usr/lib/bluetooth/bluetoothd /usr/libexec/bluetooth/bluetoothd; do
    [ -x "${RADIO_ROOT:-}$p" ] && { printf '%s\n' "$p"; return 0; }
  done
  printf '%s\n' /usr/lib/bluetooth/bluetoothd
}

# present | absent | other (a drop-in of that name that says something else)
radio_bt_dropin_state() {
  local path
  path="$(radio_bt_dropin_path)"
  [ -f "$path" ] || { echo absent; return 0; }
  if grep -q '^ExecStart=/.*bluetoothd *$' "$path" && grep -q '^ExecStart= *$' "$path"; then echo present; else echo other; fi
}

radio_bt_package_installed() {
  dpkg -s "$RADIO_BT_PACKAGE" 2>/dev/null | grep -q '^Status: install ok installed'
}

# True when PipeWire is this host's sound server. It carries Bluetooth audio itself, and apt would
# remove its ALSA side to install RADIO_BT_PACKAGE. As root no server answers, so the package tells.
radio_sound_is_pipewire() {
  local server
  server="$(pactl info 2>/dev/null | sed -n 's/^Server Name: //p')"
  case "$server" in
    *PipeWire*) return 0 ;;
    "") dpkg -s pipewire-pulse 2>/dev/null | grep -q '^Status: install ok installed' ;;
    *) return 1 ;;
  esac
}

# True when the running PulseAudio has a Bluetooth module loaded.
radio_bt_modules_loaded() {
  pactl list short modules 2>/dev/null | grep -q 'module-bluetooth-discover\|module-bluez5-discover'
}

# The two-letter country for a timezone, from zone.tab; nothing when it has none.
radio_country_for_timezone() { # $1 = timezone
  local tab="${RADIO_ROOT:-}/usr/share/zoneinfo/zone.tab"
  [ -n "$1" ] && [ -f "$tab" ] || return 0
  awk -v tz="$1" '$1 !~ /^#/ && $3 == tz { print $1; exit }' "$tab"
}

radio_timezone() {
  if [ -n "${RADIO_TIMEZONE:-}" ]; then printf '%s\n' "$RADIO_TIMEZONE"; return 0; fi
  timedatectl show -p Timezone --value 2>/dev/null || true
}

# The country the radio uses now; 00 is the world domain. A driver that manages its own regulatory
# table (Realtek's) gets its own `phy#N` section after the global one, and that is what it obeys,
# so the last country line wins: the global one alone said KE while the radio still scanned as 00.
radio_current_country() {
  iw reg get 2>/dev/null | awk '/^country/ { sub(":", "", $2); c = $2 } END { if (c != "") print c }'
}

# The country a loaded Realtek driver was given at load, from its module parameter; nothing if none.
radio_driver_country_param() { # $1 = module
  [ -n "$1" ] || return 0
  cat "${RADIO_ROOT:-}/sys/module/$1/parameters/rtw_country_code" 2>/dev/null || true
}

# The loaded Realtek driver that takes rtw_country_code, if any.
radio_realtek_module() {
  local m
  for m in $RADIO_REALTEK_MODULES; do
    if lsmod 2>/dev/null | awk '{print $1}' | grep -qx "$m"; then printf '%s\n' "$m"; return 0; fi
  done
}

radio_wifi_dropin_path() {
  printf '%s/etc/modprobe.d/%s\n' "${RADIO_ROOT:-}" "$RADIO_WIFI_DROPIN_NAME"
}

radio_wifi_dropin_text() { # $1 = country, $2 = Realtek module or empty
  printf '%s\n' \
    "# Written by: bash scripts/giap.sh radios" \
    "# The Wi-Fi country, from the pond's timezone, so scans see every channel the country allows." \
    "options cfg80211 ieee80211_regdom=$1"
  [ -n "$2" ] && printf 'options %s rtw_country_code=%s\n' "$2" "$1"
  return 0
}

# Doctor lines. Sets RADIO_DOCTOR_WARN and RADIO_DOCTOR_UNK for the caller's tally.
radio_doctor() {
  RADIO_DOCTOR_WARN=0; RADIO_DOCTOR_UNK=0
  if command -v bluetoothctl >/dev/null 2>&1; then
    if radio_sound_is_pipewire; then ok "PipeWire is the sound server; it carries Bluetooth audio itself"
    elif radio_bt_package_installed; then ok "PulseAudio's Bluetooth modules are installed ($RADIO_BT_PACKAGE)"
    else
      warn "PulseAudio's Bluetooth modules are not installed: phones cannot play through the pond"
      note "fix: bash scripts/giap.sh radios   (sudo)"
      RADIO_DOCTOR_WARN=$((RADIO_DOCTOR_WARN + 1))
    fi
    case "$(radio_bt_dropin_state)" in
      present) ok "bluetoothd runs with its audio plugins ($(radio_bt_dropin_path))" ;;
      *) if pgrep -a bluetoothd 2>/dev/null | grep -q 'noplugin=.*a2dp'; then
           warn "bluetoothd runs without its audio plugins (--noplugin=...a2dp): no Bluetooth audio"
           note "fix: bash scripts/giap.sh radios   (sudo)"
           RADIO_DOCTOR_WARN=$((RADIO_DOCTOR_WARN + 1))
         else
           ok "bluetoothd runs with its audio plugins"
         fi ;;
    esac
    if command -v pactl >/dev/null 2>&1 && ! radio_sound_is_pipewire; then
      if radio_bt_modules_loaded; then ok "PulseAudio has its Bluetooth modules loaded"
      else
        warn "PulseAudio has no Bluetooth module loaded"
        note "fix: bash scripts/giap.sh radios"
        RADIO_DOCTOR_WARN=$((RADIO_DOCTOR_WARN + 1))
      fi
    fi
  fi
  if command -v iw >/dev/null 2>&1; then
    local current wanted
    current="$(radio_current_country)"
    wanted="$(radio_country_for_timezone "$(radio_timezone)")"
    if [ -z "$current" ]; then
      unk "iw did not say which Wi-Fi country is set"
      RADIO_DOCTOR_UNK=$((RADIO_DOCTOR_UNK + 1))
    elif [ "$current" = 00 ] && [ -n "$wanted" ] \
        && [ "$(radio_driver_country_param "$(radio_realtek_module)")" = "$wanted" ]; then
      # Given the country at load and still on the world domain: this driver build ignores it
      # (the Jetson's NVIDIA-built rtl8822ce does). Nothing the household can run changes it.
      note "the Wi-Fi driver was given $wanted but keeps the world domain: this driver build ignores its country"
      note "scans still work; some 5 GHz channels are only scanned passively"
    elif [ "$current" = 00 ]; then
      warn "no Wi-Fi country is set: scans miss 5 GHz networks and many others"
      [ -n "$wanted" ] && note "the timezone says $wanted; fix: bash scripts/giap.sh radios   (sudo)"
      RADIO_DOCTOR_WARN=$((RADIO_DOCTOR_WARN + 1))
    elif [ -n "$wanted" ] && [ "$current" != "$wanted" ]; then
      warn "the Wi-Fi country is $current, but the timezone says $wanted"
      note "fix: bash scripts/giap.sh radios   (sudo)"
      RADIO_DOCTOR_WARN=$((RADIO_DOCTOR_WARN + 1))
    else
      ok "Wi-Fi country: $current"
    fi
  fi
}

# Bluetooth audio: package, drop-in, modules. Idempotent; honours DRY_RUN.
radio_install_bluetooth() {
  local path work rc=0
  if ! command -v bluetoothctl >/dev/null 2>&1; then
    info "no Bluetooth on this host; skipping Bluetooth audio"
    return 0
  fi
  if radio_sound_is_pipewire; then ok "PipeWire is the sound server; it carries Bluetooth audio itself"
  elif radio_bt_package_installed; then ok "$RADIO_BT_PACKAGE already installed"
  elif [ "${DRY_RUN:-false}" = true ]; then info "would run: apt-get install -y $RADIO_BT_PACKAGE"
  else
    info "installing $RADIO_BT_PACKAGE (sudo)"
    if radio_as_root apt-get install -y "$RADIO_BT_PACKAGE"; then ok "$RADIO_BT_PACKAGE installed"
    else warn "could not install $RADIO_BT_PACKAGE"; rc=1; fi
  fi

  path="$(radio_bt_dropin_path)"
  if [ "$(radio_bt_dropin_state)" = present ]; then ok "bluetoothd already runs with its audio plugins ($path)"
  elif [ "${DRY_RUN:-false}" = true ]; then
    info "would write $path:"; radio_bt_dropin_text | sed 's/^/          /'
    info "would run: systemctl daemon-reload && systemctl restart bluetooth"
  else
    info "writing $path and restarting bluetooth (sudo)"
    work="$(mktemp "${TMPDIR:-/tmp}/giap-bt.XXXXXX")" || return 1
    radio_bt_dropin_text > "$work"
    if radio_as_root mkdir -p "$(dirname "$path")" && radio_as_root cp "$work" "$path" \
        && radio_as_root chmod 0644 "$path" && radio_as_root systemctl daemon-reload \
        && radio_as_root systemctl restart bluetooth; then
      ok "bluetoothd restarted with its audio plugins"
    else
      warn "could not set up $path"; rc=1
    fi
    rm -f "$work"
  fi

  if command -v pactl >/dev/null 2>&1 && ! radio_sound_is_pipewire && ! radio_bt_modules_loaded; then
    if [ "${DRY_RUN:-false}" = true ]; then info "would load module-bluetooth-policy and module-bluetooth-discover into PulseAudio"
    elif pactl load-module module-bluetooth-policy >/dev/null 2>&1 && pactl load-module module-bluetooth-discover >/dev/null 2>&1; then
      ok "PulseAudio's Bluetooth modules loaded (default.pa loads them at every start from now on)"
    else
      warn "PulseAudio did not load its Bluetooth modules; they load at its next start"; rc=1
    fi
  fi
  return "$rc"
}

# Wi-Fi country: modprobe options for every boot, and the running radio where it follows. Idempotent;
# honours DRY_RUN. $1 overrides the country the timezone gives.
radio_install_wifi_country() {
  local country module path work rc=0
  command -v iw >/dev/null 2>&1 || { info "iw is not installed; skipping the Wi-Fi country"; return 0; }
  country="${1:-$(radio_country_for_timezone "$(radio_timezone)")}"
  if [ -z "$country" ]; then
    warn "the timezone ($(radio_timezone)) names no country; set one with: giap.sh radios <XX>"
    return 1
  fi
  module="$(radio_realtek_module)"
  path="$(radio_wifi_dropin_path)"
  if [ -f "$path" ] && [ "$(cat "$path")" = "$(radio_wifi_dropin_text "$country" "$module")" ]; then
    ok "Wi-Fi country $country set for every boot ($path)"
  elif [ "${DRY_RUN:-false}" = true ]; then
    info "would write $path:"; radio_wifi_dropin_text "$country" "$module" | sed 's/^/          /'
  else
    work="$(mktemp "${TMPDIR:-/tmp}/giap-wifi.XXXXXX")" || return 1
    radio_wifi_dropin_text "$country" "$module" > "$work"
    if radio_as_root mkdir -p "$(dirname "$path")" && radio_as_root cp "$work" "$path" && radio_as_root chmod 0644 "$path"; then
      ok "Wi-Fi country $country set for every boot ($path)"
    else
      warn "could not write $path"; rc=1
    fi
    rm -f "$work"
  fi

  [ "$(radio_current_country)" = "$country" ] && { ok "the radio already uses $country"; return "$rc"; }
  if [ "${DRY_RUN:-false}" = true ]; then info "would run: iw reg set $country"; return "$rc"; fi
  radio_as_root iw reg set "$country" || { warn "iw reg set $country failed"; rc=1; }
  if [ "$(radio_current_country)" = "$country" ]; then
    ok "Wi-Fi country $country applied; a scan from the pond now sees what the country allows"
  else
    # Realtek's driver keeps its own table and reads its country only when it loads; writing its
    # proc file is accepted and ignored while it is connected. Reloading it would drop the Wi-Fi
    # the pond is reached over, so this waits for the next boot.
    warn "the Wi-Fi driver keeps its own country table and takes $country only when it loads"
    note "it uses $country from the next reboot; until then scans stay on the world domain"
  fi
  return "$rc"
}
