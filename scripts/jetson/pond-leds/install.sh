#!/bin/sh
# Lets header pins 38 and 40 drive LEDs: the board boots them with their output stage off
# (tristate), so a GPIO set high puts out no voltage. Compiles pond-leds-38-40.dts, adds a boot
# entry "pondleds" (the current default plus this overlay) and makes it the default. The old
# default stays in the boot menu; see README.md to undo.
#
#   sudo scripts/jetson/pond-leds/install.sh
#
# POND_LEDS_DTB  the board's device tree in /boot/dtb (default: the Orin Nano Super's)
# POND_LEDS_BOOT where /boot is mounted (default: /boot; another directory for a dry run)
set -eu

HERE=$(dirname "$0")
BOOT=${POND_LEDS_BOOT:-/boot}
DTB=${POND_LEDS_DTB:-kernel_tegra234-p3768-0000+p3767-0005-nv-super.dtb}
DTBO=pond-leds-38-40.dtbo
CONF=$BOOT/extlinux/extlinux.conf

[ "$(id -u)" = 0 ] || { echo "run with sudo" >&2; exit 1; }
[ -f "$BOOT/dtb/$DTB" ] || { echo "missing $BOOT/dtb/$DTB: set POND_LEDS_DTB to this board's" >&2; exit 1; }
command -v dtc >/dev/null || { echo "dtc is missing: sudo apt install device-tree-compiler" >&2; exit 1; }
if grep -q '^LABEL pondleds' "$CONF"; then echo "already installed"; exit 0; fi

# One setting of the entry the board boots now, or nothing.
booted() {
  awk -v key="$1" '
    $1 == "DEFAULT" { want = $2 }
    $1 == "LABEL" { if (want == "") want = $2; on = ($2 == want) }
    on && $1 == key { sub(/^[ \t]*[^ \t]+[ \t]+/, ""); print; exit }
  ' "$CONF"
}

APPEND=$(booted APPEND)
[ -n "$APPEND" ] || { echo "no APPEND line in the default entry of $CONF" >&2; exit 1; }
LINUX=$(booted LINUX)
FDT=$(booted FDT)
INITRD=$(booted INITRD)
OVERLAYS=$(booted OVERLAYS)

dtc -q -@ -I dts -O dtb -o "$BOOT/$DTBO" "$HERE/pond-leds-38-40.dts"
cp "$CONF" "$CONF.before-pondleds"

# The bootloader reads these paths, so they name /boot whatever BOOT is.
cat >>"$CONF" <<EOF

LABEL pondleds
      MENU LABEL primary kernel + LEDs on pins 38/40
      LINUX ${LINUX:-/boot/Image}
      FDT ${FDT:-/boot/dtb/$DTB}
      INITRD ${INITRD:-/boot/initrd}
      APPEND $APPEND
      OVERLAYS ${OVERLAYS:+$OVERLAYS,}/boot/$DTBO
EOF
sed -i 's/^DEFAULT .*/DEFAULT pondleds/' "$CONF"

echo "installed; reboot to apply. Backup at $CONF.before-pondleds"
