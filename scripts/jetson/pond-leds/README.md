# LEDs on header pins 38 and 40

The Orin Nano boots header pins 38 (GPIO PI.01) and 40 (GPIO PI.00) with their output stage off
(`tristate=1`). Linux can set either one high, but no voltage reaches the pin, so an LED wired to it
stays dark while the same LED lights on pin 1. `pond-leds-38-40.dts` turns the output stage on for
both pins at boot. Nothing else claims them: the pinmux shows them unclaimed, so Jetson-IO has
nothing to change.

## Install

```bash
sudo scripts/jetson/pond-leds/install.sh
sudo reboot
```

The script compiles the overlay into `/boot/pond-leds-38-40.dtbo`, backs up
`/boot/extlinux/extlinux.conf` to `extlinux.conf.before-pondleds`, and adds a boot entry `pondleds`:
the current default with this overlay added, so overlays set up earlier (a camera, SPI) stay. It
becomes the default. The old default stays in the 3-second boot menu, so a board that will not
boot can pick it there. `POND_LEDS_DTB` names another board's device tree in `/boot/dtb`.

To undo:

```bash
sudo cp /boot/extlinux/extlinux.conf.before-pondleds /boot/extlinux/extlinux.conf
sudo reboot
```

## Check

After the reboot, `/proc/device-tree/bus@0/pinmux@2430000/pond-leds-pinmux` exists. Wire an LED's
long leg through a 330 Ω resistor to pin 38, its short leg to ground (pin 6 or 39), and hold the pin
high for 10 seconds:

```bash
gpioset --mode=time --sec=10 gpiochip0 52=1   # pin 38; 51 is pin 40
```

If it stays dark, check the pin's state while it is held:

```bash
sudo sh -c "grep -i -A10 'soc_gpio4[23]_pi' /sys/kernel/debug/pinctrl/2430000.pinmux/pinconf-groups"
```

`tristate=0` means the overlay is applied and the wiring is the next suspect: pin 38 is the
second-to-last pin of the even row, between pin 36 and pin 40, across from pin 37.
