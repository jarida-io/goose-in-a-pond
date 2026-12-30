// Types mirroring the pond-server REST API shapes.

export interface HealthResponse {
  status: string;
  version?: string;
  uptime_seconds?: number;
}

// ── Weather ──────────────────────────────────────────────────
export interface WeatherForecastDayResponse {
  d: string;
  i: string;
  t: number;
}

export interface WeatherApiResponse {
  enabled: boolean;
  location_name?: string;
  temp?: number;
  cond?: string;
  icon?: string;
  hi?: number;
  lo?: number;
  hum?: number;
  wind?: number;
  sunrise?: string;
  sunset?: string;
  forecast?: WeatherForecastDayResponse[];
}

// ── Music ────────────────────────────────────────────────────
export interface NowPlayingApiResponse {
  connected: boolean;
  /** The household's chosen service. With Apple Music chosen, Spotify is not asked at all. */
  service?: "apple" | "spotify";
  /** The chosen player: the player page, or the service's own app. */
  player?: "page" | "app";
  playing?: boolean;
  track?: string;
  artist?: string;
  album_art?: string | null;
  progress_ms?: number;
  duration_ms?: number;
  /** Why Spotify refused: "unauthorized" | "forbidden" | "rate_limited" | "unavailable". */
  error?: string;
  /** Spotify's HTTP status; absent on transport errors, so only real 4XXs stop polling. */
  upstream_status?: number;
  /** Human-readable explanation for `error`, safe to show as-is. */
  message?: string;
  /** The item's page on Spotify, which the design guidelines ask to link back to. */
  link?: string | null;
  /** What Spotify allows right now (its `actions.disallows`, inverted). */
  can?: { pause: boolean; resume: boolean; next: boolean; previous: boolean };
}

export type MusicControlAction = "play" | "pause" | "next" | "previous";

// ── OAuth ────────────────────────────────────────────────────
/** One OAuth flow's outcome, keyed by `state` nonce. `unknown` is not terminal (the server may
 *  have restarted mid-flow): keep waiting until the caller's own timeout. */
export interface OAuthFlowStatus {
  status: "pending" | "completed" | "failed" | "unknown";
  error?: string;
}

// ── Settings ─────────────────────────────────────────────────
export interface Settings {
  // Identity
  primary_profile_id?: string | null;
  assistant_name: string;
  user_name: string;
  assistant_personality?: string;
  timezone?: string;

  // Voice pipeline
  voice_wake_word?: string;
  voice_wake_word_transcriptions?: string[];
  /** The pond listens through its own microphone and answers on its speaker (room voice). */
  voice_room_enabled?: boolean;
  /** A page only a browser can show is read with a headless browser, when one is there. */
  browser_rendering_enabled?: boolean;
  /** Suggestor ids never offered on Home; per kind, as a suggestion has no durable id. */
  suggestions_muted?: string[];
  voice_recording_duration_secs?: number;
  voice_whisper_url?: string;
  active_whisper_model?: string;
  active_tts_model?: string;
  voice_tts_voice?: string;
  /** Pace multiplier 0.5–2.0 (1.0 = as trained), fed as-is to the engine's `speed` tensor. */
  voice_tts_speed?: number;
  /** Kokoro quantization (`q8` | `q8f16` | `q4f16` | `fp16` | `fp32`); picks the `.onnx` file. */
  voice_tts_quality?: string;
  voice_thinking_tone_enabled?: boolean;
  /** Long speech is made on the graphics processor where the Pond has one set up. */
  voice_tts_gpu_enabled?: boolean;
  /** Pinned microphone, by its system name; "" picks one that works. */
  audio_input_device?: string;
  /** Pinned speaker, by its system name; "" picks one that works. */
  audio_output_device?: string;
  /** Choose the speaker and mic by a short test sound (on); off, they are checked silently. */
  audio_sound_test?: boolean;
  /** On a Linux board: make the chosen pair the sound server's defaults, and raise a level too
   *  low to be heard. A Mac is left alone. */
  audio_manage_system?: boolean;

  // Model roles
  chat_provider?: string;
  chat_model?: string;
  tool_model?: string | null;
  thinking_mode?: string;
  reasoning_effort?: string;
  show_thinking?: boolean;
  /** Persist reasoning text after the stream; a separate consent from `show_thinking` (live). */
  persist_thinking?: boolean;
  review_mode?: string;
  review_max_rounds?: number;
  review_pass_threshold?: number;
  llm_provider?: string;
  llm_temperature?: number;
  llm_max_tokens?: number;
  active_llm_model?: string;

  // Prompts
  prompt_style: string;
  custom_system_prompt?: string | null;
  prompt_addendum?: string;

  // Location / Weather
  weather_enabled?: boolean;
  weather_location_name?: string;
  weather_latitude?: number;
  weather_longitude?: number;


  // Active model selection
  active_embedding_model?: string;
  /** `"none"` is off; any other value is on, and the Memory-role model picks the engine. */
  embedding_provider?: string;

  // Voice KWS tuning
  voice_kws_energy_threshold?: number;
  voice_kws_post_trigger_silence_ms?: number;
  voice_kws_cooldown_ms?: number;

  // Context
  context_window_override?: number;

  // Agent behaviour
  agent_backend?: string;
  // Commented out while llama.cpp lacks speculative decoding; restore with the catalogue entry.
  // /** Guess ahead with a helper model (speculative decoding). Only Gemma 4 E2B
  //  *  and E4B have one; defaults true. */
  // speculative_decoding_enabled?: boolean;
  agent_goose_mode?: string;
  agent_max_turns?: number;
  agent_timeout_secs?: number;
  prefix_cache_prompt?: boolean;
  agent_memory_inject: boolean;
  agent_memory_limit?: number;
  tool_output_compaction?: boolean;
  /** "all" (default) | "relevant" — which extension tool schemas reach the model. */
  tool_selection_mode?: string;

  // Memory lifecycle
  memory_extraction_enabled?: boolean;
  memory_cleanup_enabled?: boolean;
  memory_consolidation_enabled?: boolean;
  /** Let the pond rename conversations while idle. Never touches a name you typed. */
  session_titling_enabled?: boolean;
  memory_graph_enabled?: boolean;

  // Memory tuning
  memory_prune_threshold?: number;
  memory_archive_threshold?: number;
  memory_decay_base_half_life_days?: number;
  memory_decay_beta?: number;
  memory_cleanup_interval_hours?: number;
  memory_consolidation_interval_hours?: number;
  memory_consolidation_batch_size?: number;
  memory_consolidation_mode?: string;
  memory_extraction_max_facts?: number;
  memory_extraction_interval_secs?: number;

  // Scheduling tuning
  schedule_result_notify?: boolean;
  system_notices_enabled?: boolean;
  lone_voice_sets_reminders?: boolean;
  unseen_phone_remove_days?: number;
  unseen_phone_skip_days?: number;
  speak_unfetched_reminders?: boolean;
  notices_wait_in_quiet_hours?: boolean;
  schedule_max_concurrent?: number;
  schedule_max_runs_per_task?: number;

  // Context monitoring
  context_monitor_enabled?: boolean;

  // Cost comparison
  cloud_input_price_per_million?: number;
  cloud_output_price_per_million?: number;


  // Telemetry
  telemetry_enabled?: boolean;


  // Experimental
  multi_tool_enabled?: boolean;
  tool_call_validation?: boolean;
  tool_request_detection?: boolean;

  // Extension toggles
  ext_memory_enabled?: boolean;
  ext_schedule_enabled?: boolean;
  ext_weather_enabled?: boolean;
  /** Let the chat model ask structured questions mid-turn. */
  ext_questions_enabled?: boolean;
  ext_knowledge_enabled?: boolean;
  ext_system_enabled?: boolean;
  ext_device_enabled?: boolean;
  ext_sensor_enabled?: boolean;
  /** Delegation to saved agent roles. Ships OFF: read as `=== true` so absent means off. */
  ext_orchestrator_enabled?: boolean;
  /** Directions and ride-app links (adds two tool schemas). */
  ext_travel_enabled?: boolean;

  // Speaking and acting unprompted. Both ship OFF: read as `=== true` so absent means off.
  /** Unasked review and proposals; needs `ext_orchestrator_enabled` (runs as a delegated child). */
  proactive_review_enabled?: boolean;
  /** May the pond speak without having been spoken to? */
  unprompted_speech_enabled?: boolean;
  /** Quiet-hours start, local `"HH:MM"`; overrides every other speech setting. Wraps midnight
   *  when start > end; equal bounds or an unparseable value mean always silent. */
  quiet_hours_start?: string;
  /** End of the quiet-hours window, local `"HH:MM"`. See `quiet_hours_start`. */
  quiet_hours_end?: string;
  /** Comma-separated categories spoken unprompted (default "alert"); unknown ones match nothing. */
  unprompted_speech_categories?: string;

  // API keys are not here: see listSecretKeys / setSecret / deleteSecret (values are write-only).
  searxng_url?: string | null;
  /** Off by default. On, each web search sends the town from `weather_location_name` to Brave. */
  web_search_local_results?: boolean;

  // Data retention
  retention_event_log_days?: number;
  retention_sensor_days?: number;
  retention_session_messages_keep?: number;

  // Privacy / sensor access
  mic_enabled?: boolean;
  cameras_enabled?: boolean;
  cloud_fallback_enabled?: boolean;

  // Identity — home name
  home_name?: string;

  // Vision / cameras (on-device event detection)
  vision_enabled?: boolean;
  vision_camera_url?: string;
  vision_camera_id?: string;
  vision_fps?: number;
  vision_motion_threshold?: number;
  /** Seconds between camera events; the server clamps to 1..3600. */
  vision_event_cooldown_secs?: number;
  /** Detector confidence floor; the server clamps to 0.05..0.99. */
  vision_classifier_confidence?: number;
  vision_face_recognition_enabled?: boolean;
  vision_face_on_motion?: boolean;
  /** Empty records every kind of camera event. */
  vision_event_types?: string[];

  // Matter (smart-home fabric). No on/off toggle; a stored `matter_enabled` is ignored.
  matter_ws_url?: string;
  /** Whether the controller pairs over Bluetooth as well as over the network. */
  matter_ble_enabled?: boolean;

  // Inference stats display
  show_turn_stats?: boolean;

  // ── Network, security and other server settings ───────────────────────────
  // `catalogue.test.ts` fails if this type and the settings catalogue disagree.

  /** How hard outbound HTTP is gated. Server rejects anything else with 422. */
  network_mode?: "open" | "allowlist" | "offline";
  /** How hard the security policy bites. */
  security_policy_mode?: "off" | "audit" | "enforce";
  /** Ask the model whether the request was actually met before ending a turn. */
  goal_check_enabled?: boolean;
  /** Start the private mesh transport (needs a `mesh`-feature server build). */
  mesh_enabled?: boolean;
  /** Turn what the pond's own sensors report into per-member context items. */
  context_ingest_enabled?: boolean;
  /** Let the model read the personal-context corpus (adds two tool schemas). */
  ext_context_enabled?: boolean;
  /** Let a phone on the home network ask the pond to read a pairing code aloud. Ships ON. */
  spoken_pairing_codes?: boolean;
  /** Advertise over Bluetooth LE so a phone can set the pond up without a network. Ships ON. */
  ble_setup_enabled?: boolean;

  // Compaction — GIAP-owned history pruning
  hybrid_compaction_enabled?: boolean;
  summary_idle_secs?: number;
  compaction_verbatim_days?: number;

  // Retention — the unified events log
  retention_events_days?: number;
  retention_events_by_category?: Record<string, number>;
  retention_sensitive_days?: number;

  /** Turn cap for VOICE requests; never raised above `agent_max_turns`. */
  voice_max_turns?: number;
  /** ONNX detector that labels motion events. Needs a `vision-onnx` build. */
  vision_classifier_model?: string;
  /** Allow downloading picture support (vision encoder mmproj) on budgeted devices. */
  picture_support_download_enabled?: boolean;
}

/** Matter runtime: `enabled` = intent, `state` = reality (differ while starting or unreachable). */
export interface MatterStatus {
  enabled: boolean;
  url: string;
  state: "disabled" | "connecting" | "connected" | "unreachable";
  /** Present only when `state` is "unreachable". */
  error?: string;
}

// ── Consolidation ────────────────────────────────────────────
export type ConsolidationEventType =
  | "started"
  | "proposer_done"
  | "adversary_done"
  | "judge_done"
  | "applied"
  | "completed"
  | "error"
  | "cancelled";

/** What renaming one named conversation did. */
export interface RetitleOneResult {
  session_id: string;
  outcome: "retitled" | "skipped" | "unusable" | "cancelled";
  /** The new name, or null when nothing was written. */
  title: string | null;
  /** Present on "skipped" — why, in a stable slug. */
  reason?: string;
}

/** What asking for a re-titling pass answered. */
export interface RetitleResult {
  /** True when the titling job was asked to run its next pass now. */
  started: boolean;
  /** Why not, when false; a pond with no titling loop to wake is not a failure. */
  reason?: string;
}

export interface ConsolidationEvent {
  type: ConsolidationEventType;
  memory_count?: number;
  proposals?: unknown[];
  challenges?: unknown[];
  decisions?: unknown[];
  exchange?: unknown;
  result?: {
    exchanges: unknown[];
    accepted_count: number;
    rejected_count: number;
    duration_ms: number;
  };
  message?: string;
}

// ── Devices ───────────────────────────────────────────────────
export interface Device {
  id: string;
  name: string;
  device_type?: string;
  hostname?: string;
  /** The room this device is placed in; `null`/absent shows under "Unassigned". */
  room_id?: string | null;
  is_online: boolean;
  last_seen?: string;
  /** `set_device_state` verbs it accepts (`power`, `brightness`, …); a contact sensor has none. */
  capabilities?: string[];
  /** The address the server knows, when it knows one. */
  ip_address?: string;
  metadata?: Record<string, unknown>;
}

// ── Rooms ─────────────────────────────────────────────────────
export interface Room {
  id: string;
  name: string;
  created_at: string;
  /** Whether an unidentified guest voice may use devices in this room. */
  guest_accessible: boolean;
  /** Whether this caller may change `guest_accessible` (the owner); absent from a pond that does not say. */
  guest_access_editable?: boolean;
}

// ── Mesh ──────────────────────────────────────────────────────
// Mirrors 'pond_core::mesh::domain' + the /api/v1/mesh/* routes.
export interface MeshPeer {
  peer_id: string;
  trust_scope: "self_owned" | "circle";
  connected: boolean;
  credit_balance_millisats: number;
}

export interface MeshSelf {
  mesh_enabled: boolean;
  /** False when this pond-server was built without mesh support; absent from older servers. */
  mesh_compiled?: boolean;
  peer_id?: string;
  invite_url?: string;
}

/** Live, on-demand — not part of MeshPeer since it's queried over the mesh, not cached. */
export interface MeshPeerCapabilities {
  peer_id: string;
  inference_available: boolean;
  lightning_available: boolean;
}

/** Periodic settlement job status. Read-only: `millisats_per_token` is settings-API only. */
export interface MeshSettlementStatus {
  configured: boolean;
  millisats_per_token: number;
  peers: Array<{
    peer_id: string;
    pending_tokens: number;
    pending_millisats: number;
  }>;
}

// ── Factory reset ─────────────────────────────────────────────
export type FactoryResetStep =
  | "exporting"
  | "pausing"
  | "notifying_household"
  | "revoking_devices"
  | "erasing_data"
  | "speaking_goodbye"
  | "reopening_onboarding"
  | "forgetting_wifi";

export type FactoryResetStatus =
  | { active: false }
  | {
      active: true;
      current_step: FactoryResetStep;
      steps_completed: number;
      total_steps: number;
    };

// ── Schedules ─────────────────────────────────────────────────
export interface Schedule {
  id: string;
  name: string;
  label?: string;
  cron: string;
  /** Set when this schedule is a one-shot: fires once at this instant, then never again. */
  fire_at?: string | null;
  prompt: string;
  enabled: boolean;
  timezone?: string;
  kind?:
    | { type: "agent_prompt"; prompt: string }
    | { type: "webhook"; webhook_url: string }
    | { type: "routine"; actions: Array<{ type: string } & Record<string, unknown>> }
    | { type: "member_reminder"; profile_id: string; prompt: string };
  last_run?: string;
  next_run?: string;
  created_at?: string;
  /** Ask before running a fire time missed while the Pond was down. */
  ask_if_missed?: boolean;
  /** The missed fire time waiting for an answer. */
  missed_run?: { due_at: string } | null;
}

export interface ScheduleRun {
  id: string;
  schedule_id: string;
  status: "running" | "completed" | "failed" | "skipped";
  result?: string;
  error?: string;
  started_at: string;
  finished_at?: string;
  duration_ms?: number;
  /** Set on a missed run someone chose to make late: when it was originally due. */
  caught_up_from?: string;
}

/** Enriched schedule run for UI notification display. */
export interface ScheduleRunNotification {
  id: string;
  scheduleId: string;
  scheduleName: string;
  status: "running" | "completed" | "failed" | "skipped";
  result: string | null;
  error: string | null;
  startedAt: string;
  finishedAt: string | null;
  durationMs: number | null;
  read: boolean;
  /** First ~80 chars of result for preview */
  excerpt: string;
  /** Inferred recipe type from schedule name/prompt */
  recipe: string | null;
}

/**
 * One household notice from the Pond (`GET /notifications/history`, or live from
 * `/notifications/stream`), always under its household id: a device's own queued copy carries
 * `"{id}:{device}"`, which `historyId` maps back.
 */
export interface HouseholdNotice {
  id: string;
  /** `info`, `alert` or `action_required`; anything else renders as `info`. */
  category: string;
  title: string;
  body: string;
  /** RFC 3339, as the Pond stamped it. */
  timestamp: string;
  /** The payload: `open` names the screen a tap opens; `kind` names a system notice. */
  data: Record<string, unknown> | null;
  /** Whether this device marked it read. */
  read: boolean;
}

/** `GET /notifications/history`: the caller's own device id and what it may read, newest first. */
export interface NotificationHistoryResponse {
  device_id: string;
  notifications: HouseholdNotice[];
}

/** Context passed when navigating to Canvas to view a schedule debrief. */
export interface DebriefContext {
  type: "debrief";
  run: ScheduleRunNotification;
}

// ── Memory ────────────────────────────────────────────────────
export type MemorySegment =
  | "identity"
  | "preference"
  | "correction"
  | "relationship"
  | "project"
  // Written only by batch extraction, the one path that sees more than a single turn.
  | "routine"
  | "knowledge"
  | "context"
  // The member's profile headings: what they eat and need, their places, yearly dates, and
  // standing instructions to Goose.
  | "food_health"
  | "place"
  | "date"
  | "instruction";

/** One inference-spending background job in `GET /api/v1/lane`, as the lane sees it now. */
export interface LaneJobStatus {
  /** Stable wire name, and the path segment `runLaneJob` takes. */
  job: string;
  title: string;
  /** A loop for this job exists in this process. */
  present: boolean;
  /** It has asked the lane for the slot at least once since this pond started. */
  registered: boolean;
  enabled: boolean;
  /** Seconds since it last ran in this process; null means never. */
  since_last_run_secs: number | null;
  interval_floor_secs: number;
  idle_threshold_secs: number;
  /** Why it would not run right now, or null if it would. */
  blocked_by: string | null;
  /** Counters since startup. Only `lost_to_total` tells losing the tie-break from about to run. */
  granted?: number;
  /** Times the lane rang this job's bell because it should have been running. */
  nudged?: number;
  slot_busy?: number;
  refused_disabled?: number;
  refused_no_activity?: number;
  refused_still_active?: number;
  refused_interval_floor?: number;
  lost_to_total?: number;
  lost_to_most?: { job: string; times: number } | null;
  /** It is the one that would take the slot on the next tick. */
  would_run_next: boolean;
}

export interface LaneStatus {
  /** False when this process has no lane at all (CLI paths); not the same as an empty job list. */
  lane: boolean;
  jobs: LaneJobStatus[];
  would_run?: string | null;
  idle_reason?: string | null;
  idle_for_secs?: number;
  saw_activity_since_start?: boolean;
  slot_busy?: boolean;
  /** The job holding the inference slot right now, and for how long. */
  running?: string | null;
  running_title?: string | null;
  running_for_secs?: number | null;
  /** The embedding slot runs beside the lane, never holding its slot. */
  embedding_slot?: { running: boolean; running_for_secs: number | null };
}

/** What asking for a job to run now did. */
export interface LaneRunResult {
  lane: boolean;
  job: string;
  /** The job's loop was asked to take its next tick at once. */
  woken: boolean;
  /** Why not, when not. */
  reason?: string;
}

/** Memory extraction. `running` false: no engine here (CLI, no embedder), not "nothing left". */
export interface ExtractionStatus {
  sessions_total: number;
  sessions_pending: number;
  mode: string | null;
  last_pass_at: string | null;
  last_pass_windows: number | null;
  last_pass_written: number | null;
  /** Notes the last pass refused for carrying a date; the date survives only as a reminder row. */
  last_pass_dated: number | null;
  /**
   * Refused notes no stored reminder matched, i.e. dates lost; over-counts by design. With
   * `last_pass_reminders_lost` at 0 the model filed no reminder; above 0 the store refused it.
   */
  last_pass_dates_lost: number | null;
  /** Reminder rows the last pass wrote; a row a re-walk recognised is neither written nor lost. */
  last_pass_reminders_written: number | null;
  /** Reminder candidates that reached no store at all. */
  last_pass_reminders_lost: number | null;
  /** Store-wide count of sessions with no known owner, so never remembered (mostly voice). */
  unattributed_sessions: number | null;
  blocked_on: string | null;
  running: boolean;
}

export type MemoryTier = "short" | "long" | "permanent";
export type MemoryLifecycle = "active" | "archived" | "merged";

export interface MemoryFragment {
  id: string;
  content: string;
  source?: string;
  tags?: string[];
  created_at: string;
  segment?: MemorySegment;
  importance?: number;
  tier?: MemoryTier;
  lifecycle?: MemoryLifecycle;
  access_count: number;
  last_accessed_at?: string;
  superseded_by?: string;
}

// ── Semantic index coverage ───────────────────────────────────
// Mirrors `context_index_health` / `rebuild_context_index` (pond-api routes.rs). No index or
// embedder answers 200 with `indexed: false` and the counts absent, not zero.

/** The stores the index covers, spelled as the server spells them. */
export type ContextCorpus =
  | "memory"
  | "context"
  | "summary"
  | "personal"
  | "message"
  | "digest"
  | "story"
  | "report"
  | "notice"
  | "idea";

/** One store's share of the index. `coverage` is null when `rows` is 0 (0/0): render it as
 *  "nothing to index", never as a percentage. */
export interface ContextCorpusCoverage {
  corpus: ContextCorpus;
  /** Live rows in the source store that qualify for indexing. */
  rows: number;
  /** Unfiltered source-table row count; tells "empty" from "all excluded", never a denominator. */
  source_rows: number;
  /** `rows === 0` on a non-empty table: a filter excludes everything; re-embedding won't fix it. */
  structurally_excluded: boolean;
  /** Of those, the ones carrying a vector from the model currently configured. */
  indexed_rows: number;
  missing_rows: number;
  /** Rows with a vector from another embedder: they score plausibly but wrongly until rebuilt. */
  mismatched: number;
  coverage: number | null;
}

/** Where the Memory-role embedder is in its life: `chosen` waits for a quiet moment to load. */
export type EmbedderState = "off" | "chosen" | "loading" | "ready" | "failed";

/** Mirrors `embedder_status` in pond-api routes.rs; present whether or not an index exists. */
export interface EmbedderHealth {
  state: EmbedderState;
  /** The stamp on its vectors, which is not always the catalogue name (`embeddinggemma-2-256`). */
  model_id: string | null;
  /** The pond's own words for a failed load; null in every other state. */
  reason: string | null;
}

/** How much of what the pond knows retrieval can currently reach. */
export interface ContextIndexHealth {
  /** Absent from a pond that predates the live embedder switch. */
  embedder?: EmbedderHealth;
  indexed: boolean;
  /** Why there is nothing to report. Sent only when `indexed` is false. */
  reason?: string;
  model_id: string | null;
  dims: number | null;
  /** The three totals, summed across corpora. Absent when `indexed` is false. */
  rows?: number;
  matching?: number;
  mismatched?: number;
  missing?: number;
  coverage: number | null;
  corpora: ContextCorpusCoverage[];
}

export interface ContextCorpusCleared {
  corpus: ContextCorpus;
  cleared: number;
}

/** What one sync pass did, as counts rather than a success flag. */
export interface AccountSyncSummary {
  sources: number;
  unchanged: number;
  ingested: number;
  needs_reauth: number;
  failed: number;
  paused: number;
  /** Per-account breakdown of the totals. */
  per_source?: SourceSyncOutcome[];
}

/** One account's result from a sync pass. */
export interface SourceSyncOutcome {
  source_id: string;
  provider: string;
  kind: string;
  /** `ingested` | `unchanged` | `needs_reauth` | `failed` | `paused` */
  outcome: string;
  ingested: number;
}

/** One thing the pond read from a connected source. */
export interface ContextItem {
  id: string;
  source_id: string;
  /** `calendar`, `mail`, `camera`, `sensor`. */
  source_kind: string;
  /** `event`, `message`, `document`, `location`, `task`. */
  kind: string;
  title: string;
  body: string;
  occurred_at: string;
  participants: string[];
  /** Whether retrieval can currently reach it. */
  searchable: boolean;
}

/** A connected personal-context source, as the sources API reports it. */
export interface ContextSource {
  id: string;
  /** `calendar`, `mail`, `camera`, `sensor`. */
  kind: string;
  /** `google`, `icloud`, `fastmail`, `nextcloud`, `custom`, or a device id. */
  provider: string;
  profile_id: string;
  /** `connected` | `needs_reauth` | `error` | `paused` */
  status: string;
  /** RFC3339, or null when the pond has not reached this account yet. */
  last_sync: string | null;
  /** Whether this kind signs in to an account, as opposed to being on-pond. */
  needs_credentials: boolean;
  /** Everything stored from this source. */
  items: number;
  /** Of those, the ones still waiting to become searchable by meaning. */
  awaiting_index: number;
}

/** Result of emptying the index; lists every corpus, even those at zero. */
export interface ContextIndexRebuild {
  indexed: boolean;
  reason?: string;
  /** Vectors dropped per the DELETE; includes rows under corpus names no longer in `corpora`. */
  cleared: number;
  corpora: ContextCorpusCleared[];
}

// ── User Skills ───────────────────────────────────────────────
export interface UserSkill {
  id: string;
  name: string;
  description: string;
  /** Icon key from SKILL_ICONS (Skills.tsx) — cosmetic only. */
  icon: string;
  content: string;
  active: boolean;    // backend field name
  enabled?: boolean;  // alias — some code uses this; prefer active
  created_at?: string;
}

// ── Models ────────────────────────────────────────────────────

/** What runs a conversation model; absent on speech, voice and embedding rows. */
export interface ModelEngine {
  /** `llama_cpp`, `litert_lm`, `ollama` or `llamafile`; any other id is grouped as "other". */
  id: string;
  label: string;
  /** The extension it loads, e.g. `.gguf`; null for Ollama, which keeps its own store. */
  file_format: string | null;
  /** Its weights count against the pond's own memory budget. */
  in_process: boolean;
}

export type ModelProvenance = "catalogue" | "added" | "on_disk" | "ollama";

/** A helper (tool-call model, speech, embeddings) is never offered as conversation. */
export type ModelKind = "conversation" | "helper";

/** A download the pond runs, another program's store, or no source at all. */
export type ModelAcquire = "download" | "external" | "unavailable";

/** A separate download that extends a model. Picture support is the only kind. */
export interface ModelCompanion {
  kind: "pictures";
  label: string;
  size_bytes: number;
  /** `verifying`: the file is on disk and its hash is not yet checked. */
  state: "installed" | "available" | "downloading" | "verifying" | "not_on_this_device";
}

/** What a pick did on this class of machine; the server sends it only where it was measured. */
export interface ModelMeasured {
  device: "orin" | "desktop";
  summary: string;
  first_reply_s?: number;
  tokens_per_second_min?: number;
  tokens_per_second_max?: number;
  window_tokens?: number;
  /** `YYYY-MM-DD`. */
  measured_on: string;
}

/** Why GIAP suggests a model: shown, never imposed. */
export interface ModelRecommendation {
  rank: "primary" | "lighter" | "alternative";
  reason: string;
  measured?: ModelMeasured;
}

/** Why a pond cannot run a model's engine. */
export type ModelUnavailableReason = "litert_library_missing";

export interface ModelEntry {
  /** `"{category}/{name}"`, the key of the row and of its downloads (`DownloadEntry.model_id`). */
  id: string;
  provider: string;
  name: string;
  display_name?: string;
  /** What the household reads as the name; never a placeholder. */
  title?: string;
  is_active: boolean;
  ram_estimate_mb?: number;
  recommended_role?: string;
  /** Catalog-declared max context window (LLMs only); prefer it to guessing from `name`. */
  context_length?: number;
  /** Quantisation scheme, e.g. "Q4_K_M" — read from the model file's own header. */
  quantization?: string;
  downloaded?: boolean;
  description?: string;
  size_mb?: number;
  category?: string;
  filename?: string;
  url?: string;
  asr_language?: string;
  asr_size?: string;
  tts_engine?: string;
  config_filename?: string;
  engine?: ModelEngine;
  provenance?: ModelProvenance;
  kind?: ModelKind;
  acquire?: ModelAcquire;
  recommended?: ModelRecommendation;
  /** Separate downloads that extend the model; none means text only. */
  companions?: ModelCompanion[];
  /** False when this pond cannot run the model's engine; the pond refuses to fetch or use it. */
  available?: boolean;
  /** Why `available` is false. */
  unavailable_reason?: ModelUnavailableReason;
  /** The jobs the pond says this row is doing now, read from its settings. Absent on older ponds. */
  roles?: ModelUse[];
  /** The section the pond lists this row under. Absent on older ponds. */
  section?: ModelSection;
}

/** A job a model on the pond is doing: the first five held by a catalogue row, the rest by a model
 *  that works beside one (`pictures`, `drafter`) or by a camera model with no row. */
export type ModelUse =
  | "chat" | "tool" | "asr" | "tts" | "embedding" | "pictures" | "drafter" | "camera" | "faces";

/** The sections the Models page lists, in this order. */
export const MODEL_SECTIONS = [
  "conversation", "listening", "speaking", "memory", "pictures", "other",
] as const;
export type ModelSection = (typeof MODEL_SECTIONS)[number];

/** A model the pond has in use that is not a catalogue row: `helpers` of `GET /models/active-roles`. */
export interface HelperModel {
  id: string;
  /** Null when the pond has no name for it but the job's. */
  title: string | null;
  uses: ModelUse[];
  section: ModelSection;
  /** The catalogue row it works for, as `{category}/{name}`. */
  serves: string | null;
}

/** GET /api/v1/warmup — the boot/model-change prefix warm-up (see Agent::prewarm). */
export interface WarmupStatus {
  state: "warming" | "ready" | "skipped" | "failed";
  /** Present on skipped/failed. */
  reason?: string;
  /** Chat model the warm-up ran against ("" before the first run). */
  model: string;
  started_unix_ms: number;
  finished_unix_ms: number | null;
  elapsed_ms: number;
}

/** Mirrors `vision_encoder.rs::EncoderState`; closed so an unknown `kind` fails the shape check. */
export type EncoderState =
  | { kind: "unknown" | "not_declared" | "not_on_this_device" | "absent" | "verifying" }
  | { kind: "downloading"; done: number; total: number }
  | { kind: "ready"; bytes: number | null }
  | { kind: "failed"; reason: string; retry_at_unix_ms: number }
  | { kind: "blocked"; mode: string; host: string };

/** GET /api/v1/models/vision-status — picture support for the active chat model. */
export interface VisionStatus {
  model: string;
  state: EncoderState;
  size_bytes: number | null;
  /** Server-formatted copy for this state (sizes in MB); null for ready/unknown/not_declared. */
  message: string | null;
}

export interface ModelMemoryStatus {
  total_mb: number;
  available_for_llm_mb: number;
  loaded_model: string | null;
  /** What switching away from the model in use frees; absent from an older server. */
  reclaimable_mb?: number;
  /** The most this pond lets the models take: a desktop's memory less what it keeps for itself, or
   *  a budgeted device's own figure. `available_for_llm_mb` is what is left of it now. */
  budget_mb?: number;
  /** The room a Memory model has beside the conversation model, counting what the one in use gives
   *  back on a switch; null where the pond read nothing, absent from an older server. */
  embedder_room_mb?: number | null;
}

export interface ModelCapabilities {
  thinking: boolean;
  vision: boolean;
  audio_input: boolean;
  context_window_tokens: number;
  structured_output: boolean;
  tool_calling: boolean;
}

// ── Prompt Templates ──────────────────────────────────────────
export interface PromptTemplate {
  name: string;
  content: string;
  description?: string;
  is_system: boolean;
  /** User-edited: the startup factory reseed leaves this template alone. */
  is_customized?: boolean;
  /** Built-in template generation; an edited row keeps the one it was forked from. */
  factory_version?: number;
  updated_at?: string;
}

/** Mirrors `FACTORY_VERSION` in pond-core `user_data/domain/prompt_template.rs`; bump both. */
export const PROMPT_FACTORY_VERSION = 7;

/** True when the user's edit predates the current built-in; notice only, never overwrite it. */
export function promptTemplateIsOutdated(t: PromptTemplate): boolean {
  return (
    t.is_system === true &&
    t.is_customized === true &&
    (t.factory_version ?? 0) < PROMPT_FACTORY_VERSION
  );
}

// ── Agent ─────────────────────────────────────────────────────
export interface AgentTool {
  extension: string;
  name: string;
  description?: string;
}

export interface RecipeParameter {
  key: string;
  input_type?: "string" | "number" | "boolean" | "date" | "file" | "select";
  requirement?: "required" | "optional" | "user_prompt";
  description?: string;
  default?: string;
  options?: string[];
}

export interface RecipeExtensionSpec {
  type?: string;
  name: string;
  timeout?: number;
  bundled?: boolean;
}

export interface AgentRecipe {
  id?: string;
  name: string;
  description?: string;
  yaml: string;
  active?: boolean;
  created_at?: string;
  /** Parsed out of `yaml` server-side; present on list/create/update responses. */
  title?: string;
  parameters?: RecipeParameter[];
  extensions?: RecipeExtensionSpec[];
  activities?: string[];
  /** The member whose paired device first saved it; `null` when saved from no attributed device. */
  owner_profile_id?: string | null;
}

/** One problem `POST /recipes/validate` found, at the path of its field (`giap_role.activations[2].event.on`). */
export interface RecipeFieldError {
  path: string;
  message: string;
}

/** An activation as the validator reports it, tagged on `kind`. */
export type ValidatedActivation =
  | { kind: "delegated" }
  | { kind: "task_step" }
  | { kind: "schedule"; cron: string; brief: string; cooldown_secs: number }
  | { kind: "event"; on: string; brief: string; cooldown_secs: number }
  | { kind: "agent"; from: string[] };

export interface ValidatedRole {
  name: string;
  tool_groups: string[];
  activations: ValidatedActivation[];
  hooks: { before: string[]; after: Array<string | { hand_to: string }> };
  /** The role's own text, examples included; tool schemas are not counted. */
  preamble_chars: number;
}

/** A shipped agent template the pond offers, shown only when this pond can run it. Nothing runs until it is turned on. */
export interface AgentSuggestion {
  /** The template's name; the key the enable and dismiss routes take. */
  template: string;
  title: string;
  description: string;
  /** Why it fits this pond, in the pond's words. */
  why: string;
  /** What it uses that this pond has, such as presence or a camera. */
  needs: string[];
  /** When it would run, such as "Every weekday at 7:00". */
  activations_summary: string;
}

/** Where an agent's prefill (its saved start-up copy) stands; spellings are pond-core's `PrefillState`. */
export type PrefillStatus = "ready" | "building" | "queued" | "idle" | "not_built" | "failed";

export interface PrefillAgent {
  /** The agent's recipe name; a built-in is `long-task-planner`, `-worker` or `-verifier`. */
  agent: string;
  kind: "default" | "member";
  status: PrefillStatus;
  compiled_at: string | null;
  last_used_at: string | null;
}

/** What the compile pass is doing now; `current` is an agent or a prompt shape. */
export interface PrefillBuild {
  active: boolean;
  current: string | null;
  done: number;
  total: number;
}

/** Answer of `GET /agents/prefills`. */
export interface PrefillReport {
  building: PrefillBuild;
  /** Days unused before a copy is discarded and rebuilt on the agent's next run. */
  retention_days: number;
  agents: PrefillAgent[];
}

/** Where a long task is; spellings are pond-core's `LongTaskState`. */
export type LongTaskState =
  | "planning"
  | "running"
  | "awaiting_approval"
  | "paused"
  | "completed"
  | "failed"
  | "cancelled";

export type LongTaskStepState = "pending" | "running" | "completed" | "failed" | "skipped" | "awaiting_approval";

export interface LongTaskStep {
  key: string;
  /** The agent working the step: a recipe name, or `long-task-worker` and its kin. */
  role: string;
  state: LongTaskStepState;
  attempts: number;
  /** One line on how the step went, once it has. */
  summary: string | null;
  /** The pond's own reason, when the step failed. */
  failure: string | null;
}

/** What a step made; the body comes from the artifact route, never with the task. */
export interface LongTaskArtifact {
  id: string;
  task_id: string;
  step_key: string | null;
  kind: string;
  title: string;
  summary: string;
  tokens: number;
  created_at: string;
}

/** What a task is for; spellings are pond-core's `LongTaskKind`. */
export type LongTaskKind = "general" | "research";

/** A long task as the chat card shows it. */
export interface LongTask {
  id: string;
  goal: string;
  state: LongTaskState;
  /** Absent from an older pond, which only has general tasks. */
  kind?: LongTaskKind;
  /** How long the answer is meant to be; absent from an older pond. `auto` until its planner decides. */
  answer?: ResearchAnswer;
  /** A finished short answer's whole text, shown on the card; `null` for anything else. */
  answer_text?: string | null;
  origin_session_id: string | null;
  created_at: string;
  updated_at: string;
  finished_at: string | null;
  steps: LongTaskStep[];
  artifacts: LongTaskArtifact[];
  result_artifact_id: string | null;
  /** Where an open task waits; `null` once it has ended, and absent from an older pond. */
  queue?: LongTaskQueuePlace | null;
  /** A step is running but a person's turn has the model; it resumes after. Absent from an older pond. */
  paused_for_turn?: boolean;
  /** When the task answers with what it has found; `null` for a task with no time limit, absent from an older pond. */
  deadline?: string | null;
}

/** A task ahead in the line: one of the caller's own or the household's, or only a place another member holds. */
export type LongTaskAhead = { id: string; goal: string; state: LongTaskState } | { another_member: true };

/** One slot works the household's long tasks in the order they were asked for; 1 is the one under way. */
export interface LongTaskQueuePlace {
  position: number;
  of: number;
  ahead: LongTaskAhead[];
}

/** One web page a report cites. */
export interface LongTaskSource {
  title: string;
  url: string;
}

/** A task's whole report, from `GET /long-tasks/{id}/report`; `markdown` joins the summary and every section. */
export interface LongTaskReport {
  id: string;
  title: string;
  state: LongTaskState;
  kind: LongTaskKind;
  markdown: string;
  /** How many drafted sections the report was joined from. */
  sections: number;
  sources: LongTaskSource[];
  /** How many dated events it holds; a calendar file is offered only above 0. */
  calendar_events: number;
  /** The choices a compare step wrote as `## Option N:` sections. */
  options: ReportOption[];
  /** Pictures from the cited pages, kept and served by the pond. */
  images: ReportImage[];
}

/** One choice a task found, such as a car or a flat. `fields` keeps the step's order. */
export interface ReportOption {
  title: string;
  price?: string;
  link?: string;
  why?: string;
  fields: Array<[string, string]>;
  sources: LongTaskSource[];
}

/** A picture from a cited page. `src` is a pond path that needs the bearer token. */
export interface ReportImage {
  src: string;
  /** The line under the picture: its author and licence, or the site it came from. */
  credit: string;
  page: string;
  licence?: string;
  caption?: string;
  file_page?: string;
}

// ── Web watches and saved cards ───────────────────────────────

export interface WebWatchFilters {
  words?: string[];
  max_price?: number;
  min_year?: number;
  max_mileage?: number;
}

export interface WebWatchItem {
  title: string;
  price?: string;
  currency?: string;
  mileage?: string;
  year?: string;
  link?: string;
  image?: string;
}

/** A watch as `GET /web-watches` lists it. */
export interface WebWatch {
  id: string;
  title: string;
  address: string;
  looking_for: string;
  filters: WebWatchFilters;
  /** The filters in words, such as "subaru forester, up to 1,500,000". */
  filters_words: string;
  interval_hours: number;
  paused: boolean;
  items_count: number;
  matching_count: number;
  /** Failed checks in a row. */
  failures: number;
  last_checked_at: string | null;
  next_check_at: string;
  created_at: string;
  session_id: string | null;
}

export type WebWatchChange = {
  id: number;
  found_at: string;
  /** The change as one line: "Price down: 2017 Subaru Forester, KES 1,500,000 to KES 1,450,000". */
  line: string;
  /** What the member asked for, and so pushed at once rather than kept for the digest. */
  matched: boolean;
  item: WebWatchItem;
} & ({ kind: "new" } | { kind: "gone" } | { kind: "price_changed"; from: string; to: string });

/** One watch with what its last good check found and its newest changes. */
export interface WebWatchDetail extends WebWatch {
  items: WebWatchItem[];
  changes: WebWatchChange[];
}

/** `filters` replaces the whole set; `interval_hours` is held to 1 to 168 by the pond. */
export interface WebWatchEdit {
  looking_for?: string;
  filters?: WebWatchFilters;
  interval_hours?: number;
  paused?: boolean;
}

export type SavedFields =
  | { kind: "recipe"; servings?: string; time?: string; ingredients?: string[]; steps?: string[] }
  | {
      kind: "listing";
      price?: string;
      currency?: string;
      mileage?: string;
      year?: string;
      location?: string;
      link?: string;
      photos?: string[];
    }
  | { kind: "place"; address?: string; hours?: string; link?: string }
  | { kind: "report"; task_id?: string }
  | { kind: "note" };

export type SavedKind = SavedFields["kind"];

export interface SavedSource {
  title: string;
  url: string;
}

/** A kept card; `mine` says whether this member may change it, which only its owner may. */
export type SavedItem = SavedFields & {
  id: string;
  owner: string;
  title: string;
  body: string;
  collection?: string;
  shared: boolean;
  sources?: SavedSource[];
  session_id?: string;
  created_at: string;
  updated_at: string;
  mine: boolean;
};

export interface SavedCollection {
  name: string;
  count: number;
}

export type NewSavedItem = SavedFields & {
  title: string;
  body?: string;
  collection?: string;
  sources?: SavedSource[];
  session_id?: string;
};

/** `collection: null` takes the card out of its collection; leaving it out keeps it. */
export interface SavedItemEdit {
  title?: string;
  body?: string;
  collection?: string | null;
  shared?: boolean;
}

export type LongTaskExportFormat = "markdown" | "html" | "ics";

export interface LongTaskArtifactBody {
  id: string;
  title: string;
  kind: string;
  summary: string;
  body: string;
}

/** Answer of `POST /recipes/validate`: 200 whether or not the block is acceptable. */
export interface RecipeValidation {
  ok: boolean;
  role: ValidatedRole | null;
  errors: RecipeFieldError[];
}

// ── Chat / Streaming ──────────────────────────────────────────

/** A single image sent alongside a chat turn. `data` is raw base64 — NO `data:...;base64,` prefix. */
export interface ImageAttachment {
  data: string;
  mime_type: string;
}

/** A recording sent with a turn; raw base64, no `data:` prefix. `heard_as` is the client's own
 *  transcript, which the pond uses in place of Whisper's when the model cannot hear the clip. */
export interface AudioAttachment {
  data: string;
  mime_type: string;
  heard_as?: string;
}

/** Request body for POST /api/v1/chat/stream */
export interface ChatStreamRequest {
  message: string;
  session_id?: string;
  canvas_mode?: boolean;
  voice_mode?: boolean;
  images?: ImageAttachment[];
  audio?: AudioAttachment[];
  /** Ask the server to keep this turn running if the connection drops. */
  resumable?: boolean;
  /** The message is a research question: the pond starts deep research on it. */
  deep_research?: boolean;
  /** How long that research's answer should be; absent lets the pond decide from the question. */
  deep_research_answer?: ResearchAnswer;
}

/** How long a long task's answer should be: `auto` leaves it to the pond's reading of the ask. */
export type ResearchAnswer = "auto" | "short" | "report";

/**
 * Answer of `GET /long-tasks/deep-research`. `off` means the household switched long tasks or the
 * orchestrator off; `unidentified` means the pond cannot tell who is asking.
 */
export type DeepResearchAvailability =
  | { available: true }
  | { available: false; reason: "off" | "unidentified" };

/** What the server is still driving for a session, from `GET .../active-run`. */
export interface ActiveRun {
  run_id: string;
  session_id: string;
  state: "running" | "finished" | "failed" | "cancelled";
  started_at: string;
  /** Oldest frame still replayable. Anything before it is genuinely lost. */
  first_seq: number;
  last_seq: number;
  /** Identifies the server process. A different one means the run is gone. */
  epoch: string;
}

export type ChatEventType = "text" | "thinking" | "tool_call" | "tool_result" | "done" | "error" | "status" | "review_status" | "review_revision" | "tool_revision" | "turn_stats" | "turn_limit_reached" | "context_warning" | "subagent_progress" | "run_started" | "reattached" | "replay_gap" | "run_evicted" | "cancelled" | "question_answered";

/** One delegation's progress; spellings are pond-core's `SubagentStatus::as_str`. */
export type SubagentStatus =
  | "queued"
  | "running"
  | "tool"
  | "completed"
  | "cancelled"
  | "turn_budget_exhausted"
  | "failed";

/** Sent as the next user turn to resume after the turn budget ran out (no resume endpoint). */
export const CONTINUE_TURN_MESSAGE = "Continue where you left off.";

/** Per-turn inference stats; timing fields are null when the provider doesn't report them. */
export interface TurnStats {
  type: "turn_stats";
  ttft_ms: number | null;
  prefill_ms: number | null;
  decode_tok_per_sec: number | null;
  prefill_tok_per_sec: number | null;
  // `prefill_tok_per_sec` is over `prefilled_tokens`, not `prompt_tokens` (KV-cache reuse).
  // `reused_prefix_tokens === 0` on turn 2+ means the prefix is no longer token-stable.
  prefilled_tokens: number | null;
  reused_prefix_tokens: number | null;
  prompt_tokens: number;
  completion_tokens: number;
  context_used_tokens: number | null;
  context_limit_tokens: number | null;
  context_pct: number | null;
  model_load_ms: number | null;
  inference_count: number;
  // Null when no MTP drafter ran; optional because servers built before it omit the key.
  draft_accept_rate?: number | null;
}

/** Mid-stream frame when `should_compact` is true. Unlike `CompactionReport`, `turns_remaining`
 *  may be `TURNS_REMAINING_UNKNOWN` (clamp before printing) and `warning` may be null. */
export interface ContextWarning {
  type: "context_warning";
  utilization_pct: number;
  turns_remaining: number;
  avg_growth_rate: number;
  warning: string | null;
}

/** Sentinel the monitor uses for "growth rate unknown, so turns remaining is unknown". */
export const TURNS_REMAINING_UNKNOWN = 4294967295;

/** Response body of POST /api/v1/sessions/{session_id}/compact. */
export interface CompactionReport {
  session_id: string;
  /** "compacted" only when a pass actually persisted a new summary. */
  status: "compacted" | "skipped";
  /** Why it was skipped: monitor_disabled, compaction_disabled, not_under_pressure, no_summariser,
   *  already_running, cooling_down, nothing_to_summarise, preempted_by_turn, failed. */
  reason: string | null;
  outcome: string | null;
  context: {
    utilization_pct: number;
    /** `null` here where the SSE frame sends 4294967295. */
    turns_remaining: number | null;
    avg_growth_rate: number;
    should_compact: boolean;
    warning: string | null;
  };
}

/** Why a turn is waiting before its reply can start; spellings are the server's. */
export type WaitReason = "another_conversation" | "background_work" | "making_room";

export const WAIT_REASONS: readonly WaitReason[] = ["another_conversation", "background_work", "making_room"];

export function readWaitReason(v: unknown): WaitReason | undefined {
  return WAIT_REASONS.find((r) => r === v);
}

export interface ChatEvent {
  type: ChatEventType;
  /** On "status": set while the turn waits; a later frame without it ends the wait. */
  waiting?: WaitReason;
  content?: string;         // for "text" events
  token?: string;           // legacy backend alias for content
  tool?: string;            // for "tool_call" and "tool_result" events
  id?: string;              // tool call ID — for matching tool_call to tool_result
  input?: unknown;          // for "tool_call" events — model's tool call arguments
  /** On "question_answered": the batch of questions the typed message answered. */
  batch_id?: string;
  /** On the "done" that follows "question_answered": no turn ran; a waiting one carries on. */
  question_answered?: boolean;
  result?: unknown;         // for "tool_call" events
  /** On "tool_call": the text streamed since the previous tool call, which was the model at work, not the answer. */
  working_notes?: string;
  error?: string;           // for "error" events
  /** Optional MCP-APP UI rendering hint from backend */
  ui?: {
    card_type?: string;
    data?: Record<string, unknown>;
  };
  /** On "tool_result": shown for this turn only; history keeps a stub, so the card is never stored. */
  transient?: boolean;
  /** On "tool_result": what this tool call set up, or failed to. The only live source of receipts. */
  receipt?: NoteReceipt;
  /** Turn budget that was exhausted — present on "turn_limit_reached" events. */
  max_turns?: number;
  /** On "subagent_progress": the run; group tree nodes by it, not `role` (a role can repeat). */
  task_id?: string;
  /** On "subagent_progress": the delegated role, shown as the tree node's label. */
  role?: string;
  /** Present on "subagent_progress" events. */
  status?: SubagentStatus;
  /** A child's current tool name, or the pond's failure reason. Never the child's words or args. */
  detail?: string;
  done?: boolean;
  session_id?: string;      // present on done events
  model_role?: string;      // present on done events (chat | think | task)
  model_name?: string;      // present on done events — name of the model that responded
  usage?: {                 // token usage — present on done events when provider reports it
    prompt_tokens: number;
    completion_tokens: number;
  };
  /** Frame sequence from the SSE `id:` field (not the JSON body); a reattach resumes from it. */
  seq?: number;
  /** The turn this belongs to; on run_started, reattached, run_evicted, cancelled and done. */
  run_id?: string;
  /** On "run_started"/"reattached"; a new epoch means the remembered run died with the server. */
  epoch?: string;
  /** On "done": the turn was cancelled or timed out. */
  interrupted?: boolean;
  /** On "replay_gap": the oldest replayable frame; anything missed before it is lost. */
  first_available_seq?: number;
  /** On "replay_gap"/"run_evicted": what to do, which is always to reload the session. */
  advice?: string;
}

// ── Transcription ─────────────────────────────────────────────
export interface TranscribeResponse {
  text: string;
}

// ── Wake-word Calibration ────────────────────────────────────
export interface CalibrateResponse {
  transcript:    string;
  normalized:    string;
  /** The wake phrase as heard in this take; `null` when the take did not contain it. */
  heard:         string | null;
  /** Whether `heard` was new and became a trigger. */
  new_variant:   boolean;
  all_variants:  string[];
  sample_count:  number;
  target_count:  number;
  complete:      boolean;
}

// ── Auth / Handshake ──────────────────────────────────────────
// Mirrors `pond_core::ports::handshake::HandshakeResponse`.
export interface HandshakeResponse {
  accepted: boolean;
  session_token: string | null;
  refresh_token?: string | null;
  /** RFC3339 expiry of the session token. */
  expires_at?: string | null;
  hostname: string;
  server_version: string;
  capabilities: string[];
  rejection_reason: string | null;
}

/** Response from POST /api/v1/handshake/init. */
export interface ChallengeResponse {
  challenge_id: string;
  /** base64-encoded challenge bytes. */
  challenge: string;
  expires_at: string;
}

/** A phone asking to replace its remote identity, awaiting approval on this Pond. */
export interface RecoveryRequest {
  id: string;
  device: string;
  /** The name the household gave the phone; null when it could not be read. */
  deviceName: string | null;
  /** The start of the replacement's machine key, which the phone also shows. */
  keyPreview: string;
  approved: boolean;
  /**
   * Set once the household approved this recovery and the coordinator still refused it:
   * the coordinator's reason, e.g. `retired_capacity`, each with its own `remote.*` message.
   */
  refused?: string;
}

/** Response from the loopback-only GET /api/v1/handshake/pairing-code. */
export interface PairingCodeResponse {
  code: string | null;
  expires_at?: string;
  /** The household member a device pairing with this code becomes; null binds it to nobody. */
  profile_id?: string | null;
  /** Where a phone connects and which key it pins; sent only on this host-only route. */
  pairing: PairingMaterial;
}

/** Whose a device pairing with a new code becomes: a named member, or explicitly nobody. */
export type PairingCodeBinding = { profile_id: string } | { unattributed: true };

export interface PairingMaterial {
  hostname: string;
  /** LAN IPv4 for phones that cannot resolve `<hostname>.local`; null without a LAN route. */
  lan_address: string | null;
  /** Tailscale IPv4, reachable from outside the house. Null unless this Pond is on a tailnet. */
  tailnet_address: string | null;
  https_port: number | null;
  tls_spki_sha256: string | null;
}

// ── Model Role Assignments ────────────────────────────────────
export interface ModelRoleAssignment {
  provider: string;
  model: string;
}

export interface ModelActiveRoles {
  chat:       ModelRoleAssignment | null;
  tool:       { model: string | null } | null;
  asr:        ModelRoleAssignment | null;
  tts:        ModelRoleAssignment | null;
  embedding:  ModelRoleAssignment | null;
  /** Models in use beside the catalogue rows. Absent on older ponds. */
  helpers?:   HelperModel[];
}

// ── Sessions ──────────────────────────────────────────────────
export interface SessionSummary {
  id: string;
  title?: string;
  /** How the conversation opened, for a history card. Absent on older servers. */
  preview?: string;
  created_at: string;
  updated_at: string;
  message_count?: number;
  total_prompt_tokens?: number;
  total_completion_tokens?: number;
  model_name?: string;
  /** Where the conversation started. Absent on rows older than the field. */
  surface?: SessionSurface;
}

export type SessionSurface = "phone" | "desktop" | "cli" | "pond" | "room" | "schedule" | "goose";

export type NoteFromKind = "schedule" | "reminder" | "task" | "lookup" | "watch" | "heartbeat" | "suggestion";

export type ReceiptKind = "reminder" | "todo" | "timer" | "schedule" | "watch" | "task" | "standing";

/** What a tool call set up. Stored with the reply, never inferred from its words. */
export interface NoteReceipt {
  kind: ReceiptKind;
  outcome: "set" | "not_set";
  what: string;
  id?: string;
  /** Why it was not set; present on `not_set`. */
  reason?: string;
}

export type SuggestionState = "open" | "done" | "dismissed";

export interface NoteSuggestion {
  noticed: string;
  action: string;
  prompt: string;
  state: SuggestionState;
  suggestion_id?: string;
}

/** A quiet annotation the pond stored with a message. */
export interface MessageNote {
  from?: { kind: NoteFromKind; label: string; ref_id?: string };
  receipts?: NoteReceipt[];
  suggestion?: NoteSuggestion;
}

export interface OfferAnswer {
  state: SuggestionState;
  prompt?: string;
}

// ── Pairing lock ──────────────────────────────────────────────
export interface PairingLock {
  locked: boolean;
  /** False when `locked` is on but nothing holds a phone: the main member has no phone and no PIN. */
  enforced: boolean;
  owner_profile_id: string | null;
  has_recovery_pin: boolean;
  owner_has_a_phone: boolean;
  min_pin_digits: number;
  /** True only for a caller who may change the lock and answer requests. */
  can_change: boolean;
}

export interface PairingRequest {
  id: string;
  device_name: string;
  client_type: string;
  created_at: string;
  expires_at: string;
}

// ── Reliability (My Pond) ─────────────────────────────────────
export interface ReliabilityReport {
  days: number;
  notices: {
    queued: number;
    woken: number;
    fetched: number;
    fetched_within_a_minute: number;
    fetched_after_an_hour: number;
    shown: number;
    opened: number;
    spoken: number;
  };
  turns: { asked: number; answered: number };
  phones: { paired: number; test: number; unseen: number; with_push_token: number };
  stops: number;
  android_push_key: boolean;
  apple_push_key: boolean;
}

export interface UsageSummary {
  total_prompt_tokens: number;
  total_completion_tokens: number;
  total_tokens: number;
  session_count: number;
  cloud_input_price_per_million?: number;
  cloud_output_price_per_million?: number;
}

export interface SessionMessageToolCall {
  id: string;
  name: string;
  arguments: string;
}

/** A persisted image on a session message; `url` is relative to the API base. */
export interface SessionMessageImage {
  id: string;
  mime_type: string;
  byte_size: number;
  url: string;
}

export interface SessionMessage {
  id: string;
  session_id: string;
  role: "user" | "assistant" | "tool";
  content: string;
  created_at: string;
  /** Present on role="assistant" messages that invoked tools. */
  tool_calls?: SessionMessageToolCall[];
  /** Present on role="tool" messages — links back to the tool_call id. */
  tool_call_id?: string;
  /** Present on messages (typically role="user") that had images attached. */
  images?: SessionMessageImage[];
  /** Reasoning passages in order, if `persist_thinking` was on; absent (not `[]`) if unrecorded. */
  thinking?: string[];
  /** On a role="tool" row whose result is not kept: `content` holds only a stub naming the sources. */
  transient?: boolean;
  /** Training-feedback vote: true keeps it as training data, false excludes it, null = no vote. */
  liked?: boolean | null;
  /** The one-line correction a member gave this reply. */
  correction?: ReplyCorrection;
  /** Where the message came from, what it set up, or an offer it makes. */
  note?: MessageNote;
}

/** A correction of a reply, and the lesson Goose kept from it; `lesson` is absent once it is gone, or if Goose already knew it. */
export interface ReplyCorrection {
  text: string;
  lesson?: { id: string; text: string };
}

// ── HuggingFace / Model Download ──────────────────────────────
export interface HfModel {
  id: string;
  downloads: number;
  likes: number;
  tags: string[];
  url: string;
}

export interface HfModelFile {
  filename: string;
  size_mb?: number;
  url: string;
  /** The picture add-on a download of this file brings. Null where the pairing is not known, and on
   *  a device that carries no add-ons. */
  pictures?: { size_bytes: number; label: string } | null;
}

/** Which file of a model a download is. */
export type DownloadPart = "model" | "pictures";

export interface DownloadEntry {
  /** The tracker key, which pause, resume and stop name. */
  filename: string;
  category: string;
  downloaded_bytes: number;
  total_bytes: number | null;
  /** `paused` keeps the partial file where `resumable`; `cancelled` deletes it. */
  status: "downloading" | "paused" | "done" | "error" | "cancelled";
  /** The row this file belongs to, `"{category}/{name}"`. */
  model_id?: string;
  part?: DownloadPart;
  /** Why it stopped, on an `error` entry: a sentence for the household, shown as given. */
  error?: string;
  /** Whether a pause keeps the partial file to resume from: true for a Hugging Face transfer, false for
   *  any other host, whose pause discards it and whose resume starts again from the beginning. */
  resumable?: boolean;
  /** Set while a `downloading` transfer waits to reconnect after its connection dropped. */
  reconnecting?: { attempt: number; max_attempts: number };
}

/** The server's answer to pausing, resuming or stopping a model's download: each part it moved. */
export interface DownloadControlResult {
  status: string;
  files?: { filename: string; status?: string; error?: string }[];
}

/** The server's answer to a download request: what it will fetch, before anything starts. */
export interface DownloadStarted {
  /** `download_started`, or `already_downloading` when every file asked for was already coming down. */
  status: string;
  model_id?: string;
  parts?: { part: DownloadPart; filename: string; size_bytes: number | null }[];
  /** `text_only`, `not_on_this_device`, `installed`, `included` or `left_out`. */
  pictures?: string;
  /** The household's sentence, e.g. "Downloading Gemma 4 E4B (4.2 GB) and picture support (945 MB)". */
  message?: string;
}

// ── Disk cleanup / usage ─────────────────────────────────────
export interface RemovedBlob {
  path: string;
  category: string;
  bytes: number;
}

export interface CleanupResponse {
  reclaimed_bytes: number;
  removed: RemovedBlob[];
}

export interface DiskUsage {
  total_bytes: number;
  by_category: Record<string, number>;
  hf_cache_bytes: number;
  incomplete_bytes: number;
}

// ── Ollama ────────────────────────────────────────────────────
export interface OllamaModel {
  name: string;
  size?: number;           // bytes
  modified_at?: string;
  details?: {
    family?: string;
    parameter_size?: string;
    quantization_level?: string;
  };
}

// ── Llamafile GitHub Releases ─────────────────────────────────
export interface LlamafileRelease {
  name: string;            // filename e.g. "gemma-2b-it.llamafile"
  size_mb?: number;
  download_url: string;
  tag: string;             // GitHub release tag e.g. "0.9.1"
}

// ── Extensions / Tools ───────────────────────────────────────
export interface Extension {
  name: string;
  kind: string;
  description: string;
  tools: string[];
  enabled: boolean;
  /**
   * Whether the extension runs: "connected" (with tools), "no_tools" (running, with no tools
   * here on purpose), "error" (failed to start), or "disabled".
   */
  status?: string;
  /** Last error message if status is "error" */
  last_error?: string | null;
  /** For "no_tools", the extension's own explanation; absent when it gave none. */
  status_reason?: string | null;
}

export interface AddExtensionRequest {
  name: string;
  kind: string;
  command?: string;
  uri?: string;
  description?: string;
  args?: string[];
  env?: Record<string, string>;
}

/** One answer a `choice` takes. */
export interface SecretOption {
  value: string;
  label: string;
  description?: string;
}

export interface SecretRequirement {
  key: string;
  display_name: string;
  description: string;
  required: boolean;
  /** `choice`: one of `options`; not a secret, so its value is read back and shown. */
  kind: 'api_key' | 'oauth_flow' | 'generic' | 'choice';
  /** For a `choice`: its answers, the first being what applies until one is saved. */
  options?: SecretOption[];
  /** Kept under "Developer settings": for bringing your own credentials or overriding a default. */
  advanced?: boolean;
  /** Used by the host only, never put in the extension's environment. */
  host_only?: boolean;
}

/**
 * The built-in web search as `GET /api/v1/marketplace` reports it: `on` with Knowledge on and a
 * Brave key stored, `needs_key` with no key, `knowledge_off` with the Knowledge extension off.
 */
export type BuiltInSearchState = "on" | "needs_key" | "knowledge_off";

export interface MarketplaceExtension {
  id: string;
  name: string;
  description: string;
  kind: string;
  command?: string;
  args: string[];
  uri?: string;
  category: string;
  author: string;
  tools: string[];
  featured: boolean;
  /** A capability the Pond ships itself that already does this extension's job. */
  built_in?: "web_search" | null;
  /** That capability's state on this Pond; present only with `built_in`. */
  built_in_state?: BuiltInSearchState;
  required_secrets: SecretRequirement[];
}

// ── Activity / Logs ──────────────────────────────────────────
// Mirrors GET /api/v1/activity and GET /api/v1/activity/summary.

export type EventCategory =
  | "agent" | "tool" | "inference" | "sensor"
  | "camera" | "device" | "auth" | "network" | "system";

export type PrivacySensitivity = "public" | "internal" | "sensitive" | "secret";

export type AttributeValue =
  | { bool: boolean }
  | { int: number }
  | { float: number }
  | { text: string };

export interface ActivityEvent {
  // The backend sends no row id; consumers derive their own React key.
  id?: string;
  timestamp: string;
  category: EventCategory;
  action: string;
  privacy_sensitivity: PrivacySensitivity;
  session_id?: string | null;
  trace_id?: string | null;
  attributes: Record<string, AttributeValue>;
}

export interface ActivityResponse {
  count: number;
  events: ActivityEvent[];
}

export interface ActivitySummary {
  window: string;
  since: string;
  total: number;
  /** True when the server stopped counting at its row cap, so `total` is a floor. */
  truncated?: boolean;
  by_category: Record<string, number>;
}

export interface ActivityQueryParams {
  limit?: number;
  since?: string;
  category?: EventCategory;
  session_id?: string;
}

export interface LogEntry {
  id: number;
  timestamp: string;
  level: string;      // INFO | WARN | ERROR
  source: string;
  message: string;
  metadata?: string;  // JSON string
}

// ── Face Recognition models (auto-managed status) ──────────────
// GET /api/v1/faces/models; read-only, the server fetches the files on first boot (`face-onnx`).
export interface FaceModelEntry {
  name: string;        // file basename, e.g. "w600k_r50.onnx"
  label: string;       // human-readable, e.g. "ArcFace R50"
  role: "embedding" | "detector" | "antispoof";
  expected_mb: number;
  size_mb: number | null;   // null when missing on disk
  downloaded: boolean;
  path: string | null;
}

export interface FaceModelsResponse {
  feature_enabled: boolean;  // false when pond-server lacks --features face-onnx
  models_dir: string | null;
  models: FaceModelEntry[];
}

// ── Web search ────────────────────────────────────────────────
export type WebSearchStatus = "ok" | "not_configured" | "rejected" | "quota" | "unverified";

/** `GET /api/v1/web-search`. The key itself is never returned. */
export interface WebSearchState {
  provider: "brave";
  configured: boolean;
  status: WebSearchStatus;
  /** Absent from a pond older than local places. `town` is what a search would send. */
  local_results?: { enabled: boolean; town: string | null };
}

/** `PUT /api/v1/web-search/key` when the key was stored. A key Brave refused is a 422 instead. */
export interface WebSearchKeyStored {
  configured: true;
  status: "ok" | "quota" | "unverified";
}

/** The 422 body of `PUT /api/v1/web-search/key`; nothing was stored. */
export interface WebSearchKeyRejected {
  error: string;
}

/** One result of a `search` card. */
export interface WebSearchHit {
  title: string;
  url: string;
  domain: string;
  snippet: string;
}

/** One place of a `search` card's optional `places`, present only when local places answered. */
export interface WebSearchPlace {
  name: string;
  /** May be empty. */
  url: string;
  snippet: string;
  /** What Brave's web search knows of the place; each present only when known. */
  address?: string;
  /** The day Brave reports and its hours: "Monday 07:00 to 22:00". */
  hours?: string;
  phone?: string;
  /** "4.5 of 5 from 120 reviews". */
  rating?: string;
}

/** One row of a `search` card's optional `news`, present only when Brave added news. */
export interface WebSearchNews {
  title: string;
  url: string;
  domain: string;
  publisher: string;
  /** `YYYY-MM-DD`, or Brave's relative age ("2 days ago"); null when undated. */
  date: string | null;
  /** Only ever a thumbnail on Brave's image proxy; null without one. */
  thumbnail: string | null;
  breaking: boolean;
}

/** One row of a `search` card's optional `videos`, present only when Brave added videos. */
export interface WebSearchVideo {
  title: string;
  url: string;
  domain: string;
  duration: string | null;
  creator: string | null;
  date: string | null;
  /** Only ever a thumbnail on Brave's image proxy; null without one. */
  thumbnail: string | null;
}

/** One picture of a `pictures` card, from `show_pictures`. */
export interface WebPicture {
  title: string;
  /** The page the picture is on. */
  url: string;
  domain: string;
  /** Brave's proxied thumbnail, never the original image. */
  thumbnail: string;
  width: number | null;
  height: number | null;
}

// ── API Error ─────────────────────────────────────────────────
export class ApiError extends Error {
  constructor(
    public readonly status: number,
    message: string,
    /** Machine-readable `code` of a structured `{error, code}` body, e.g. "vision_not_ready". */
    public readonly code?: string,
    /** The full parsed error body, for a caller that needs more than `code`. */
    public readonly body?: unknown,
  ) {
    super(message);
    this.name = "ApiError";
  }
}

/** A pending suggestion from the pond; mirrors `proposal_json` in pond-api routes.rs. */
export interface Proposal {
  id: string;
  summary: string;
  rationale: string;
  confidence: number;
  profile_id: string | null;
  created_at: string;
  expires_at: string;
  /** Mirrors the Rust `TaskKind`, serde-tagged on "type". */
  proposed_action:
    | { type: "agent_prompt"; prompt: string }
    | { type: "webhook"; url: string }
    | { type: "sensor_trigger"; device_id: string; signal: string };
  trigger: {
    kind: string;
    source_id: string | null;
    signal: string | null;
    observed_at: string;
  };
}

export interface ProposalList {
  profile_id: string | null;
  proposals: Proposal[];
}

/**
 * A question the household might ask, from `GET /api/v1/suggestions`. Addressed to nobody (no
 * expiry, no `profile_id`): the tap is the consent, so its route needs no session or member.
 */
export interface Suggestion {
  /** Stable per KIND, so muting one mutes the same one tomorrow. */
  id: string;
  /** The sentence shown AND the prompt sent. One string, deliberately. */
  prompt: string;
  /** The measured fact behind it. Never blank. */
  because: string;
  /** The tool group that can answer `prompt`. */
  answered_by: string;
}

/** Why one suggestor produced nothing, so quiet can be told from broken. */
export interface SuggestionConsidered {
  id: string;
  silent_because: string | null;
}

export interface SuggestionList {
  suggestions: Suggestion[];
  considered: SuggestionConsidered[];
  audience: "personal" | "shared";
}

/** Approve or reject. The server accepts no third value. */
export type ProposalDecision = "approve" | "reject";

// ── Time and place ──────────────────────────────────────────

/** A zone, the offset it is on today, and the place its name implies. */
export interface ZoneChoice {
  zone: string;
  /** e.g. "+03:00". Resolved for today — an offset is not fixed per zone. */
  offset: string;
  /** e.g. "Nairobi". Empty for zones like UTC that are not places. */
  place: string;
}

/** How the pond worked out where it is. */
export type PlaceSource = "timezone" | "geocoded" | "device" | "network";

/** The result of one detection pass. */
export interface DetectedPlace {
  name: string;
  latitude: number;
  longitude: number;
  timezone: string;
  source: PlaceSource;
  /** Whether this is a fact rather than a good guess. */
  certain: boolean;
  has_coordinates: boolean;
  /** Why there are no coordinates, when there are none. Shown as-is. */
  note: string | null;
}

// ── Audio devices (`GET /api/v1/audio/devices`), mirroring pond-core's `audio_device` ──

export type AudioDirection = "input" | "output";

export type AudioDeviceKind = "sound_server" | "hardware" | "bluetooth" | "raw" | "virtual";

/** What briefly opening a device found. A microphone is measured for level, never recorded. */
export type AudioProbeOutcome =
  | { result: "hearing"; level_dbfs: number }
  | { result: "silent" }
  | { result: "accepting" }
  | { result: "stalled" }
  | { result: "failed"; reason: string }
  | { result: "untested" };

export interface AudioDevice {
  id: string;
  label: string;
  is_default: boolean;
  kind: AudioDeviceKind;
  /** Plugged in by the household (a USB card), as opposed to built into the board. */
  plugged_in?: boolean;
}

export interface ProbedAudioDevice extends AudioDevice {
  outcome: AudioProbeOutcome;
}

export type AudioChoiceBasis =
  | "pinned"
  | "system_default"
  | "plugged_in"
  | "heard"
  | "fallback"
  | "best_effort"
  | "no_device"
  | "mic_off"
  | "not_tested";

export interface AudioChoice {
  direction: AudioDirection;
  device: AudioDevice | null;
  outcome: AudioProbeOutcome;
  basis: AudioChoiceBasis;
  pinned: string | null;
  devices: ProbedAudioDevice[];
  /** The device at the other end of the sound test that proved this one, by label. */
  heard_with?: string | null;
  /** A sound test ran and no microphone heard any speaker. */
  unheard?: boolean;
}

/** A level the pond raised so its test sound was heard. */
export interface AudioLevelChange {
  /** The device, as the board's sound server names it. */
  device: string;
  what: "volume" | "mute";
  from: string;
  to: string;
}

/** What the pond told the board's sound server, so other programs default to the same pair. */
export interface SoundServerDefaults {
  server: string;
  speaker: string | null;
  mic: string | null;
  problems: string[];
}

export interface AudioDeviceStatus {
  input: AudioChoice;
  output: AudioChoice;
  updated_at_ms: number;
  /** `voice` when the voice session chose (it owns the microphone), `serve` otherwise. */
  source: string;
  pid: number;
  raised?: AudioLevelChange[];
  sound_server?: SoundServerDefaults | null;
}

// ── Connections (docs/architecture/pond-connections.md) ──────────────────────

export type WifiState = "connected" | "disconnected" | "unavailable";
export type WifiSecurity = "open" | "wep" | "wpa" | "wpa2" | "wpa3" | "enterprise";

/** What the OS lets the pond do about Wi-Fi; `reason` says why not when `available` is false. */
export interface ConnectionCapability {
  available: boolean;
  reason: string | null;
}

export interface WifiLink {
  state: WifiState;
  ssid: string | null;
  address: string | null;
  /** A percentage, 0 to 100. */
  signal: number | null;
  capabilities: {
    scan: ConnectionCapability;
    join: ConnectionCapability;
    forget: ConnectionCapability;
  };
  /** Why `state` is `unavailable`. */
  reason?: string | null;
}

export interface EthernetLink {
  interface: string;
  link: "up" | "down";
  address: string | null;
  speed_mbps: number | null;
}

export type BluetoothState = "off" | "serving" | "advertising" | "unavailable";

export interface BluetoothLink {
  enabled: boolean;
  state: BluetoothState;
  reason: string | null;
  advertising_as: string | null;
  session_open: boolean;
}

export interface Connections {
  hostname: string;
  https_port: number | null;
  wifi: WifiLink;
  ethernet: EthernetLink[];
  bluetooth: BluetoothLink;
  /** Whether this caller may use the Wi-Fi write routes. Who the caller is, not what the OS allows. */
  can_change: { allowed: boolean; reason: string | null };
}

export interface WifiNetwork {
  ssid: string;
  security: WifiSecurity;
  /** A percentage, 0 to 100. */
  signal: number;
  known: boolean;
  current: boolean;
}

export interface WifiJoinRequest {
  ssid: string;
  /** Left out for an open network. */
  passphrase?: string;
  hidden: boolean;
}

export interface WifiJoinResult {
  ssid: string;
  address: string;
  https_port: number | null;
  hostname: string;
}

/** The setup card's state. Never its code. */
export interface SetupStatus {
  id: string;
  claimed: boolean;
  claimed_at: string | null;
  claimed_by_this_device: boolean;
}

/** The `{"error": "<code>"}` values the connections routes answer with. */
export type ConnectionErrorCode =
  | "not_allowed"
  | "not_permitted"
  | "unsupported"
  | "busy"
  | "in_use"
  | "wrong_password"
  | "not_found"
  | "timeout"
  | "no_address"
  | "invalid_request"
  | "unsupported_security";

/** The household's own ngrok tunnel, the alternative to the built-in remote network. */
export interface NgrokTunnelConfig {
  enabled: boolean;
  endpoint: "tcp" | "tls";
  /** The reserved domain a TLS endpoint needs. */
  domain?: string;
  /** A reserved TCP address, `host:port`; without one ngrok picks a new one each start. */
  remoteAddr?: string;
}

export type NgrokTunnelStatus =
  | { state: "off" }
  | { state: "starting" }
  | { state: "running"; address: string }
  | { state: "failed"; reason: string };

/** `GET /api/v1/remote-access/route`: which way phones reach the Pond from outside. */
export interface RemoteRouteState {
  route: "built_in" | "ngrok";
  tokenSet: boolean;
  reserved: boolean;
  status: NgrokTunnelStatus;
  fallback: string | null;
  builtInRunning: boolean;
}

export interface NgrokTunnelState {
  config: NgrokTunnelConfig;
  /** A new address phones have not learned; the built-in network stands in meanwhile. */
  fallback?: string | null;
  tokenSet: boolean;
  status: NgrokTunnelStatus;
}

// ── Household roles & guest device access ───────────────────────
export type HouseholdRole = "owner" | "member" | "guest" | "developer";

export interface HouseholdProfile {
  id: string;
  display_name: string;
  avatar_emoji: string;
  preferences: Record<string, string>;
  role: HouseholdRole;
  /** Only meaningful for `role: "guest"`; `null` means access never expires on its own. */
  guest_until: string | null;
  created_at: string;
  updated_at: string;
}

// The idea engine's routes under `/api/v1/me`, as docs/architecture/idea-engine.md section 11 gives them.

export type AnchorKind = "event" | "trip" | "purchase" | "project" | "interest" | "standing";
/** The kinds a member may add; the standing one belongs to the pond. */
export type NewAnchorKind = Exclude<AnchorKind, "standing">;
export type AnchorState = "candidate" | "active" | "ended" | "stopped" | "faded";
export type SpecialistId = "budget" | "work" | "trip" | "hunt";

/** One fact an anchor or a deliverable holds, and where it came from. */
export interface AnchorFact {
  label: string;
  value: string;
  source: string;
}

export type DeliverableKind = "dossier" | "plan" | "shortlist" | "digest" | "checklist";
export type DeliverableState = "queued" | "making" | "ready" | "unsure" | "rejected" | "archived";

/** A deliverable as an anchor lists it. `unseen` is only ever true for its owner. */
export interface DeliverableSummary {
  id: string;
  kind: DeliverableKind;
  slot: string;
  title: string;
  state: DeliverableState;
  hook: string;
  version: number;
  changed: string;
  unseen: boolean;
}

export type EngineJobKind =
  | "deliverable"
  | "fact_sheet"
  | "memory"
  | "consolidation"
  | "heartbeat"
  | "capture"
  | "ledger"
  | "rule"
  | "questions";
export type EngineJobState = "queued" | "running" | "passed" | "unsure" | "dropped" | "failed" | "cancelled";

/** A long-task step of an engine job, labelled by the pond in words a member reads. */
export interface EngineJobStep {
  key: string;
  role: string;
  label: string;
  state: "pending" | "running" | "completed" | "failed" | "skipped" | "awaiting_approval";
  summary: string | null;
}

/** The open job an anchor or deliverable shows; `steps` only on a whole anchor. */
export interface EngineJobSummary {
  kind: EngineJobKind;
  subject: string;
  state: "queued" | "running";
  rounds: number;
  steps?: EngineJobStep[];
}

/** What an option leads to, shown only when options are hard to tell apart by their labels. */
export type QuestionPreview =
  | { kind: "draft"; text: string }
  | { kind: "place"; name: string; price?: string; url?: string; image_url?: string }
  | { kind: "table"; columns: string[]; rows: string[][] };

export interface QuestionOption {
  label: string;
  /** One line on what choosing it means; empty on questions stored before descriptions. */
  description: string;
  preview?: QuestionPreview;
}

/** The structured question shape: docs/architecture/structured-questions.md section 1. */
export interface QuestionDraft {
  /** A chip of at most 12 characters naming what is asked; empty on older questions. */
  header: string;
  text: string;
  /** Two to four options. "Other" is never among them: every surface offers it as free text. */
  options: QuestionOption[];
  /** The place of Goose's pick, shown first and marked Recommended. */
  recommended?: number;
  multi: boolean;
}

export interface QuestionView extends QuestionDraft {
  id: string;
  /** The plan detail it settles; background questions only. */
  gap?: string;
}

export interface Anchor {
  id: string;
  kind: AnchorKind;
  title: string;
  state: AnchorState;
  starts_at: string | null;
  ends_at: string | null;
  place: string | null;
  facts: AnchorFact[];
  agent: SpecialistId | null;
  origin: "chat" | "capture" | "interest" | "you" | "goose";
  /** Why Goose thinks this is real, for a candidate. */
  why: string;
  confirmed_at: string | null;
  ended_at: string | null;
  created_at: string;
  updated_at: string;
  /** False when another member shared it: the caller reads it and answers its questions only. */
  mine: boolean;
  /** The caller's own id when `mine`, so a share list can leave the owner out; else null. */
  owner_id?: string | null;
  shared_by: string | null;
  shares: string[];
  deliverables: DeliverableSummary[];
  open_questions: number;
  job: EngineJobSummary | null;
  /** Only on `GET /me/anchors/{id}` and the answers that return a whole anchor. */
  questions?: QuestionView[];
}

export interface NewAnchor {
  kind: NewAnchorKind;
  title: string;
  starts_at?: string;
  ends_at?: string;
  place?: string;
  notes?: string;
}

export type ReasonChip = "too_generic" | "not_relevant" | "wrong_facts" | "already_know" | "bad_timing";

export interface StopAnchor {
  reasons: ReasonChip[];
  text?: string;
  never?: boolean;
}

export type ObjectionKind = "grounding" | "relevance" | "duplicate" | "dont_list" | "vague" | "stale";

/** What the critic held against a draft, and what would make it pass. */
export interface Objection {
  kind: ObjectionKind;
  about: string;
  fix: string;
}

export interface SourceLink {
  title: string;
  url: string;
}

export interface Deliverable {
  id: string;
  anchor_id: string;
  anchor_title: string;
  kind: DeliverableKind;
  slot: string;
  title: string;
  state: DeliverableState;
  hook: string;
  /** Markdown. Empty until the first version is made. */
  body: string;
  facts: AnchorFact[];
  sources: SourceLink[];
  objections: Objection[];
  /** What the last refresh changed; empty when it changed nothing. */
  changed: string;
  version: number;
  task_id: string | null;
  refresh_at: string | null;
  unseen: boolean;
  mine: boolean;
  created_at: string;
  updated_at: string;
  job: EngineJobSummary | null;
}

export interface RejectDeliverable {
  /** `not_this` turns down this one; `never` asks for a general rule from the member's words. */
  verb: "not_this" | "never";
  reasons: ReasonChip[];
  text?: string;
}

export type IdeaCardKind = "do" | "next_step" | "reminder" | "ask";
export type IdeaCardSourceKind = "memory" | "fact" | "plan" | "interest" | "todo" | "web";
export type IdeaCardActionKind = "todo" | "reminder" | "chat" | "watch" | "go_deeper";
export type IdeaCardState = "new" | "saved" | "done" | "dismissed";
export type IdeaCardSetState = "none" | "queued" | "making" | "ready";

export interface IdeaCardAction {
  kind: IdeaCardActionKind;
  /** What "Do it" says on this card, such as "Add to-do". */
  label: string;
  prompt?: string | null;
  text?: string | null;
  due?: string | null;
  url?: string | null;
  /** An ask card's one question: the option picked is sent to Goose as the member's message. */
  question?: QuestionDraft | null;
}

export interface IdeaCardSource {
  kind: IdeaCardSourceKind;
  title: string;
  url?: string | null;
}

/** One short, sourced suggestion; docs/architecture/idea-cards.md section 1 is the contract. */
export interface IdeaCard {
  id: string;
  kind: IdeaCardKind;
  title: string;
  why: { text: string; source: { kind: IdeaCardSourceKind; label: string; url?: string | null } };
  when?: string | null;
  where?: string | null;
  cost?: string | null;
  effort?: string | null;
  action?: IdeaCardAction | null;
  sources: IdeaCardSource[];
  notes: { found: string; next: string; caveats: string };
  anchor?: { id: string; title: string } | null;
  state: IdeaCardState;
  batch_id: string;
  created_at: string;
  fades_at: string | null;
}

export interface IdeaCardSet {
  cards: IdeaCard[];
  /** `ahead`, with `queued` only: how many of the Pond's jobs run before this set does. */
  set: { state: IdeaCardSetState; made_at: string | null; ahead?: number };
}

export interface IdeaCardDone {
  card: IdeaCard;
  result: { kind: IdeaCardActionKind; todo?: unknown; prompt?: string; anchor_id?: string; watch_id?: string };
}

export interface IdeaCardDeeper {
  card: IdeaCard;
  anchor_id: string;
}

export interface IdeaCardDismissal {
  reasons: ReasonChip[];
  text?: string;
}

export interface QuestionBatch {
  id: string;
  purpose: "anchor" | "interest" | "profile" | "ledger" | "chat";
  anchor_id: string | null;
  /** The chat that asked it, for a batch of purpose "chat". */
  session_id?: string | null;
  /** Its place in the chain of batches for one plan or one chat, from 1. */
  round?: number;
  title: string;
  /** "waiting" once the chat turn that asked it stopped waiting; answers are still taken. */
  state?: "open" | "waiting";
  questions: QuestionView[];
}

/** One question's answer as the batch route takes it: options by label, and "Other" words. */
export interface BatchAnswer {
  question_id: string;
  choices: string[];
  text?: string;
}

/** Chosen options, by their words, and the member's own "Other" text. */
export interface QuestionAnswer {
  choices: string[];
  text?: string;
}

export interface EngineLogJob {
  id: string;
  kind: EngineJobKind;
  /** In words: the pond never sends an id here. */
  subject: string;
  state: EngineJobState;
  rounds: number;
  objections: Objection[];
  outcome: string | null;
  anchor_id: string | null;
  deliverable_id: string | null;
  created_at: string;
  started_at: string | null;
  finished_at: string | null;
}

export type FactCategory =
  | "identity"
  | "home"
  | "work"
  | "people"
  | "plan"
  | "hunt"
  | "interest"
  | "food"
  | "health"
  | "style"
  | "routine"
  | "avoid"
  | "other";

export interface FactLine {
  id: string;
  category: FactCategory;
  fact: string;
  confidence: "sure" | "likely" | "said";
  since: string | null;
  source: { kind: "memory" | "summary" | "interest" | "anchor" | "answer" | "interview" | "you"; ref: string | null };
  /** Names of the pond's tools the line bears on. */
  tools: string[];
  pinned: boolean;
  score: number;
  used: number;
  state: "active" | "retired" | "removed";
  created_at: string;
  updated_at: string;
}

export interface FactSheet {
  facts: FactLine[];
  limit: number;
}

export interface FactPatch {
  fact?: string;
  category?: FactCategory;
  pinned?: boolean;
}

export interface DontRule {
  id: string;
  rule: string;
  /** `never` rules are read by every job; `avoid` ones where they are relevant. */
  strength: "never" | "avoid";
  reasons: ReasonChip[];
  said: string | null;
  origin: "reject" | "stop" | "fact" | "you";
  origin_ref: string | null;
  created_at: string;
}

export interface Specialist {
  id: SpecialistId;
  title: string;
  about: string;
  state: "on" | "off" | "offered" | "declined";
  /** Why it was offered; empty unless `state` is `offered`. */
  why: string;
}

export interface Intention {
  id: string;
  act: "push" | "refresh" | "look_into" | "ask" | "propose_todo";
  text: string;
  why: string;
  /** The condition in words, as the heartbeat wrote it. */
  when: string;
  until: string;
  state: "waiting" | "done" | "expired" | "dropped";
  outcome: string | null;
  anchor_id: string | null;
  created_at: string;
  settled_at: string | null;
}

/** A household member a dashboard may be linked to. */
export interface LinkableMember {
  id: string;
  name: string;
}

/** `GET /api/v1/devices/self/link`: whose this dashboard is, and any link it waits on. */
export interface DashboardLink {
  device_id: string;
  name: string;
  device_type: string;
  linked_to: { id: string; name: string | null } | null;
  pending: { request_id: string; profile_id: string; name: string | null; expires_at: string } | null;
  /** Offered only while the dashboard is nobody's; guests never are. */
  members: LinkableMember[];
}

/** `POST /api/v1/devices/self/link`. `delivered` false: none of that member's phones was told. */
export interface DashboardLinkRequested {
  request_id: string;
  expires_at: string;
  delivered: boolean;
}

