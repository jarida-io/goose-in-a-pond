# Goose Submodule Patch Management

GIAP builds Goose from source. `goose/` is a submodule of
[jarida-io/Goose](https://github.com/jarida-io/Goose), a fork of
[aaif-goose/goose](https://github.com/aaif-goose/goose). The fork's `main` is upstream (last
merged 2026-07-25, upstream tip `192b5db8b`) plus the GIAP patch set below. A patch missing from
this document is one that gets dropped at the next sync.

| | |
|---|---|
| Submodule | `.gitmodules`: `https://github.com/jarida-io/Goose`, `branch = main` |
| Pinned commit | `56638fc8e`, [jarida-io/Goose#30](https://github.com/jarida-io/Goose/pull/30) (`feat/model-profile`: the model profile), on `c248d373b` (no room for the encoder is its own typed error), which fork `main` does not have yet |
| How CI gets it | the recorded SHA: `git submodule update --init --recursive --depth=1` (rust job), `submodules: recursive` (live-test job) |
| Shared pins | `rmcp = "=2.1.0"` and `llama-cpp-2 = "=0.1.156"` in both workspaces |

```bash
git submodule status                              # the recorded SHA
git -C goose fetch origin
git -C goose merge-base --is-ancestor "$(git ls-tree HEAD goose | awk '{print $3}')" origin/main \
  && echo "pin is on fork main"
```

## Patch set

Commits are in the fork. "Up" says whether the patch is fit to send upstream as written.

### Agent loop (`crates/goose/src/agents/`)

| Patch | What and why | Files | Commits | Up |
|---|---|---|---|---|
| Ollama tool-less retry | When Ollama rejects tools with HTTP 400 ("does not support tools"), retry the turn without tools (`is_tools_unsupported_error`; `stream` retries, `stream_inner` is one attempt), so a model without tool support answers as a plain chat model. | `crates/goose-providers/src/ollama.rs` | re-ported in the 2026-07 sync | yes |
| A reasoning-only turn is empty | `provider_produced_content` returns false for `Thinking`/`RedactedThinking`, so a turn with only reasoning reaches the empty-turn path instead of ending in silence. The retry budget is overridable with `GOOSE_MAX_EMPTY_TURN_RETRIES` (default 3); at 0 the `EMPTY_TURN_MESSAGE` is yielded but not persisted. GIAP sets 0 and re-engages with a changed prompt (`EMPTY_TURN_STEER` in `pond-adapters-goose/src/goose_agent.rs`), because the built-in retry re-sends an unchanged conversation. | `agent.rs` | `29ef609cc` | yes |
| Session-scoped goal | `Agent::goal` is one slot on a shared agent, so one conversation's goal was injected into another's turn. Adds `session_goals` keyed by session id with `set_session_goal`/`get_session_goal`; the completeness check prefers it; cleared on turn exit. | `agent.rs`, `tests/agent.rs` | `9cf946903` | yes |
| The completeness check stays out of the answer | (a) The hidden nudges (completeness check, grind reminder, `/goal` kickoff) carry no "Goal:" label or emphasis, because models repeated that vocabulary to the household; `pond-adapters-goose/src/goose_nudges.rs` `include_str!`s `agent.rs` to guard the wording. (b) A check round with no tool calls is the check's own reply: it is not yielded or appended to `last_assistant_text`, and is kept in history as not user-visible. | `agent.rs` | `7849bd484`, `52a7827c2`, `87684c3c1` | yes |
| The check round stops at its first prose | The check's provider call runs inside `request_context::tool_calls_only`; the llama.cpp native-tools path stops at the first visible text before any tool call, and only after an answer was shown. LiteRT-LM and the emulated-tools path ignore the flag. | `agent.rs`, `goose-provider-types/src/request_context.rs`, `llamacpp/inference_native_tools.rs` | `e4052740d`, `80fc0d7d3` | yes |
| Model-config failures name the session and the keys | "Could not resolve model config" names the session id, the provider found or missing, and the keys consulted (`GOOSE_PROVIDER`, `GOOSE_MODEL`, goose config), in the same words at both resolution sites. | `agent.rs`, `platform_extensions/mod.rs` | `6a12584af` | yes |
| A panicking builtin costs only itself | `catch_unwind` around a builtin extension's spawn fn turns a startup panic into that extension's `ConfigError` instead of breaking every builtin loading beside it. | `extension_manager.rs` | `9a91cbf42` | yes |
| `<turn-context>` (MOIM) | `MIN_CONTEXT_FOR_MOIM` 32,000 -> 4,096 so the block reaches 16K-context models (not upstreamable as written; the upstream shape is an env override). The block is appended to the last user message instead of prepended, so prefix caches keep the prefix. `GOOSE_DISABLE_MOIM=1` removes the block and the system-prompt paragraph announcing it. GIAP sets `GOOSE_DISABLE_MOIM=1` for local providers (`goose_env_knobs`), so the threshold matters only for HTTP providers. | `moim.rs` | `b386ab1ff`, `36413f065`, `d4157795d` | partly |

### llama.cpp backend (`crates/goose-local-inference/src/llamacpp/`)

| Patch | What and why | Files | Commits | Up |
|---|---|---|---|---|
| `ProviderStats` parity | The backend fills TTFT, `model_load_ms`, `elapsed_ms` and `output_tokens`, plus new optional `prefill_ms` and `effective_context_tokens`. `prefill_ms` is stamped after the GPU synchronises, so Metal and CUDA do not bill prefill to the first token. | `goose-provider-types/src/conversation/token_usage.rs`, `lib.rs`, `llamacpp/*` | `961f1b0a5`, `afe7adc69` | yes |
| Prompt-session KV cache | One retained context per loaded model; the shared prompt prefix is reused across turns (partial KV removal to the divergence point), and small non-matching prompts run in a throwaway context. Model slots are keyed by canonical file path. Adds `ProviderStats.reused_prefix_tokens`. Multimodal turns reuse the prefix too. | `lib.rs`, `llamacpp/*`, `token_usage.rs` | `bfd2e854b`, `4c6cc973e` | yes |
| On-disk preamble snapshot | `prompt_snapshot.rs` saves prefix KV state to `<goose data>/prompt-cache/`: one snapshot per prompt shape, chosen by a ladder of prefix hashes, at most `MAX_SNAPSHOTS = 6` (LRU), written only on a cold turn and only between 1,024 and 6,144 tokens. Snapshots the prompts outgrew are deleted. Loaded tokens are checked to be a real prefix of the prompt. Logs to the `giap::kv` target. The snapshot key includes the KV types and `n_ubatch`. | `llamacpp/prompt_snapshot.rs`, `inference_engine.rs`, `mod.rs` | `d54376bb0`, `3c13ab814`, `789055d6b`, `a7bcc712b`, `759420e9b`, `12c5b7e73`, `7c02ca4c5`, `14ebdd383` | yes |
| KV cache type and physical batch | `ModelSettings` gains `type_k`/`type_v` (ggml type names such as `"q8_0"`) and `n_ubatch`, carried through the SDK DTO and both `management.rs` mappings. A quantised V cache requires flash attention, which is checked. `draft_n_max`/`draft_p_min` also survive a settings round-trip, and a pinned `context_size` is clamped to the model's trained window. | `local_model_registry.rs`, `inference_engine.rs`, `management.rs`, `goose-sdk-types/src/custom_requests.rs` | `943e92780`, `14ebdd383` | yes |
| KV cache type chosen from memory | `ModelSettings::kv_cache_policy` (`KvCachePolicy::Fixed`, the default, or `Q8WhenTight`). Under `Q8WhenTight`, on unified memory, `choose_kv_cache` (`llamacpp/memory.rs`) weighs the settings' `type_k`/`type_v` and q8_0 against the memory free after the load, and takes q8_0 for both when the settings' types would leave the window under `KV_TIGHT_WINDOW` (8,192) and q8_0 a wider one; never without flash attention. The choice is fixed per load on `MemoryFit::kv_type`, and `generate` hands the turn settings carrying it (`with_fitted_kv_type`), so contexts, the snapshot key and failure estimates agree. Logged as `kind="kv_cache_type_chosen"`. The context ladder gains a 5,120 rung so a load just above the floor gains from q8_0. The fit's KV estimate is read per layer from the GGUF file's header (`KvMeta::read`, ggml's reader, since llama.cpp's model metadata drops arrays such as the sliding pattern): sliding-window layers are charged their windowed cache, `GGML_PAD(n_swa + max(n_ubatch, 512), 256)` cells, and only full-attention layers the whole window; a header without a per-layer pattern is charged in full, and for a model that slides that is logged as WARN `kind="kv_estimate_fallback"` with the missing key. Not in the SDK DTO; `model_settings_from_dto` sets `Fixed`. See [inference_optimization.md](developer/inference_optimization.md#the-llamacpp-engine). | `local_model_registry.rs`, `management.rs`, `llamacpp/{memory.rs,mod.rs,inference_engine.rs}` | `4148f9fbf`, `e3200e5ce`, `43a9f53f2`, `eb836360c` | yes |
| Emulated tools keep the caller's system prompt | The emulated-tools path replaced `request.system` with a coding-agent preamble; it now keeps the caller's prompt. | `llamacpp/inference_emulated_tools.rs` | `daf700df9` | yes |
| A tool call written as text runs | With thinking off, Gemma 4 sometimes writes a call as text (`<NAME key="v" />`, or `NAME{...}` or `NAME(key="v")` behind a tag it makes up such as `<call>`, `<tool_call>` or `<execute_tool>`, or inside `[...]`, or `<search_web>text</search_web>`), which llama.cpp's Gemma 4 parser streams as content. `written_tool_calls.rs` reads such a call out of the visible content when it names exactly one declared tool (the full name, or a unique match on the part after `__`), turns it into a tool request and stops the generation there. It holds back only text that could still become a call; undeclared names and ordinary markup pass through. A tag named for a tool (or its part after `__`) wrapping one line of text fills the tool's one text parameter: its one required string, or with none required its only string. Arguments are read by `litert/fc_repair.rs`, which also reads `"..."` strings. | `llamacpp/{written_tool_calls.rs,inference_native_tools.rs,mod.rs}`, `litert/{fc_repair.rs,mod.rs}` | `a007b4016`, `e1e4da8c8`, `49099c641`, `3f5728590` | yes |
| Map the model, reserve one logits row | The model is mapped explicitly (`with_use_mmap(true)`), which llama.cpp's default turns off on an integrated GPU, and contexts reserve logits for one output (`with_n_outputs_max`, from `llama-cpp-rs-giap`). | `llamacpp/mod.rs`, `inference_engine.rs` | `8fb6988c2` | yes |
| Protect only a cache a chat filled | A request with no tools is one-shot work; its cache is marked `SessionKv::one_shot` and the next chat turn takes the slot. A full prefill into an existing context tries the preamble snapshot first. A chat's cache protects itself from another chat only while a generation ran on it within `CHAT_CACHE_PROTECTED_FOR` (60 s), so a new conversation takes a cache left idle instead of running beside it and prefilling again on its second turn; side calls are always sacrificed and never evict a chat cache however long it has sat. | `llamacpp/mod.rs`, `inference_engine.rs` | `2d942ec47`, `10497598a`, `62f1f6116` | yes |
| Keep a chat's cache for its conversation | A chat prompt that would throw away most of another chat's cache (`displaces_chat_cache`: the plan rebuilds the context, or keeps under half of a cache of at least 1,024 tokens) sets that cache aside in the owner-only suspend file first, as a helper does for a waiting turn. A suspended cache waits for its own conversation (`suspended_fate`): it is resumed only by a prompt that carries on at least half of it and does better than the resident cache, survives unrelated chats, side calls and idle helpers, and is deleted on resume, unload, process start, when a newer cache takes its one slot, or after `SUSPENDED_KEPT_FOR` (30 min). Proposed for review against the 2026-10-28 suspend-file decision (`docs/architecture/pai/06-multi-agent-orchestration.md`). | `llamacpp/inference_engine.rs` | `798e5c0a6` | yes |
| Windowed KV cache with checkpoints | Contexts keep a windowed sliding-window cache (`swa_full = false`); a partial resume goes through `SessionKv::window_resume`: in place, else from the newest matching window checkpoint (partial sequence state taken across a prefill's last 1,024 tokens and at each prompt's end; of six kept, the oldest stays, and one taken inside a prefill is dropped before one taken at a prompt's end, where the next turn diverges), else refused. The preamble's boundary is checkpointed when a snapshot is restored and after one is written, so a new conversation resumes there in memory instead of reloading the snapshot. A cold turn whose shape is due a snapshot decodes up to the preamble, saves it and checkpoints there before the rest. Generation prompts are rendered with the template option `preserve_thinking`, so a tool call's reasoning stays in the history as it was rendered in its own turn; Gemma 4's template otherwise drops it once a newer user message follows, and the next turn decoded the tool's result again. A rewind that lands earlier than the prompt allows (`rewound_further`), one the cache refuses (`rewind_refused`) and a prompt no snapshot begins (`no_match`) are logged. | `inference_engine.rs` | `8e2c61ca3`, `5509f21c3` | yes |
| Speculative decoding (MTP), CUDA builds only | `llamacpp/mtp.rs` and `SessionCtx::Mtp`: a drafter loads beside the target only on a CUDA build, contexts with a drafter reserve logits for draft depth + 1, and a turn carrying a picture or a recording drafts like a text turn: the drafter shares the target's cache and works from a position, which the generation loop reads from the cache. The `cuda` feature maps to `llama-cpp-2/cuda-no-vmm` so two contexts can coexist. GIAP attaches a drafter already on disk on the budgeted device (`pond-adapters-goose/src/mtp_drafter.rs`). Built against `llama-cpp-2 =0.1.156`, which the parent patches to `jarida-io/llama-cpp-rs-giap`. Both generate paths still report `draft: None` in `ProviderStats`, so the in-process acceptance rate is not observed. | `llamacpp/{mtp.rs,mod.rs,inference_engine.rs,inference_native_tools.rs,inference_emulated_tools.rs}`, `Cargo.toml` | `9a630b207`, `a05b6a40b`, `6340d9892`, `313c2b739`, `d08c80d11`, `ca0d17f42`, `2a190e66b`, `e64640508`, `6589ba1cd`, `d22c2f223` | no |
| Multimodal batch and encoder lifetime | A media turn's prefill raises `n_ubatch` to at least 512 for the encoder's non-causal attention. The encoder (`mtmd` context) loads with the first turn whose media the chat cache does not already hold, and stays loaded above a 128 MiB floor. On unified memory it loads only the tower the turn needs, from a single-tower copy of the projector written beside it, and refuses a load that would leave under 256 MiB available; `hearing_room` tells the pond beforehand. A call's first-token time and prefill count an encoder load on the way to it, and its `media_prompt` line carries the prompt's and the media's positions (`prompt_tokens`, `media_tokens`), how many the cache already held (`reused_tokens`), the media positions it encoded this call (`evaluated_tokens`), what they cost to take in (`media_ms`), the towers' share of that as mtmd reports it (`encode_ms`) and whether the cache has a drafter. | `llamacpp/{mod.rs,encoder_towers.rs,inference_engine.rs}`, `lib.rs` | `7244f01e9`, `01532aa7e`, `d22c2f223` | yes |
| Pictures and recordings in the prompt cache | A prompt with media is laid out one entry a cache position (`media_ledger.rs`): text positions hold their token, and each position a picture or a recording fills holds a stand-in id below -1 made from a hash of its bytes, with the hash itself kept beside the ledger and deciding equality. The session ledger, the window checkpoints, the preamble snapshot (which never reaches past the first media position) and prefix reuse then serve such a prompt as they serve text: a turn that adds a picture or a recording keeps every earlier one and encodes only the new one, a first media turn restores the preamble snapshot, and a text turn after it resumes behind it. A span of the prompt is decoded as text around whole media chunks (`decode_span`), since mtmd evaluates a chunk whole, and a checkpoint never lands inside one. A prompt mtmd will not lay out this way is evaluated into a throwaway context (`prefill_unmodelled`). The cache also remembers how mtmd laid out its last media prompt (`MediaLayout`): a later prompt that opens with the same text and media is laid out from that, mtmd tokenizes only what follows, and a turn that adds only text needs no encoder at all. The backend loads an encoder only when a call says which media the cache lacks (`needs_encoder_from`), and then only the tower those need; if the cache turns out not to hold what the layout said, the call is run again with the whole prompt laid out by mtmd. `cache_holds_media` tells the pond which media, by `media_content_hash`, the retained or suspended chat cache holds, which is how the pond sends earlier recordings as sound while memory is too short to load the encoder. | `llamacpp/{media_ledger.rs,inference_engine.rs,mod.rs,mtp.rs}`, `lib.rs` | `6a8a42560`, `ae24fe4c5` | yes |
| Page cache and context fit on unified memory | On Linux with a GPU the backend releases a model's files from the page cache during the load (progress callback, every 256 MiB), after the target and drafter load, and after a picture encoder loads (`madvise(MADV_PAGEOUT)` on the file's read-only mappings, then `posix_fadvise(POSIX_FADV_DONTNEED)`), because nvmap does not reclaim page cache. A failed weight load or context creation is retried once after a release; a second failure with `MemFree` short is the public `load_error::ModelLoadError::OutOfGpuMemory`, carried in `ProviderError::ExecutionError` and read back with `from_provider_error`. On an integrated GPU the window is narrowed once per load to what `MemFree` buys (ladder 16,384 to 4,096), and again when a drafter attaches after the load; `admit_prompt` admits a prompt against that narrowed window. A retry on unified memory reads the file instead of mapping it again. See [inference_optimization.md](developer/inference_optimization.md#unified-memory-and-the-models-own-page-cache). | `load_error.rs`, `llamacpp/{memory.rs,mod.rs,inference_engine.rs}`, `Cargo.toml` | `818cb5e13`, `f7a9e3989` | yes |
| Featured Gemma 4 models | `FEATURED_MODELS` lists the Gemma 4 sizes GIAP ships (E1B, E2B and E4B with their `mmproj`, and the larger ones), which gives them `ToolCallingMode::ForceNative` defaults and vision wiring. | `local_model_registry.rs` | re-ported in the 2026-07 sync | no |

### LiteRT-LM backend (`crates/goose-local-inference/src/litert/`)

| Patch | What and why | Files | Commits | Up |
|---|---|---|---|---|
| `litert` backend | A third `LocalInferenceBackend` that runs `.litertlm` models through the LiteRT-LM C API, chosen per registry entry by `backend_id: "litert"`, so the host keeps `chat_provider = "local"`. The library is loaded at run time with `libloading` from `GOOSE_LITERT_LIB_DIR`, `<exe dir>/litert-lm`, `<exe dir>` or `<goose data>/litert-lm/lib`; nothing native is built by cargo. One retained conversation per model; side calls run in a throwaway conversation. With GIAP's LiteRT-LM fork (`giap-main`) a diverged history is rematched, and the retained conversation is set aside as a KV snapshot in `<goose data>/litert-lm/kv-snapshots` (two kept; tool-less one-shot work is never saved) and restored on the next request of its family. Tool calls the parser rejects are kept and repaired by `fc_repair.rs`. `ModelSettings.litert` holds backend and speculative-decoding settings. GIAP builds and records the library with `giap.sh litert`. | `litert/{mod.rs,ffi.rs,convert.rs,fc_repair.rs}`, `lib.rs`, `local_model_registry.rs`, `management.rs`, `Cargo.toml` | `f253d1330`, `e27ad7334`, `bf5d9d524`, `6c38f5b32`, `424a692a5` | yes |

### Model profile (`goose-provider-types/src/model_profile.rs`)

| Patch | What and why | Files | Commits | Up |
|---|---|---|---|---|
| A backend describes the model it serves | `local_inference::model_profile(model_id)` asks the backend chosen for a registry entry what it makes of the model, from its files and settings, without loading weights. The answer, `ModelProfile`, is goose's `CanonicalModel` (the model card), OpenRouter's per-endpoint fields (`quantization`, `supported_parameters`, `supports_tool_choice`, `supports_implicit_caching`), and, below what either describes, `Quantization` (each component's weights by element type, in TFLite/ONNX names with GGML's block format kept as `scheme`; activations; the K and V cache types with who chooses them) and `Caches` (the KV layout in Hugging Face's cache terms, how far it rewinds, prefix reuse, side calls, disk snapshots and whether they can hold what someone said). llama.cpp reads the GGUF tensor tables of the model, its encoder and its drafter with ggml's own reader (`GgufHeader::tensors`) and its KV geometry (`KvMeta`). LiteRT-LM asks the C API (`loaded_file_supports_thinking`, `loaded_file_supports_function_calling`, now bound) and reads the `.litertlm` section table and each TFLite graph's tables (`litert/file.rs`), never weight data, once per file version. MLX declines. | `goose-provider-types/src/{model_profile.rs,lib.rs}`, `goose-providers/src/lib.rs`, `goose-local-inference/src/{backend.rs,lib.rs,mlx.rs}`, `llamacpp/{profile.rs,memory.rs,mod.rs}`, `litert/{profile.rs,file.rs,ffi.rs,mod.rs}` | `56638fc8e` | yes |

### Context management and the provider request context

| Patch | What and why | Files | Commits | Up |
|---|---|---|---|---|
| Compaction keeps its order across a reload | The copy of the user's last message kept after a compaction summary is stamped when pushed, never earlier than the message ahead of it. Before, a summary that took over a second sorted after the copy on reload and the next turns read a rewritten history. | `crates/goose/src/context_mgmt/mod.rs` | `f06a009b8` | yes |
| `request_context` task-locals | A new `goose-provider-types` module that tells providers about a call: `replacing_history` (a compaction's summary call, so LiteRT-LM skips a snapshot its family already has), `for_session` (the session a call is for, so the skip applies only when the summary replaces that session's history), and `tool_calls_only` (above). | `goose-provider-types/src/request_context.rs`, `crates/goose/src/{context_mgmt/mod.rs,session_context.rs}`, `goose-local-inference/src/{backend.rs,lib.rs,litert/mod.rs}` | `e45f6b357`, `b903b2e58`, `e4052740d` | yes |

### Security and dependency updates

| Patch | What and why | Files | Commits |
|---|---|---|---|
| RMCP 2.1 | Pins `rmcp = "=2.1.0"` for the advisories listed in the fork's `SECURITY-MCP.md`. Custom HTTP clients (OAuth, PCTX) disable redirects, since supplying a client bypasses RMCP's redirect policy. Four PCTX crates are vendored with compatibility patches (`vendor/SECURITY-PATCHES.md`) so optional code-mode survives; the parent mirrors them in its `[patch.crates-io]`. | `Cargo.toml`, `extension_manager.rs`, `platform_extensions/code_execution.rs`, `vendor/pctx_*` | `e6189a2b7`, `ad36c7fbb` |
| Lockfile bumps | Document and optional Nostr dependencies, the QUIC library, rustls 0.23.46. | `Cargo.lock`, `crates/goose/Cargo.toml`, `crates/goose-mcp/Cargo.toml` | `52d8eb9ef`, `d395e8ff1`, `140ba3b23` |

### Open items

| Item | Where | Disposition |
|---|---|---|
| `giap_system.md` | `crates/goose/src/prompts/` | Delete. Not in `TEMPLATE_REGISTRY`, so nothing renders it; a host overrides templates through `Paths::config_dir()/prompts/<name>` without a patch. |
| Four `.snap.new` insta files | `crates/goose/src/agents/snapshots/` | Delete. They are insta's failure output and stale. |
| `McpClient` session id overwrite | `crates/goose/src/agents/mcp_client.rs` (`set_session_id`) | Decide. Upstream's cross-session `assert!` is a `tracing::debug!` plus overwrite on the fork; undocumented until now. |

## Proposed patch: `Auto` mode must still honour `NeverAllow`

**Not applied.** GIAP narrows the tool surface per session (a Guest turn does not get the memory
tools), but the narrowing is schema-only: `provider_shim.rs::enforce_tools` filters the tools the
provider sees, while Goose keeps every extension loaded and dispatches any `ToolRequest` the
model makes. `goose_agent.rs` drops the call event and result of a withheld tool
(`suppressed_tool_ids`), which closes the disclosure, but the tool has still run.

`ToolInspectionManager` is unreachable from a host (`pub(super)`, built in a private function),
and writing `PermissionLevel::NeverAllow` through `PermissionManager` does nothing because
`permission_inspector.rs` returns `Allow` for `GooseMode::Auto` before it reads the stored
permission. GIAP runs in `Auto`; leaving it would turn on approval prompts for every call.

The patch, in `crates/goose/src/permission/permission_inspector.rs`:

```rust
GooseMode::Auto => match permission_manager.get_user_permission(tool_name) {
    Some(PermissionLevel::NeverAllow) => InspectionAction::Deny,
    _ => InspectionAction::Allow,
},
```

The existing `auto_allows` test still passes (no stored permission); add a case that `Auto` plus
`NeverAllow` denies. On the GIAP side, write `NeverAllow` for the tools outside the session's
allow-set before `Agent::reply`. `PermissionManager` is process-global and keyed by tool name,
so concurrent sessions of different scope need the write serialised with the turn, or a
session-scoped variant upstream.

## Syncing with upstream

The fork's history contains merges, so a sync is a merge, not a rebase.

```bash
cd goose
git remote add upstream https://github.com/aaif-goose/goose   # once
git fetch upstream main
git checkout -B sync-staging origin/main
git merge upstream/main        # resolve, re-porting the patch set where upstream moved code
cd ..
cargo check --locked -p pond-server -p pond-adapters-goose --all-targets
```

Then, before the parent commit:

1. **Mirror the dependencies.** Cargo resolves the goose crates' `workspace = true` entries
   against the parent `Cargo.toml` and ignores goose's own `[patch]`. Copy new or changed keys
   from `goose/Cargo.toml [workspace.dependencies]` into the parent (union the features GIAP
   needs). Where goose moved to a major a pond crate is not ready for, keep goose's version in
   the workspace key and pin the old one in the pond crate (as for `rand`, `sha2`, `thiserror`).
   Replicate any `[patch.crates-io]` entry goose's graph needs (today the four `pctx_*` crates).
2. **Land the fork first.** Open a pull request from `sync-staging` into fork `main` and merge
   it. The parent must only ever pin a commit reachable from fork `main`.
3. **One parent commit** moves the submodule pointer together with the parent-side port and this
   document. Do not move fork `main` underneath a parent that still targets the old API (for
   example RMCP 1.x); merge the fork and parent changes together.

After it lands, everyone runs `git submodule update --init --recursive`.

## Adding a GIAP patch

1. Branch in the fork from `origin/main`, commit, and open a pull request into fork `main`.
2. Merge it, then move the parent pointer: `git -C goose checkout <merged sha>` and commit `goose`
   with the parent change that needs it.
3. Add a row to the table above.

## Dropping a patch

When upstream lands an equivalent change, the next sync's merge resolves the patch away. Remove
its row here, and drop any parent-side guard that only existed for it.
