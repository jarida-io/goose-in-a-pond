# The light ring

A pond with no screen shows where setup is on a ring of LEDs: purple breathing while it waits for
setup, the pairing code while it is being read aloud, a spinner while it joins Wi-Fi, solid when
it is done. Showing the code helps in a noisy room, and tells a phone which of several ponds is
speaking.

## States

Highest first; the ring shows the first that holds (`pond_core::network::services::light_ring`).

| State | Shown while | Looks like |
|---|---|---|
| Resetting | a factory reset is under way | amber, breathing once a second |
| Pairing code | for 2 minutes after a spoken code is issued, or until a Wi-Fi join starts | the dial, below |
| Joining Wi-Fi | a join, over Bluetooth or HTTPS, is in progress | one purple LED going round once a second |
| Ready | for 30 s after a join succeeds or the pond stops waiting for setup | solid purple, then dark |
| Waiting for setup | the pond advertises over Bluetooth and is unclaimed or has no network | purple, breathing every 3 s |
| Off | otherwise | dark |

After a reset the pond is unclaimed again, so it advertises and the ring goes back to waiting.

The ring is fed by wrapping two ports setup already goes through (`crates/pond-server/src/light_ring.rs`):
the Wi-Fi station's `join` and the code announcer. The advertising controller tells it whether the
pond waits for setup, because a set-up pond advertises too; a factory reset reports through `InMemoryFactoryResetProgress::on_running`. The setup channel and the HTTPS
routes are unchanged. A pond whose Bluetooth cannot start never advertises,
so its ring never shows waiting.

## The code on the ring

The ring is a dial. Digit 0 is LED 0, which the enclosure puts at the top; digit `d` is the LED
`d` tenths of the way round clockwise (`round(d × leds / 10)`). On a 12-LED ring:

| Digit | 0 | 1 | 2 | 3 | 4 | 5 | 6 | 7 | 8 | 9 |
|---|---|---|---|---|---|---|---|---|---|---|
| LED | 0 | 1 | 2 | 4 | 5 | 6 | 7 | 8 | 10 | 11 |

The whole ring glows dim purple for 1.2 s to mark the start. Then each digit lights white for 1 s
with a 0.3 s gap, so a repeated digit reads twice, while LED 0 stays dim purple to mark the top.
After a 1.5 s pause it starts again. A ring needs at least 10 LEDs to give each digit its own
position.

A ring with no working speaker still offers spoken codes: whoever can see the ring is in the room,
which is the same proof of presence as hearing it. The digits never reach a log: `RingState`'s
`Debug` prints only the state's name.

## Hardware

One setting, `POND_LIGHT_RING`, picks the driver; the pond runs without a ring if it is unset, wrong
or cannot be opened (`light_ring_unavailable` in the log says why).

| `POND_LIGHT_RING` | Ring | Connection |
|---|---|---|
| `apa102[:/dev/spidevB.C]` | APA102 or SK9822 (also the ReSpeaker 4- and 6-mic HATs) | SPI MOSI and SCLK, at 1 MHz. Recommended: it has its own clock, so Linux timing cannot garble it |
| `ws2812[:/dev/spidevB.C]` | WS2812B, SK6812 (NeoPixel) | SPI MOSI only, at 6.4 MHz, one SPI byte per LED bit. Needs a 3.3 V to 5 V level shifter on the data line |
| `serial:/dev/ttyACM0` | any ring on a microcontroller (RP2040, ESP32, Arduino) | USB serial; works on any OS, macOS included |
| `log` | none | logs each state, for development |

`POND_LIGHT_RING_LEDS` is the ring's size (10 to 255, default 12). `POND_LIGHT_RING_BRIGHTNESS`
(1 to 255, default 64) scales every colour; at 64 a 12-LED ring draws well under the 1 A a header
5 V pin can give.

### SPI on the Jetson Orin

The 40-pin header's SPI1 is pin 19 (MOSI), 23 (SCLK), with 5 V on pin 2 or 4 and ground on pin 6.
Turn SPI1 on once with `sudo /opt/nvidia/jetson-io/jetson-io.py` (Configure header pins, spi1),
reboot, and check `/dev/spidev0.0` exists. The user the pond runs as needs write access to it,
for example with a udev rule giving the `gpio` group `spidev*`. spidev sends at most 4096 bytes in
one write by default, which caps a WS2812 ring at 166 LEDs.

### Serial protocol

One line per frame: `#`, then six lowercase hex digits per LED (`rrggbb`), then `\n`. A frame
arrives at most every 40 ms. The microcontroller sets its LEDs from each line and ignores anything
else; the baud rate is not used over USB CDC.

## Cost to a turn

None by design. The ring draws on its own thread (`light-ring`), which blocks on a channel while
the ring is still (off or ready) and wakes 25 times a second only while it animates, which is
during setup. Once a pond is set up the ring is dark and the thread is asleep. Nothing reaches the
prompt, the tools or the inference lane.

## Checking a ring by eye

```bash
cargo run -p pond-adapters-light-ring --example ring_demo              # draws in the terminal
cargo run -p pond-adapters-light-ring --example ring_demo -- apa102 12  # on the ring
```

It steps through every state, with the code `482913`.

### Without a ring: two LEDs

The `gpio_leds` example shows the same states on two plain LEDs on Linux GPIO pins: one lights for
purple, the other for amber or the code's white. Breathing becomes a blink at the same period, and
the spinner shows as solid purple. On a Jetson Orin Nano the defaults are header pins 38 and 40,
which need `scripts/jetson/pond-leds` first; `POND_GPIO_CHIP`, `POND_GPIO_PURPLE` and
`POND_GPIO_AMBER` pick others.

```bash
cargo run -p pond-adapters-light-ring --example gpio_leds                # every state in turn
cargo run -p pond-adapters-light-ring --example gpio_leds -- code        # one state
mkfifo /tmp/ring && cargo run -p pond-adapters-light-ring --example gpio_leds -- bridge /tmp/ring
```

`bridge` stands in for a microcontroller, so a running pond drives the LEDs through its real setup
ports: start it with `POND_LIGHT_RING=serial:/tmp/ring POND_LIGHT_RING_BRIGHTNESS=255` (at the
default brightness purple is too dim to count as lit).
