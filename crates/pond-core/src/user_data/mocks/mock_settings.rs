//! In-memory mock implementation of `SettingsRepository` for tests.

use crate::user_data::domain::settings::Settings;
use crate::user_data::ports::settings::SettingsRepository;
use anyhow::Result;
use async_trait::async_trait;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use tokio::sync::RwLock;

/// In-memory settings store. Starts empty (all reads return defaults).
pub struct MockSettingsRepository {
    store: Arc<RwLock<HashMap<String, String>>>,
    /// Keys the user chose, tracked apart from values so a snapshot write implies no intent.
    user_set: Arc<RwLock<HashSet<String>>>,
}

impl MockSettingsRepository {
    pub fn new() -> Self {
        Self {
            store: Arc::new(RwLock::new(HashMap::new())),
            user_set: Arc::new(RwLock::new(HashSet::new())),
        }
    }
}

impl Default for MockSettingsRepository {
    fn default() -> Self {
        Self::new()
    }
}

/// Overlay stored string values onto a default Settings struct.
fn build_settings(store: &HashMap<String, String>) -> Settings {
    let mut s = Settings::default();
    if let Some(v) = store.get("active_whisper_model") {
        s.active_whisper_model = v.clone();
    }
    if let Some(v) = store.get("assistant_name") {
        s.assistant_name = v.clone();
    }
    if let Some(v) = store.get("assistant_personality") {
        s.assistant_personality = v.clone();
    }
    if let Some(v) = store.get("user_name") {
        s.user_name = v.clone();
    }
    if let Some(v) = store.get("timezone") {
        s.timezone = v.clone();
    }
    if let Some(v) = store.get("llm_max_tokens") {
        if let Ok(n) = v.parse() {
            s.llm_max_tokens = n;
        }
    }
    if let Some(v) = store.get("mesh_settlement_millisats_per_token") {
        if let Ok(n) = v.parse() {
            s.mesh_settlement_millisats_per_token = n;
        }
    }
    if let Some(v) = store.get("mesh_lend_token_ceiling") {
        if let Ok(n) = v.parse() {
            s.mesh_lend_token_ceiling = n;
        }
    }
    if let Some(v) = store.get("llm_temperature") {
        if let Ok(n) = v.parse() {
            s.llm_temperature = n;
        }
    }
    if let Some(v) = store.get("llm_provider") {
        s.llm_provider = v.clone();
    }
    // Privacy toggle: must round-trip or mic-off tests pass for the wrong reason.
    if let Some(v) = store.get("mic_enabled") {
        if let Ok(b) = v.parse() {
            s.mic_enabled = b;
        }
    }
    // Both default to true: dropping them would let "compaction off" tests pass vacuously.
    if let Some(v) = store.get("hybrid_compaction_enabled") {
        if let Ok(b) = v.parse() {
            s.hybrid_compaction_enabled = b;
        }
    }
    if let Some(v) = store.get("context_monitor_enabled") {
        if let Ok(b) = v.parse() {
            s.context_monitor_enabled = b;
        }
    }
    // Speculative decoding left the llama.cpp engine; restore this if it returns.
    // // Default-true like the two above, so the same reason applies: a mock that dropped it
    // // would let "turning speculation off sticks" pass while the drafter still ran.
    // if let Some(v) = store.get("speculative_decoding_enabled") {
    //     if let Ok(b) = v.parse() {
    //         s.speculative_decoding_enabled = b;
    //     }
    // }
    if let Some(v) = store.get("voice_wake_word") {
        s.voice_wake_word = v.clone();
    }
    if let Some(v) = store.get("voice_tts_voice") {
        s.voice_tts_voice = v.clone();
    }
    if let Some(v) = store.get("voice_recording_duration_secs") {
        if let Ok(n) = v.parse() {
            s.voice_recording_duration_secs = n;
        }
    }
    if let Some(v) = store.get("voice_whisper_url") {
        s.voice_whisper_url = v.clone();
    }
    if let Some(v) = store.get("retention_event_log_days") {
        if let Ok(n) = v.parse() {
            s.retention_event_log_days = n;
        }
    }
    if let Some(v) = store.get("retention_sensor_days") {
        if let Ok(n) = v.parse() {
            s.retention_sensor_days = n;
        }
    }
    if let Some(v) = store.get("retention_session_messages_keep") {
        if let Ok(n) = v.parse() {
            s.retention_session_messages_keep = n;
        }
    }
    if let Some(v) = store.get("prompt_style") {
        s.prompt_style = v.clone();
    }
    if let Some(v) = store.get("custom_system_prompt") {
        s.custom_system_prompt = if v.is_empty() { None } else { Some(v.clone()) };
    }
    if let Some(v) = store.get("prompt_addendum") {
        s.prompt_addendum = v.clone();
    }
    // Egress gate: must round-trip, for the same reason as `mic_enabled`.
    if let Some(v) = store.get("network_mode") {
        s.network_mode = v.clone();
    }
    // Ride booking's gate: must round-trip, or a "booking is off" test passes for the wrong reason.
    if let Some(v) = store.get("ext_travel_enabled") {
        if let Ok(b) = v.parse() {
            s.ext_travel_enabled = b;
        }
    }
    // The spoken pairing code's switch: a "turned off" test must not pass on the default.
    if let Some(v) = store.get("spoken_pairing_codes") {
        if let Ok(b) = v.parse() {
            s.spoken_pairing_codes = b;
        }
    }
    // The setup channel's switch, for the same reason.
    if let Some(v) = store.get("ble_setup_enabled") {
        if let Ok(b) = v.parse() {
            s.ble_setup_enabled = b;
        }
    }
    // Camera consent and the vision fields: a "cameras off" or "restart on change" test must
    // see the value it wrote, not the default.
    if let Some(v) = store.get("cameras_enabled") {
        if let Ok(b) = v.parse() {
            s.cameras_enabled = b;
        }
    }
    if let Some(v) = store.get("vision_enabled") {
        if let Ok(b) = v.parse() {
            s.vision_enabled = b;
        }
    }
    if let Some(v) = store.get("vision_camera_url") {
        s.vision_camera_url = v.clone();
    }
    if let Some(v) = store.get("vision_camera_id") {
        s.vision_camera_id = v.clone();
    }
    if let Some(v) = store.get("vision_fps") {
        if let Ok(n) = v.parse() {
            s.vision_fps = n;
        }
    }
    if let Some(v) = store.get("vision_motion_threshold") {
        if let Ok(n) = v.parse() {
            s.vision_motion_threshold = n;
        }
    }
    if let Some(v) = store.get("vision_event_cooldown_secs") {
        if let Ok(n) = v.parse() {
            s.vision_event_cooldown_secs = n;
        }
    }
    if let Some(v) = store.get("vision_classifier_confidence") {
        if let Ok(n) = v.parse() {
            s.vision_classifier_confidence = n;
        }
    }
    if let Some(v) = store.get("vision_face_recognition_enabled") {
        if let Ok(b) = v.parse() {
            s.vision_face_recognition_enabled = b;
        }
    }
    if let Some(v) = store.get("vision_face_on_motion") {
        if let Ok(b) = v.parse() {
            s.vision_face_on_motion = b;
        }
    }
    if let Some(v) = store.get("vision_listen_for_deliveries") {
        if let Ok(b) = v.parse() {
            s.vision_listen_for_deliveries = b;
        }
    }
    if let Some(v) = store.get("vision_audio_url") {
        s.vision_audio_url = v.clone();
    }
    if let Some(v) = store.get("vision_extra_cameras") {
        if let Ok(list) = serde_json::from_str(v) {
            s.vision_extra_cameras = list;
        }
    }
    if let Some(v) = store.get("vision_event_types") {
        if let Ok(list) = serde_json::from_str(v) {
            s.vision_event_types = list;
        }
    }
    if let Some(v) = store.get("schedule_result_notify") {
        if let Ok(b) = v.parse() {
            s.schedule_result_notify = b;
        }
    }
    if let Some(v) = store.get("system_notices_enabled") {
        if let Ok(b) = v.parse() {
            s.system_notices_enabled = b;
        }
    }
    // Answer review reads its limits per review: a test of that must see what it wrote.
    if let Some(v) = store.get("review_mode") {
        s.review_mode = v.clone();
    }
    if let Some(v) = store.get("review_max_rounds") {
        if let Ok(n) = v.parse() {
            s.review_max_rounds = n;
        }
    }
    if let Some(v) = store.get("review_pass_threshold") {
        if let Ok(n) = v.parse() {
            s.review_pass_threshold = n;
        }
    }
    s
}

#[async_trait]
impl SettingsRepository for MockSettingsRepository {
    async fn get(&self) -> Result<Settings> {
        let store = self.store.read().await;
        Ok(build_settings(&store))
    }

    async fn update(&self, settings: &Settings) -> Result<()> {
        let mut store = self.store.write().await;
        store.insert("assistant_name".into(), settings.assistant_name.clone());
        store.insert(
            "assistant_personality".into(),
            settings.assistant_personality.clone(),
        );
        store.insert("user_name".into(), settings.user_name.clone());
        store.insert("timezone".into(), settings.timezone.clone());
        store.insert("llm_max_tokens".into(), settings.llm_max_tokens.to_string());
        store.insert(
            "mesh_settlement_millisats_per_token".into(),
            settings.mesh_settlement_millisats_per_token.to_string(),
        );
        store.insert(
            "mesh_lend_token_ceiling".into(),
            settings.mesh_lend_token_ceiling.to_string(),
        );
        store.insert(
            "llm_temperature".into(),
            settings.llm_temperature.to_string(),
        );
        store.insert("llm_provider".into(), settings.llm_provider.clone());
        store.insert("mic_enabled".into(), settings.mic_enabled.to_string());
        store.insert(
            "hybrid_compaction_enabled".into(),
            settings.hybrid_compaction_enabled.to_string(),
        );
        store.insert(
            "context_monitor_enabled".into(),
            settings.context_monitor_enabled.to_string(),
        );
        // store.insert(
        //     "speculative_decoding_enabled".into(),
        //     settings.speculative_decoding_enabled.to_string(),
        // );
        store.insert("voice_wake_word".into(), settings.voice_wake_word.clone());
        store.insert("voice_tts_voice".into(), settings.voice_tts_voice.clone());
        store.insert(
            "voice_recording_duration_secs".into(),
            settings.voice_recording_duration_secs.to_string(),
        );
        store.insert(
            "voice_whisper_url".into(),
            settings.voice_whisper_url.clone(),
        );
        store.insert(
            "retention_event_log_days".into(),
            settings.retention_event_log_days.to_string(),
        );
        store.insert(
            "retention_sensor_days".into(),
            settings.retention_sensor_days.to_string(),
        );
        store.insert(
            "retention_session_messages_keep".into(),
            settings.retention_session_messages_keep.to_string(),
        );
        store.insert("prompt_style".into(), settings.prompt_style.clone());
        store.insert(
            "custom_system_prompt".into(),
            settings
                .custom_system_prompt
                .as_deref()
                .unwrap_or("")
                .to_string(),
        );
        store.insert("prompt_addendum".into(), settings.prompt_addendum.clone());
        store.insert("network_mode".into(), settings.network_mode.clone());
        store.insert(
            "ext_travel_enabled".into(),
            settings.ext_travel_enabled.to_string(),
        );
        store.insert(
            "cameras_enabled".into(),
            settings.cameras_enabled.to_string(),
        );
        store.insert("vision_enabled".into(), settings.vision_enabled.to_string());
        store.insert(
            "vision_camera_url".into(),
            settings.vision_camera_url.clone(),
        );
        store.insert("vision_camera_id".into(), settings.vision_camera_id.clone());
        store.insert("vision_fps".into(), settings.vision_fps.to_string());
        store.insert(
            "vision_motion_threshold".into(),
            settings.vision_motion_threshold.to_string(),
        );
        store.insert(
            "vision_event_cooldown_secs".into(),
            settings.vision_event_cooldown_secs.to_string(),
        );
        store.insert(
            "vision_classifier_confidence".into(),
            settings.vision_classifier_confidence.to_string(),
        );
        store.insert(
            "vision_face_recognition_enabled".into(),
            settings.vision_face_recognition_enabled.to_string(),
        );
        store.insert(
            "vision_face_on_motion".into(),
            settings.vision_face_on_motion.to_string(),
        );
        store.insert(
            "vision_listen_for_deliveries".into(),
            settings.vision_listen_for_deliveries.to_string(),
        );
        store.insert("vision_audio_url".into(), settings.vision_audio_url.clone());
        store.insert(
            "vision_extra_cameras".into(),
            serde_json::to_string(&settings.vision_extra_cameras).unwrap_or_else(|_| "[]".into()),
        );
        store.insert(
            "vision_event_types".into(),
            serde_json::to_string(&settings.vision_event_types).unwrap_or_else(|_| "[]".into()),
        );
        store.insert(
            "schedule_result_notify".into(),
            settings.schedule_result_notify.to_string(),
        );
        store.insert(
            "system_notices_enabled".into(),
            settings.system_notices_enabled.to_string(),
        );
        store.insert("review_mode".into(), settings.review_mode.clone());
        store.insert(
            "review_max_rounds".into(),
            settings.review_max_rounds.to_string(),
        );
        store.insert(
            "review_pass_threshold".into(),
            settings.review_pass_threshold.to_string(),
        );
        Ok(())
    }

    async fn get_key(&self, key: &str) -> Result<Option<String>> {
        Ok(self.store.read().await.get(key).cloned())
    }

    async fn set_key(&self, key: &str, value: String) -> Result<()> {
        self.store.write().await.insert(key.to_string(), value);
        Ok(())
    }

    async fn delete_key(&self, key: &str) -> Result<()> {
        self.store.write().await.remove(key);
        Ok(())
    }

    async fn mark_user_set(&self, keys: &HashSet<String>) -> Result<()> {
        // Mirrors the adapter: only keys that already have a value are marked.
        let store = self.store.read().await;
        let mut marked = self.user_set.write().await;
        for key in keys {
            if store.contains_key(key) {
                marked.insert(key.clone());
            }
        }
        Ok(())
    }

    async fn is_user_set(&self, key: &str) -> Result<bool> {
        Ok(self.user_set.read().await.contains(key))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn empty_store_returns_defaults() {
        let repo = MockSettingsRepository::new();
        let s = repo.get().await.unwrap();
        assert_eq!(s.assistant_name, "Goose");
        assert_eq!(s.llm_max_tokens, 4096);
    }

    #[tokio::test]
    async fn update_and_get_roundtrip() {
        let repo = MockSettingsRepository::new();
        let mut s = Settings::default();
        s.assistant_name = "Duck".to_string();
        s.llm_max_tokens = 2048;
        repo.update(&s).await.unwrap();

        let loaded = repo.get().await.unwrap();
        assert_eq!(loaded.assistant_name, "Duck");
        assert_eq!(loaded.llm_max_tokens, 2048);
        assert_eq!(loaded.llm_temperature, 0.7); // unchanged default
    }

    #[tokio::test]
    async fn get_key_and_set_key() {
        let repo = MockSettingsRepository::new();
        assert!(repo.get_key("assistant_name").await.unwrap().is_none());
        repo.set_key("assistant_name", "Pond".to_string())
            .await
            .unwrap();
        assert_eq!(
            repo.get_key("assistant_name").await.unwrap(),
            Some("Pond".to_string())
        );
    }

    /// Only an explicit `mark_user_set` (the PUT patch key set) claims intent.
    #[tokio::test]
    async fn snapshot_write_does_not_imply_user_intent() {
        let repo = MockSettingsRepository::new();
        repo.update(&Settings::default()).await.unwrap();
        assert!(!repo.is_user_set("assistant_name").await.unwrap());

        let patch: HashSet<String> = ["assistant_name".to_string()].into_iter().collect();
        repo.mark_user_set(&patch).await.unwrap();
        assert!(repo.is_user_set("assistant_name").await.unwrap());
        assert!(!repo.is_user_set("user_name").await.unwrap());
    }

    #[tokio::test]
    async fn set_key_reflected_in_get() {
        let repo = MockSettingsRepository::new();
        repo.set_key("user_name", "Jerry".to_string())
            .await
            .unwrap();
        let s = repo.get().await.unwrap();
        assert_eq!(s.user_name, "Jerry");
    }
}
