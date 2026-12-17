//! Keeps the household's Bluetooth speakers and headsets connected, several at once.
//!
//! BlueZ connects a trusted device when the device asks, but a speaker that was switched off, went
//! out of range or lost the link to a Wi-Fi burst stays disconnected until somebody presses
//! Connect again, and after a reboot nothing reconnects it. This loop reconnects every paired,
//! trusted device that takes audio from the pond, each on its own back-off, so a speaker that is
//! off costs one page every few minutes rather than one every check.
//!
//! It leaves alone what the household chose: a device disconnected or forgotten from Settings is
//! not reconnected until it is connected from Settings again (in this run of the pond; after a
//! restart the household's trusted speakers come back). Phones are never reconnected: a phone
//! connects itself when it wants to play through the pond, and reconnecting one would pull its
//! audio away from wherever it is playing.

use std::collections::{HashMap, HashSet};
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

/// How often the keeper looks.
pub const CHECK_EVERY: Duration = Duration::from_secs(45);
/// The longest a device that keeps refusing waits between tries.
const MAX_BACKOFF: Duration = Duration::from_secs(10 * 60);
/// One connect attempt; a device that is off answers nothing at all.
const CONNECT_TIMEOUT_SECS: &str = "15";

/// The A2DP sink and hands-free UUIDs: a device that takes audio from the pond.
const AUDIO_SINK_UUIDS: [&str; 3] = [
    "0000110b-0000-1000-8000-00805f9b34fb",
    "0000111e-0000-1000-8000-00805f9b34fb",
    "00001108-0000-1000-8000-00805f9b34fb",
];

/// Devices the household disconnected or forgot from Settings, which the keeper leaves alone.
static HOUSEHOLD_LET_GO: LazyLock<Mutex<HashSet<String>>> =
    LazyLock::new(|| Mutex::new(HashSet::new()));

/// Called by the connect, disconnect and forget routes: `false` when the household let the device
/// go, `true` when it asked for it back.
pub fn household_chose(address: &str, keep_connected: bool) {
    let mut let_go = HOUSEHOLD_LET_GO.lock().unwrap_or_else(|e| e.into_inner());
    let changed = if keep_connected {
        let_go.remove(address)
    } else {
        let_go.insert(address.to_string())
    };
    if changed {
        tracing::info!(
            kind = "bluetooth_keeper_choice",
            address,
            keep_connected,
            "the Bluetooth keeper follows the household's choice for this device"
        );
    }
}

fn let_go(address: &str) -> bool {
    HOUSEHOLD_LET_GO
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .contains(address)
}

/// What `bluetoothctl info` says about one device, as far as the keeper cares.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KnownDevice {
    pub address: String,
    pub name: String,
    pub paired: bool,
    pub trusted: bool,
    pub connected: bool,
    pub phone: bool,
    pub takes_audio: bool,
}

/// Reads one `bluetoothctl info <address>` answer.
pub fn parse_info(address: &str, info: &str) -> KnownDevice {
    let field = |key: &str| {
        info.lines()
            .find_map(|l| l.trim().strip_prefix(key).map(|v| v.trim().to_string()))
    };
    let yes = |key: &str| field(key).is_some_and(|v| v == "yes");
    let lower = info.to_ascii_lowercase();
    KnownDevice {
        address: address.to_string(),
        name: field("Alias:")
            .or_else(|| field("Name:"))
            .unwrap_or_else(|| address.to_string()),
        paired: yes("Paired:"),
        trusted: yes("Trusted:"),
        connected: yes("Connected:"),
        phone: field("Icon:").is_some_and(|icon| icon == "phone"),
        takes_audio: AUDIO_SINK_UUIDS.iter().any(|uuid| lower.contains(uuid)),
    }
}

/// Whether the keeper should try to connect this device now.
pub fn wants_reconnect(device: &KnownDevice, household_let_go: bool) -> bool {
    device.paired
        && device.trusted
        && !device.connected
        && device.takes_audio
        && !device.phone
        && !household_let_go
}

/// The addresses in a `bluetoothctl devices Paired` answer.
pub fn parse_paired(list: &str) -> Vec<String> {
    list.lines()
        .filter_map(|line| line.strip_prefix("Device "))
        .filter_map(|rest| rest.split_whitespace().next())
        .filter_map(crate::connections::valid_mac)
        .collect()
}

/// The paired devices, in whichever spelling this BlueZ takes: `devices Paired` from 5.65,
/// `paired-devices` before (5.64 on the Jetson answers the new one with "Too many arguments").
/// `None` when bluetoothctl cannot run at all.
pub(crate) async fn paired_devices() -> Option<String> {
    let list = crate::connections::run_bluetoothctl(&["devices", "Paired"])
        .await
        .ok()?;
    if !parse_paired(&list).is_empty() {
        return Some(list);
    }
    crate::connections::run_bluetoothctl(&["paired-devices"])
        .await
        .ok()
}

/// One device's back-off: doubles after each refusal, from one check up to [`MAX_BACKOFF`].
#[derive(Debug, Clone, Copy)]
struct Backoff {
    next_try: Instant,
    wait: Duration,
}

impl Backoff {
    fn refused(previous: Option<Backoff>, now: Instant) -> Self {
        let wait = previous.map_or(CHECK_EVERY, |b| (b.wait * 2).min(MAX_BACKOFF));
        Self {
            next_try: now + wait,
            wait,
        }
    }
}

/// Starts the keeper on the current runtime. Logs once when `bluetoothctl` is missing and stops.
pub fn spawn() {
    tokio::spawn(async move {
        let mut backoff: HashMap<String, Backoff> = HashMap::new();
        let mut interval = tokio::time::interval(CHECK_EVERY);
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        tracing::info!(
            kind = "bluetooth_keeper_started",
            every_secs = CHECK_EVERY.as_secs(),
            "keeping the household's Bluetooth speakers and headsets connected"
        );
        loop {
            interval.tick().await;
            let Some(list) = paired_devices().await else {
                tracing::warn!(
                    kind = "bluetooth_keeper_stopped",
                    "bluetoothctl is unavailable; the Bluetooth keeper stops"
                );
                return;
            };
            let now = Instant::now();
            for address in parse_paired(&list) {
                if backoff.get(&address).is_some_and(|b| b.next_try > now) {
                    continue;
                }
                let info = crate::connections::run_bluetoothctl(&["info", &address])
                    .await
                    .unwrap_or_default();
                let device = parse_info(&address, &info);
                if device.connected {
                    if backoff.remove(&address).is_some() {
                        tracing::info!(kind = "bluetooth_keeper_connected", address, name = %device.name, "a kept device is connected again");
                    }
                    continue;
                }
                if !wants_reconnect(&device, let_go(&address)) {
                    continue;
                }
                tracing::info!(kind = "bluetooth_keeper_reconnecting", address, name = %device.name, "reconnecting a trusted audio device");
                let out = crate::connections::run_bluetoothctl(&[
                    "--timeout",
                    CONNECT_TIMEOUT_SECS,
                    "connect",
                    &address,
                ])
                .await
                .unwrap_or_default();
                if out.contains("Connection successful") {
                    backoff.remove(&address);
                    tracing::info!(kind = "bluetooth_keeper_connected", address, name = %device.name, "reconnected a trusted audio device");
                } else {
                    let next = Backoff::refused(backoff.get(&address).copied(), now);
                    tracing::info!(
                        kind = "bluetooth_keeper_unreachable",
                        address,
                        name = %device.name,
                        retry_in_secs = next.wait.as_secs(),
                        "a trusted audio device did not answer; trying again later"
                    );
                    backoff.insert(address, next);
                }
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    const SPEAKER: &str = "Device 0F:A1:83:99:64:30 (public)
	Name: Beat Pro
	Alias: Beat Pro
	Class: 0x00240404
	Icon: audio-headset
	Paired: yes
	Trusted: yes
	Blocked: no
	Connected: no
	UUID: Audio Sink                (0000110b-0000-1000-8000-00805f9b34fb)
	UUID: A/V Remote Control        (0000110e-0000-1000-8000-00805f9b34fb)";

    const PHONE: &str = "Device 70:4E:E0:F4:2E:EC (public)
	Name: Emmanuel's A57
	Alias: Emmanuel's A57
	Icon: phone
	Paired: yes
	Trusted: yes
	Connected: no
	UUID: Audio Source              (0000110a-0000-1000-8000-00805f9b34fb)
	UUID: Headset AG                (00001112-0000-1000-8000-00805f9b34fb)
	UUID: Handsfree Audio Gateway   (0000111f-0000-1000-8000-00805f9b34fb)";

    #[test]
    fn a_trusted_speaker_that_dropped_is_reconnected() {
        let speaker = parse_info("0F:A1:83:99:64:30", SPEAKER);
        assert_eq!(speaker.name, "Beat Pro");
        assert!(speaker.takes_audio && speaker.trusted && !speaker.connected);
        assert!(wants_reconnect(&speaker, false));
    }

    #[test]
    fn a_phone_is_never_reconnected() {
        let phone = parse_info("70:4E:E0:F4:2E:EC", PHONE);
        assert!(phone.phone);
        assert!(!phone.takes_audio, "a phone is an audio source, not a sink");
        assert!(!wants_reconnect(&phone, false));
    }

    #[test]
    fn what_the_household_let_go_stays_disconnected() {
        let speaker = parse_info("0F:A1:83:99:64:30", SPEAKER);
        assert!(!wants_reconnect(&speaker, true));
        let untrusted = parse_info(
            "0F:A1:83:99:64:30",
            &SPEAKER.replace("Trusted: yes", "Trusted: no"),
        );
        assert!(!wants_reconnect(&untrusted, false));
        let connected = parse_info(
            "0F:A1:83:99:64:30",
            &SPEAKER.replace("Connected: no", "Connected: yes"),
        );
        assert!(!wants_reconnect(&connected, false));
    }

    #[test]
    fn the_household_choice_is_remembered_and_undone() {
        let address = "AA:BB:CC:DD:EE:01";
        household_chose(address, false);
        assert!(let_go(address));
        household_chose(address, true);
        assert!(!let_go(address));
    }

    #[test]
    fn the_paired_list_yields_addresses() {
        let list =
            "Device 70:4E:E0:F4:2E:EC Emmanuel's A57\nDevice 0F:A1:83:99:64:30 Beat Pro\nnoise\n";
        assert_eq!(
            parse_paired(list),
            ["70:4E:E0:F4:2E:EC", "0F:A1:83:99:64:30"]
        );
    }

    #[test]
    fn a_device_that_keeps_refusing_waits_longer_up_to_ten_minutes() {
        let now = Instant::now();
        let first = Backoff::refused(None, now);
        assert_eq!(first.wait, CHECK_EVERY);
        let mut b = first;
        for _ in 0..10 {
            b = Backoff::refused(Some(b), now);
        }
        assert_eq!(b.wait, MAX_BACKOFF);
    }
}
