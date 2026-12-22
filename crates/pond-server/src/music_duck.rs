//! Lowers music a phone plays through the pond while the pond speaks, and puts it back after.
//!
//! A phone streaming to the pond over Bluetooth arrives as a PulseAudio loopback tagged
//! `media.role = "music"`. PulseAudio's own ducking (`module-role-ducking`) cannot be used: it ducks
//! while any stream of the trigger role exists, and the pond's audio bus keeps its one stream open
//! for its whole life, so the music would stay ducked forever. The bus already knows when the pond
//! speaks ([`pond_audio_out::bus`] `subscribe_held`), so this follows that: when the bus is held,
//! every other music or video stream drops to [`DUCKED_PERCENT`] of its own volume; when the bus
//! is free, each one still playing goes back to the volume it had.

use std::collections::HashMap;

use tokio::process::Command;
use tokio::sync::watch;

/// How loud ducked music plays, as a share of its own volume.
pub const DUCKED_PERCENT: u32 = 25;

/// The roles that are lowered: what a phone or a browser plays for listening.
const DUCKED_ROLES: [&str; 2] = ["music", "video"];

/// One PulseAudio sink input, as far as ducking cares.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SinkInput {
    pub index: u32,
    pub role: Option<String>,
    pub application: Option<String>,
    pub media_name: Option<String>,
    /// The first channel's volume, in percent.
    pub volume_percent: Option<u32>,
}

impl SinkInput {
    /// Music or video that is not the pond's own voice.
    pub fn is_ducked(&self) -> bool {
        let own = self
            .application
            .as_deref()
            .is_some_and(|app| app.contains("pond-server"));
        !own && self
            .role
            .as_deref()
            .is_some_and(|role| DUCKED_ROLES.contains(&role))
    }
}

/// Reads `pactl list sink-inputs` (pactl 15 has no JSON output).
pub fn parse_sink_inputs(text: &str) -> Vec<SinkInput> {
    let mut inputs = Vec::new();
    let mut current: Option<SinkInput> = None;
    for line in text.lines() {
        let trimmed = line.trim();
        if let Some(index) = trimmed.strip_prefix("Sink Input #") {
            inputs.extend(current.take());
            current = index.trim().parse().ok().map(|index| SinkInput {
                index,
                role: None,
                application: None,
                media_name: None,
                volume_percent: None,
            });
            continue;
        }
        let Some(input) = current.as_mut() else {
            continue;
        };
        if let Some(volume) = trimmed.strip_prefix("Volume:") {
            input.volume_percent = volume
                .split('/')
                .nth(1)
                .and_then(|p| p.trim().trim_end_matches('%').parse().ok());
        } else if let Some((key, value)) = trimmed.split_once(" = ") {
            let value = Some(value.trim_matches('"').to_string());
            match key {
                "media.role" => input.role = value,
                "application.name" => input.application = value,
                "media.name" => input.media_name = value,
                _ => {}
            }
        }
    }
    inputs.extend(current);
    inputs
}

/// The volume a stream at `percent` plays at while ducked; never 0, which would read as muted.
pub fn ducked_volume(percent: u32) -> u32 {
    (percent * DUCKED_PERCENT / 100).max(1)
}

async fn pactl(args: &[&str]) -> Result<String, String> {
    let out = Command::new("pactl")
        .args(args)
        .output()
        .await
        .map_err(|e| format!("pactl could not run: {e}"))?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).trim().to_string())
    }
}

async fn set_volume(index: u32, percent: u32) -> Result<String, String> {
    pactl(&[
        "set-sink-input-volume",
        &index.to_string(),
        &format!("{percent}%"),
    ])
    .await
}

/// Follows the bus for the life of the pond. Stops, with a warning, where `pactl` is missing.
pub fn spawn(mut held: watch::Receiver<bool>) {
    tokio::spawn(async move {
        if let Err(error) = pactl(&["info"]).await {
            tracing::warn!(kind = "music_duck_unavailable", %error, "no PulseAudio here; music played through the pond is not lowered while it speaks");
            return;
        }
        tracing::info!(
            kind = "music_duck_started",
            ducked_percent = DUCKED_PERCENT,
            "music played through the pond is lowered while it speaks"
        );
        // index -> the volume it had before it was lowered
        let mut lowered: HashMap<u32, u32> = HashMap::new();
        loop {
            if held.changed().await.is_err() {
                return;
            }
            let speaking = *held.borrow_and_update();
            let listing = match pactl(&["list", "sink-inputs"]).await {
                Ok(listing) => listing,
                Err(error) => {
                    tracing::warn!(kind = "music_duck_failed", %error, speaking, "could not list PulseAudio streams");
                    continue;
                }
            };
            let inputs = parse_sink_inputs(&listing);
            if speaking {
                for input in inputs.iter().filter(|i| i.is_ducked()) {
                    let (false, Some(volume)) =
                        (lowered.contains_key(&input.index), input.volume_percent)
                    else {
                        continue;
                    };
                    let to = ducked_volume(volume);
                    match set_volume(input.index, to).await {
                        Ok(_) => {
                            lowered.insert(input.index, volume);
                            tracing::info!(kind = "music_ducked", index = input.index, role = ?input.role, media = ?input.media_name, from = volume, to, "lowered music while the pond speaks");
                        }
                        Err(error) => {
                            tracing::warn!(kind = "music_duck_failed", index = input.index, %error, "could not lower a music stream")
                        }
                    }
                }
            } else {
                for (index, volume) in lowered.drain() {
                    if !inputs.iter().any(|i| i.index == index) {
                        tracing::debug!(
                            kind = "music_restore_gone",
                            index,
                            "a lowered stream ended before the pond finished"
                        );
                        continue;
                    }
                    match set_volume(index, volume).await {
                        Ok(_) => tracing::info!(
                            kind = "music_restored",
                            index,
                            volume,
                            "music back to its volume"
                        ),
                        Err(error) => {
                            tracing::warn!(kind = "music_restore_failed", index, volume, %error, "could not restore a music stream")
                        }
                    }
                }
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    const LISTING: &str = "Sink Input #180
	Driver: protocol-native.c
	Sink: 0
	Volume: front-left: 65536 / 100% / 0.00 dB,   front-right: 65536 / 100% / 0.00 dB
	Properties:
		media.name = \"ALSA Playback\"
		application.name = \"ALSA plug-in [pond-server]\"
		media.role = \"music\"
Sink Input #212
	Driver: module-loopback.c
	Sink: 0
	Volume: front-left: 52429 /  80% / -5.81 dB,   front-right: 52429 /  80% / -5.81 dB
	Properties:
		media.name = \"Loopback from Emmanuel's A57\"
		media.role = \"music\"
Sink Input #213
	Volume: mono: 65536 / 100% / 0.00 dB
	Properties:
		media.name = \"Alert\"
		media.role = \"event\"
";

    #[test]
    fn the_listing_is_read_stream_by_stream() {
        let inputs = parse_sink_inputs(LISTING);
        assert_eq!(inputs.len(), 3);
        assert_eq!(inputs[1].index, 212);
        assert_eq!(inputs[1].volume_percent, Some(80));
        assert_eq!(
            inputs[1].media_name.as_deref(),
            Some("Loopback from Emmanuel's A57")
        );
        assert_eq!(inputs[2].volume_percent, Some(100));
    }

    #[test]
    fn only_other_music_is_lowered_never_the_ponds_own_voice() {
        let ducked: Vec<u32> = parse_sink_inputs(LISTING)
            .into_iter()
            .filter(SinkInput::is_ducked)
            .map(|i| i.index)
            .collect();
        assert_eq!(ducked, [212]);
    }

    #[test]
    fn ducked_music_is_a_quarter_and_never_silent() {
        assert_eq!(ducked_volume(80), 20);
        assert_eq!(ducked_volume(100), 25);
        assert_eq!(ducked_volume(2), 1);
    }
}
