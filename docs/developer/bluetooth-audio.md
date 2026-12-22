# Bluetooth audio and the pond's radios

What a Linux pond needs so that phones play through it, it plays through Bluetooth speakers and
headsets, several at once, and a Wi-Fi scan from it sees the networks around it. Set up by
`bash scripts/giap.sh radios` (also run at the end of `giap.sh install`), checked by `giap.sh doctor`.
The script is `scripts/lib/radio-setup.sh`; its tests are `scripts/lib/radio-setup.test.sh`.

## What a stock Jetson lacks

| Missing | Effect | Setup does |
|---|---|---|
| `pulseaudio-module-bluetooth` | PulseAudio cannot carry Bluetooth audio at all | `apt-get install` it; `default.pa` already loads its modules `.ifexists`, and setup loads them into the running PulseAudio |
| bluetoothd's audio plugins | NVIDIA's `nv-bluetooth-service.conf` starts bluetoothd with `--noplugin=audio,a2dp,avrcp`, so the adapter offers no Audio Sink and a phone's connection drops at once | writes `/etc/systemd/system/bluetooth.service.d/pond-audio.conf`, which starts bluetoothd plainly and sorts after NVIDIA's drop-in |
| A Wi-Fi country | the world domain (`00`) scans 5 GHz passively or not at all, so the pond lists few networks | takes the country from the timezone (`zone.tab`), writes `/etc/modprobe.d/50-giap-wifi-country.conf` for every boot (cfg80211, and Realtek's own `rtw_country_code`, since its driver keeps its own table), and applies it now with `iw reg set` where the radio follows the kernel. Realtek's driver reads its country only when it loads (its proc file accepts a write and ignores it while connected), and the Jetson's NVIDIA-built rtl8822ce ignores `rtw_country_code` even at boot (checked 2026-12-17: the parameter reads KE, its table stays `00`), so doctor reports that as a note, not a warning; the driver is never reloaded, which would drop the Wi-Fi the pond is reached over |

## What the pond does while it runs

- **Its name.** The setup channel's advertisement and the adapter's alias both carry the
  household's name (`home_name`), so a phone pairing over classic Bluetooth and a phone finding the
  pond over BLE see one name. A pond with no name yet goes by its card's label (`Pond fbc2`).
  Phones find the pond by the advertised UUID, never by the name (`pond-connect` `ble`).
- **Several devices at once** (`pond-api` `bluetooth_keeper`). BlueZ and PulseAudio already take
  many connections; what was missing is keeping them. Every 45 s the keeper reconnects each paired,
  trusted device that takes audio from the pond (A2DP sink or hands-free), each on its own back-off
  up to ten minutes, so a speaker that is switched off costs one page now and then. It never
  reconnects a phone, which connects itself when it wants to play through the pond, and it leaves
  alone a device the household disconnected or forgot from Settings until it is connected from
  Settings again. That choice lives in memory: after a restart, trusted speakers come back.
- **Phones playing through it** (`pond-server` `music_duck`). A phone streaming to the pond arrives
  as a PulseAudio loopback with `media.role = "music"`. While the audio bus is held, every music or
  video stream other than the pond's own drops to 25% of its volume, and each one still playing goes
  back to its volume when the bus is free. PulseAudio's `module-role-ducking` cannot do this: the
  bus keeps its one stream open for the pond's whole life, so the music would stay lowered forever.

## Knowing who is home (`pond-api` `phone_presence`)

A member turns this on from their own phone. The phone sends its name, and the pond links it to
the paired Bluetooth device of that name (refused when none or more than one has it). Every minute
the pond asks each linked phone for its name with `hcitool name`: a remote name request, which a
phone with Bluetooth on answers when it is in range, and which connects nothing and takes no audio.

`domain::phone_presence::PresenceTracker` turns the answers into edges. The first answer after an
absence is an arrival; ten minutes without an answer is a departure. A phone silent from the
pond's first look counts as away without a departure, since nobody was seen to leave. Each edge
is a `BusEvent::Presence` with `IdentificationSource::PairedDevice` (a device paired to that
member), so agents' `presence.arrive` and `presence.leave` triggers fire on it. Links live in
`phone_presence_links` (migration 0124) and go when the phone's device row does. Nothing leaves the
pond.

## Log lines

`bluetooth_name_changed`, `bluetooth_name_set`, `bluetooth_name_failed`; `bluetooth_keeper_started`,
`bluetooth_keeper_reconnecting`, `bluetooth_keeper_connected`, `bluetooth_keeper_unreachable`,
`bluetooth_keeper_choice`, `bluetooth_keeper_stopped`; `music_duck_started`, `music_ducked`,
`music_restored`, `music_duck_failed`, `music_restore_failed`, `music_duck_unavailable`;
`phone_presence_started`, `phone_presence_linked`, `phone_presence_unlinked`, `phone_presence_unmatched`,
`phone_presence_edge`, `phone_presence_failed`, `phone_presence_unavailable`.

## Not covered

- Playing the pond's own voice on two speakers at once. Each connected speaker is its own
  PulseAudio sink and the pond plays to one; a combined sink is a separate decision.
- A household's choice to keep a device disconnected does not survive a restart.
