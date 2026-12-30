//! Per-session choice of which `giap-*` groups' schemas reach the prompt. The opening message
//! picks the set; each later message may only ADD to it, since dropping a group strands tool
//! results the history refers to and every change rewrites the tools JSON (the KV prefix) from
//! the first changed tool on. Every failure path widens.

use crate::mcp::domain::tool_group::{
    core_group_names, find_group, group_of_tool, is_catalog_extension, TOOLKIT_EXTENSION,
    TOOL_GROUPS,
};
use crate::models::ports::embedding::EmbeddingProvider;

/// Cosine similarity of the session's opening context against one group.
#[derive(Debug, Clone, PartialEq)]
pub struct GroupScore {
    pub extension: String,
    pub score: f32,
}

/// How the selection was reached; logged in the trace line so the saving can be explained.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SelectionBasis {
    /// `tool_selection_mode = "all"`, or nothing to select from.
    ModeAll,
    /// No embedder available, or embedding/scoring failed — widened to all.
    NoEmbedder,
    /// The embedder's model has no measured floor, so no cosine can rule a group out.
    Unmeasured,
    /// Scored against group descriptions.
    Scored,
    /// `tool_selection_mode = "minimal"`: the toolkit hatch only, no scoring.
    ModeMinimal,
    /// Could not score, and the model's window cannot hold every group: the toolkit hatch only,
    /// from which the model enables the groups it needs ([`fit_unscored_to_window`]).
    SmallWindowHatch,
}

/// The outcome of selection for one session.
#[derive(Debug, Clone, PartialEq)]
pub struct ToolSelection {
    /// Extension names whose tools go in the prompt. Sorted, deduped.
    pub groups: Vec<String>,
    pub basis: SelectionBasis,
}

impl ToolSelection {
    /// All registered groups — the "no narrowing" answer.
    pub fn all(available: &[String], basis: SelectionBasis) -> Self {
        let mut groups = available.to_vec();
        groups.sort();
        groups.dedup();
        Self { groups, basis }
    }
}

/// Upper bound on any single embedded signal. Embedding models truncate anyway.
const MAX_SIGNAL_CHARS: usize = 2000;

/// Most list items of one message scored on their own; each is one more embedding call.
const MAX_LISTED_TOPICS: usize = 8;

/// A session's topic texts (question, standing context, skills), scored SEPARATELY and merged
/// with `max`: concatenated, a kilobyte of memories dominates a short question's vector.
///
/// A message that lists several things ("a briefing on weather, calendar, top news and the
/// exchange rate") also contributes each item as a signal of its own. Its whole-message vector
/// sits between its topics, so only the one that dominates clears the floor and a topic named in
/// a single word is lost: the Daily Brief got web results for the weather this way. The embedder
/// still decides what each item is about; the split only stops one topic drowning the rest.
pub fn selection_signals(first_message: &str, memories: &str, skills: &str) -> Vec<String> {
    let mut signals: Vec<String> = [first_message, memories, skills]
        .into_iter()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(bounded)
        .collect();
    signals.extend(listed_topics(first_message).into_iter().map(bounded));
    signals
}

/// Truncated to [`MAX_SIGNAL_CHARS`] on a char boundary: the signal is user text.
fn bounded(s: &str) -> String {
    if s.len() <= MAX_SIGNAL_CHARS {
        return s.to_string();
    }
    let cut = s
        .char_indices()
        .map(|(i, _)| i)
        .take_while(|i| *i <= MAX_SIGNAL_CHARS)
        .last()
        .unwrap_or(0);
    s[..cut].to_string()
}

/// The items of a message that lists several, split at commas, semicolons, line breaks and
/// sentence ends; empty when it names only one. Fragments with no letter ("1,000") are not items.
fn listed_topics(message: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut start = 0;
    let mut prev = None;
    let mut chars = message.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        let next = chars.peek().map(|(_, n)| *n);
        let next_is_space = next.is_none_or(char::is_whitespace);
        let in_number = prev.is_some_and(|p: char| p.is_ascii_digit())
            && next.is_some_and(|n| n.is_ascii_digit());
        prev = Some(c);
        let ends = matches!(c, ';' | '\n')
            || (c == ',' && !in_number)
            || (matches!(c, '.' | '?' | '!') && next_is_space);
        if ends {
            parts.push(&message[start..i]);
            start = i + c.len_utf8();
        }
    }
    parts.push(&message[start..]);
    let topics: Vec<&str> = parts
        .into_iter()
        .map(str::trim)
        .filter(|p| p.chars().any(char::is_alphabetic))
        .collect();
    if topics.len() < 2 {
        return Vec::new();
    }
    topics.into_iter().take(MAX_LISTED_TOPICS).collect()
}

/// Best score per group across signals: they are alternative topic texts, so a mean dilutes.
pub fn merge_scores(per_signal: &[Vec<GroupScore>]) -> Vec<GroupScore> {
    let mut merged: Vec<GroupScore> = Vec::new();
    for scores in per_signal {
        for s in scores {
            match merged.iter_mut().find(|m| m.extension == s.extension) {
                Some(m) => m.score = m.score.max(s.score),
                None => merged.push(s.clone()),
            }
        }
    }
    merged
}

/// Descriptions to embed: registered non-core groups (core groups are never scored).
pub fn scorable_groups(available: &[String]) -> Vec<(&'static str, &'static str)> {
    TOOL_GROUPS
        .iter()
        .filter(|g| !g.core)
        .filter(|g| available.iter().any(|a| a == g.extension))
        .map(|g| (g.extension, g.description))
        .collect()
}

/// The embedder model's floor for [`select_groups`]; `None` where it was never measured.
pub fn relevance_floor(provider: &dyn EmbeddingProvider) -> Option<f32> {
    provider.similarity_floors().map(|f| f.tool_relevance)
}

/// Groups for a session's opening message. No floor, or no scores (no embedder, or scoring
/// failed), means every available group; else registered core groups, every group at or above
/// `floor`, and the top
/// non-core scorer.
pub fn select_groups(
    available: &[String],
    scores: Option<&[GroupScore]>,
    floor: Option<f32>,
) -> ToolSelection {
    pick_groups(available, scores, floor, true)
}

/// Groups a later message of the session asks for, to be merged with [`union_groups`]. As
/// [`select_groups`] without the top-scorer rescue: the rescue fires on every message, so it would
/// grow the set by one group per small-talk turn and move the KV prefix each time. A later miss
/// costs one `enable_tool_group` call, which the opening message has no history to make.
pub fn select_groups_for_later_message(
    available: &[String],
    scores: Option<&[GroupScore]>,
    floor: Option<f32>,
) -> ToolSelection {
    pick_groups(available, scores, floor, false)
}

/// `held` with every group of `picked` it lacks, sorted and deduped, and the groups that were
/// added. Never removes a held group, whatever `picked` says.
pub fn union_groups(held: &[String], picked: &[String]) -> (Vec<String>, Vec<String>) {
    let mut added: Vec<String> = picked
        .iter()
        .filter(|p| !held.iter().any(|h| h == *p))
        .cloned()
        .collect();
    added.sort();
    added.dedup();
    let mut groups: Vec<String> = held.iter().chain(added.iter()).cloned().collect();
    groups.sort();
    groups.dedup();
    (groups, added)
}

fn pick_groups(
    available: &[String],
    scores: Option<&[GroupScore]>,
    floor: Option<f32>,
    rescue_top: bool,
) -> ToolSelection {
    if available.is_empty() {
        return ToolSelection::all(available, SelectionBasis::ModeAll);
    }
    let Some(threshold) = floor else {
        return ToolSelection::all(available, SelectionBasis::Unmeasured);
    };
    let Some(scores) = scores else {
        return ToolSelection::all(available, SelectionBasis::NoEmbedder);
    };

    let mut chosen: Vec<String> = core_group_names()
        .into_iter()
        .filter(|c| available.iter().any(|a| a == c))
        .map(|c| c.to_string())
        .collect();

    // User-added servers are never narrowed: there is nothing to score them against.
    for ext in available {
        if !is_catalog_extension(ext) {
            chosen.push(ext.clone());
        }
    }

    for s in scores {
        if s.score >= threshold && available.iter().any(|a| a == &s.extension) {
            chosen.push(s.extension.clone());
        }
    }

    // Rescue the top scorer regardless of the threshold.
    if rescue_top {
        if let Some(best) = scores
            .iter()
            .filter(|s| available.iter().any(|a| a == &s.extension))
            .filter(|s| find_group(&s.extension).is_some_and(|g| !g.core))
            .max_by(|a, b| a.score.total_cmp(&b.score))
        {
            chosen.push(best.extension.clone());
        }
    }

    chosen.sort();
    chosen.dedup();
    ToolSelection {
        groups: chosen,
        basis: SelectionBasis::Scored,
    }
}

/// The smallest window that holds every group's schemas with room for a conversation. Every group
/// plus the system prompt measured about 11,700 tokens on the Orin (2026-12-17), so a narrower
/// window given every group has nothing left: LiteRT-LM's 8,192 overflowed before the first word,
/// compacted, overflowed again, and the turn ended with no reply after minutes on the GPU.
pub const ALL_GROUPS_NEED_WINDOW_TOKENS: usize = 16_384;

/// An unscored selection (no embedder, or no measured floor) widens to every group, because a
/// missing tool is a wrong answer and a surplus one is tokens. In a window narrower than
/// [`ALL_GROUPS_NEED_WINDOW_TOKENS`] the surplus is the whole answer, so there the toolkit hatch
/// is offered instead, and the model enables what it needs. Scored and chosen selections pass
/// through unchanged.
pub fn fit_unscored_to_window(
    selection: ToolSelection,
    permitted: &[String],
    window_tokens: usize,
) -> ToolSelection {
    let unscored = matches!(
        selection.basis,
        SelectionBasis::NoEmbedder | SelectionBasis::Unmeasured
    );
    if !unscored || window_tokens >= ALL_GROUPS_NEED_WINDOW_TOKENS {
        return selection;
    }
    ToolSelection {
        groups: minimal_groups(permitted).groups,
        basis: SelectionBasis::SmallWindowHatch,
    }
}

/// The `"minimal"` answer: only the toolkit hatch (222 tokens, to fit a 4% budget ceiling).
/// `available` is the PERMITTED set, so a scope denied the toolkit gets nothing, deliberately.
pub fn minimal_groups(available: &[String]) -> ToolSelection {
    let groups = available
        .iter()
        .filter(|a| a.as_str() == TOOLKIT_EXTENSION)
        .cloned()
        .collect();
    ToolSelection {
        groups,
        basis: SelectionBasis::ModeMinimal,
    }
}

/// Keep only the groups a scope may hold. Apply on every path (cache, persisted row, restore):
/// scope is re-derived per turn, so a cache filled by a wider speaker is ordinary.
pub fn clamp_to_permitted(groups: Vec<String>, permitted: &[String]) -> Vec<String> {
    groups
        .into_iter()
        .filter(|g| permitted.iter().any(|p| p == g))
        .collect()
}

/// Tools in `groups`, plus unprefixed (goose plumbing) and non-catalog (user-added) ones.
pub fn filter_tools_by_groups<'a, I>(tools: I, groups: &[String]) -> Vec<String>
where
    I: IntoIterator<Item = &'a String>,
{
    tools
        .into_iter()
        .filter(|name| match group_of_tool(name) {
            Some(ext) if is_catalog_extension(ext) => groups.iter().any(|g| g == ext),
            _ => true,
        })
        .cloned()
        .collect()
}

/// Remove every tool a `Guest` must never reach; filters TOOLS since the default "all" mode
/// skips group-level subtraction. Prompt-surface only: a real gate needs goose's `add_inspector`.
pub fn subtract_guest_denied_tools<'a, I>(tools: I) -> Vec<String>
where
    I: IntoIterator<Item = &'a String>,
{
    let denied = crate::mcp::domain::tool_group::groups_denied_to_guests();
    tools
        .into_iter()
        .filter(|name| match group_of_tool(name) {
            // No group: a platform tool, not personal data.
            None => true,
            Some(ext) if is_catalog_extension(ext) => !denied.contains(&ext),
            Some(ext) if ENGINE_TOOL_PREFIXES.contains(&ext) => true,
            // User-added server, unknown to the denylist: default-deny; consent is per-server.
            Some(_) => false,
        })
        .cloned()
        .collect()
}

/// Remove the tools only a long task's helpers may hold. A top-level turn has no step to work
/// on, so offering them only spends its window and invites calls that refuse.
pub fn subtract_helper_only_tools<'a, I>(tools: I) -> Vec<String>
where
    I: IntoIterator<Item = &'a String>,
{
    tools
        .into_iter()
        .filter(|name| {
            group_of_tool(name)
                != Some(crate::shared::services::long_task_roles::TASK_WORK_EXTENSION)
        })
        .cloned()
        .collect()
}

/// Every tool but the setup interview's, which only an interview turn is offered.
pub fn without_interview_tools<'a, I>(tools: I) -> Vec<String>
where
    I: IntoIterator<Item = &'a String>,
{
    tools
        .into_iter()
        .filter(|name| {
            group_of_tool(name) != Some(crate::mcp::domain::tool_group::INTERVIEW_EXTENSION)
        })
        .cloned()
        .collect()
}

/// Prefixes of goose's own injected tools: not personal data, and the shim's allow-set already
/// vetoes them. Listed so the guest filter does not default-deny them.
const ENGINE_TOOL_PREFIXES: &[&str] = &["platform", "recipe", "dynamic_task"];

/// The groups this scope may EVER hold, as one value so no caller derives it. Pass it INTO
/// [`select_groups`] as `available`: that filters the core set too.
pub fn permitted_groups(
    available: &[String],
    scope: &crate::user_data::domain::profile::ProfileScope,
) -> Vec<String> {
    if !scope.excludes_everything() {
        return available.to_vec();
    }
    let denied = crate::mcp::domain::tool_group::groups_denied_to_guests();
    available
        .iter()
        .filter(|e| !denied.contains(&e.as_str()))
        .cloned()
        .collect()
}

/// The `<tool-groups>` block naming unloaded groups, saving a `list_tool_groups` round trip. It
/// rides the user message: the system prefix must stay byte-identical for KV reuse. A keyed tool
/// `is_withheld` holds back is not promised by its group's line.
pub fn dormant_groups_note(
    available: &[String],
    loaded: &[String],
    is_withheld: impl Fn(&str) -> bool,
) -> String {
    let dormant: Vec<&'static crate::mcp::domain::tool_group::ToolGroup> = TOOL_GROUPS
        .iter()
        .filter(|g| available.iter().any(|a| a == g.extension))
        .filter(|g| !loaded.iter().any(|l| l == g.extension))
        .collect();
    if dormant.is_empty() {
        return String::new();
    }
    let mut out = String::with_capacity(64 + dormant.len() * 80);
    out.push_str("<tool-groups>\n");
    out.push_str(
        "These extra tool groups exist but are not loaded right now. If you need one, call \
         enable_tool_group with its name and its tools become available immediately.\n",
    );
    for g in dormant {
        // Head before ':' only: enough to choose by, a fraction of the tokens.
        let description = crate::mcp::domain::tool_group::group_description(g, &is_withheld);
        let gist = description
            .split_once(':')
            .map(|(head, _)| head)
            .unwrap_or(description);
        out.push_str("- ");
        out.push_str(g.extension);
        out.push_str(": ");
        out.push_str(gist.trim());
        out.push('\n');
    }
    out.push_str("</tool-groups>");
    out
}

#[cfg(test)]
mod tests {

    #[test]
    fn a_top_level_turn_never_holds_a_helpers_task_tools() {
        let sep = crate::mcp::domain::tool_group::TOOL_NAME_SEPARATOR;
        let work = format!(
            "{}{sep}step_report",
            crate::shared::services::long_task_roles::TASK_WORK_EXTENSION
        );
        let weather = format!("giap-weather{sep}get_weather");
        let kept = subtract_helper_only_tools([&work, &weather]);
        assert_eq!(kept, vec![weather], "only the helper-only group may go");
    }
    use super::*;

    #[test]
    fn an_ordinary_turn_never_holds_the_interviews_tools() {
        let sep = crate::mcp::domain::tool_group::TOOL_NAME_SEPARATOR;
        let save = format!(
            "{}{sep}save_notes",
            crate::mcp::domain::tool_group::INTERVIEW_EXTENSION
        );
        let weather = format!("giap-weather{sep}get_weather");
        assert_eq!(without_interview_tools([&save, &weather]), vec![weather]);
    }

    /// The shipped embedder's floor, which every scored case below was tuned on.
    const MINILM: Option<f32> = Some(0.28);

    #[test]
    fn each_measured_model_keeps_its_own_floor() {
        use crate::models::domain::embedding_models::{ALL_MINILM_L6_V2, EMBEDDINGGEMMA_2};
        assert_eq!(ALL_MINILM_L6_V2.floors.map(|f| f.tool_relevance), MINILM);
        // Its cosines sit higher: unneeded groups score 0.50-0.82, where MiniLM's sit near zero.
        assert_eq!(
            EMBEDDINGGEMMA_2.floors.map(|f| f.tool_relevance),
            Some(0.71)
        );
    }

    /// A cosine on an unmeasured scale rules nothing out, however low it is.
    #[test]
    fn a_model_without_a_measured_floor_keeps_every_group() {
        let avail = available();
        let scores: Vec<GroupScore> = scorable_groups(&avail)
            .iter()
            .map(|(ext, _)| score(ext, 0.0))
            .collect();
        let sel = select_groups(&avail, Some(&scores), None);
        assert_eq!(sel.basis, SelectionBasis::Unmeasured);
        assert_eq!(sel.groups.len(), avail.len());

        let narrowed = select_groups(&avail, Some(&scores), MINILM);
        assert_eq!(narrowed.basis, SelectionBasis::Scored);
        assert!(narrowed.groups.len() < avail.len(), "MiniLM still narrows");
    }

    /// The floor comes from the model the embedder runs, looked up by the id it stamps.
    #[test]
    fn the_floor_is_read_off_the_embedders_model() {
        struct Named(&'static str);
        #[async_trait::async_trait]
        impl EmbeddingProvider for Named {
            async fn embed(&self, _text: &str) -> anyhow::Result<Vec<f32>> {
                Ok(vec![0.0])
            }
            fn dimensions(&self) -> usize {
                1
            }
            fn model_id(&self) -> String {
                self.0.to_string()
            }
        }
        assert_eq!(relevance_floor(&Named("all-MiniLM-L6-v2")), MINILM);
        assert_eq!(relevance_floor(&Named("embeddinggemma-2-256")), Some(0.71));
        assert_eq!(relevance_floor(&Named("nomic-embed-text-v1.5")), None);
        assert_eq!(relevance_floor(&Named("not-a-catalogue-model")), None);
    }

    fn available() -> Vec<String> {
        TOOL_GROUPS
            .iter()
            .map(|g| g.extension.to_string())
            .collect()
    }

    fn score(ext: &str, score: f32) -> GroupScore {
        GroupScore {
            extension: ext.to_string(),
            score,
        }
    }

    /// The fallback that makes narrowing safe: no embedder means no narrowing.
    #[test]
    fn no_scores_falls_back_to_every_group() {
        let avail = available();
        let sel = select_groups(&avail, None, MINILM);
        assert_eq!(sel.basis, SelectionBasis::NoEmbedder);
        assert_eq!(sel.groups.len(), avail.len());
        for ext in &avail {
            assert!(sel.groups.contains(ext), "{ext} missing from fallback");
        }
    }

    #[test]
    fn empty_availability_is_not_a_crash() {
        let sel = select_groups(&[], None, MINILM);
        assert!(sel.groups.is_empty());
        assert_eq!(sel.basis, SelectionBasis::ModeAll);
    }

    #[test]
    fn a_wider_speakers_groups_do_not_survive_a_narrower_turn() {
        let owner_cached = vec![
            "giap-memory".to_string(),
            "giap-sensors".to_string(),
            "giap-weather".to_string(),
        ];
        // What a Guest is permitted: memory and sensors are personal-data groups.
        let guest_permitted = vec!["giap-weather".to_string(), "giap-toolkit".to_string()];

        let clamped = clamp_to_permitted(owner_cached, &guest_permitted);

        assert_eq!(clamped, vec!["giap-weather".to_string()]);
        assert!(
            !clamped.iter().any(|g| g == "giap-memory"),
            "a personal-data group reached a guest through the cache"
        );
    }

    /// The other direction, so the clamp cannot pass by refusing everything.
    #[test]
    fn clamping_against_a_wider_ceiling_keeps_everything() {
        let held = vec!["giap-weather".to_string(), "giap-memory".to_string()];
        let permitted = vec![
            "giap-weather".to_string(),
            "giap-memory".to_string(),
            "giap-sensors".to_string(),
        ];
        assert_eq!(clamp_to_permitted(held.clone(), &permitted), held);
    }

    /// Not even the core set: with knowledge in it, 879 tokens keyless (o200k, 2026-11-02).
    #[test]
    fn minimal_offers_the_hatch_and_nothing_else() {
        let available = vec![
            "giap-memory".to_string(),
            "giap-system".to_string(),
            TOOLKIT_EXTENSION.to_string(),
            "giap-weather".to_string(),
        ];

        let sel = minimal_groups(&available);

        assert_eq!(sel.groups, vec![TOOLKIT_EXTENSION.to_string()]);
        assert_eq!(sel.basis, SelectionBasis::ModeMinimal);
        // Core groups are what every other path puts back, so they are what would leak in.
        for core in core_group_names() {
            if core != TOOLKIT_EXTENSION {
                assert!(
                    !sel.groups.iter().any(|g| g == core),
                    "{core} is core, but minimal offers the hatch alone"
                );
            }
        }
    }

    /// Pins the empty result, lest someone "fix" it with `unwrap_or(TOOLKIT_EXTENSION)`.
    #[test]
    fn minimal_offers_nothing_when_the_hatch_is_not_permitted() {
        let available = vec!["giap-weather".to_string(), "giap-memory".to_string()];

        let sel = minimal_groups(&available);

        assert!(
            sel.groups.is_empty(),
            "the toolkit is not permitted here, so there is no hatch to offer: {:?}",
            sel.groups
        );
        assert_eq!(sel.basis, SelectionBasis::ModeMinimal);
    }

    /// Nothing registered is not a crash, and not a widening either.
    #[test]
    fn minimal_on_an_empty_availability_is_empty() {
        assert!(minimal_groups(&[]).groups.is_empty());
    }

    #[test]
    fn core_groups_are_always_present() {
        let avail = available();
        let scores: Vec<GroupScore> = scorable_groups(&avail)
            .iter()
            .map(|(e, _)| score(e, 0.0))
            .collect();
        let sel = select_groups(&avail, Some(&scores), MINILM);
        for c in core_group_names() {
            assert!(sel.groups.contains(&c.to_string()), "core {c} was dropped");
        }
    }

    /// The point of the feature: a weather question does not load every tool.
    #[test]
    fn a_single_relevant_group_narrows_hard() {
        let avail = available();
        let mut scores: Vec<GroupScore> = scorable_groups(&avail)
            .iter()
            .map(|(e, _)| score(e, 0.05))
            .collect();
        for s in scores.iter_mut() {
            if s.extension == "giap-weather" {
                s.score = 0.61;
            }
        }
        let sel = select_groups(&avail, Some(&scores), MINILM);
        assert_eq!(sel.basis, SelectionBasis::Scored);
        // Core + weather, and nothing else.
        assert_eq!(sel.groups.len(), core_group_names().len() + 1);
        assert!(sel.groups.contains(&"giap-weather".to_string()));
        assert!(!sel.groups.contains(&"giap-schedule".to_string()));
    }

    #[test]
    fn every_group_above_threshold_is_included() {
        let avail = available();
        let scores = vec![
            score("giap-device", 0.44),
            score("giap-device-control", 0.41),
            score("giap-schedule", 0.30),
            score("giap-knowledge", 0.02),
        ];
        let sel = select_groups(&avail, Some(&scores), MINILM);
        for want in ["giap-device", "giap-device-control", "giap-schedule"] {
            assert!(sel.groups.contains(&want.to_string()), "{want} missing");
        }
    }

    /// An under-rated capability must not cost a round trip.
    #[test]
    fn top_scorer_is_rescued_below_threshold() {
        let avail = available();
        let scores = vec![
            score("giap-weather", 0.19),
            score("giap-schedule", 0.11),
            score("giap-sensors", 0.03),
        ];
        let sel = select_groups(&avail, Some(&scores), MINILM);
        assert!(
            sel.groups.contains(&"giap-weather".to_string()),
            "top scorer should be rescued"
        );
        assert!(!sel.groups.contains(&"giap-schedule".to_string()));
    }

    /// The 2026-10-28 Jetson log: "What has happened to China's stock market?" scored no group
    /// near the threshold, so the session had no `search_web` and the model said it had no tool.
    #[test]
    fn web_search_is_loaded_whatever_the_message_scores() {
        let avail = available();
        let scores: Vec<GroupScore> = scorable_groups(&avail)
            .iter()
            .map(|(e, _)| score(e, 0.0))
            .collect();
        assert!(
            !scores.iter().any(|s| s.extension == "giap-knowledge"),
            "giap-knowledge is core, so it is never scored"
        );
        for sel in [
            select_groups(&avail, Some(&scores), MINILM),
            select_groups_for_later_message(&avail, Some(&scores), MINILM),
        ] {
            assert!(
                sel.groups.contains(&"giap-knowledge".to_string()),
                "{:?}",
                sel.groups
            );
        }
    }

    /// Core is not a permission: a scope whose ceiling lacks the group does not get it back.
    #[test]
    fn web_search_still_respects_the_permitted_set() {
        let permitted = vec!["giap-toolkit".to_string(), "giap-weather".to_string()];
        let scores = vec![score("giap-weather", 0.5)];
        let sel = select_groups(&permitted, Some(&scores), MINILM);
        assert!(!sel.groups.contains(&"giap-knowledge".to_string()));
        assert_eq!(
            sel.groups,
            vec!["giap-toolkit".to_string(), "giap-weather".to_string()]
        );
    }

    /// A guest keeps web search: it reads no household data.
    #[test]
    fn a_guest_is_offered_web_search() {
        use crate::user_data::domain::profile::ProfileScope;

        let permitted = permitted_groups(&available(), &ProfileScope::Guest);
        let sel = select_groups(&permitted, Some(&[]), MINILM);
        assert!(
            sel.groups.contains(&"giap-knowledge".to_string()),
            "{:?}",
            sel.groups
        );
    }

    // ── Later messages ─────────────────────────────────────────────────────

    #[test]
    fn a_later_message_adds_the_groups_it_reaches_the_threshold_on() {
        let avail = available();
        let scores = vec![score("giap-schedule", 0.47), score("giap-weather", 0.05)];
        let sel = select_groups_for_later_message(&avail, Some(&scores), MINILM);
        assert_eq!(sel.basis, SelectionBasis::Scored);
        assert!(sel.groups.contains(&"giap-schedule".to_string()));
        assert!(!sel.groups.contains(&"giap-weather".to_string()));
    }

    /// Small talk must not grow the set: every later message would move the KV prefix.
    #[test]
    fn a_later_message_rescues_no_top_scorer() {
        let avail = available();
        let scores = vec![score("giap-weather", 0.19), score("giap-schedule", 0.11)];
        let sel = select_groups_for_later_message(&avail, Some(&scores), MINILM);
        let mut core: Vec<String> = core_group_names().into_iter().map(str::to_string).collect();
        core.sort();
        assert_eq!(sel.groups, core, "only the core set, nothing rescued");
    }

    /// Scoring failed on a later message: widen, as at the opening.
    #[test]
    fn a_later_message_with_no_scores_widens_to_everything() {
        let avail = available();
        let sel = select_groups_for_later_message(&avail, None, MINILM);
        assert_eq!(sel.basis, SelectionBasis::NoEmbedder);
        assert_eq!(sel.groups.len(), avail.len());
    }

    #[test]
    fn the_union_never_drops_a_held_group() {
        let held = vec![
            "giap-device-control".to_string(),
            "giap-memory".to_string(),
            "giap-weather".to_string(),
        ];
        let picked = vec!["giap-memory".to_string(), "giap-schedule".to_string()];
        let (groups, added) = union_groups(&held, &picked);
        assert_eq!(
            groups,
            vec![
                "giap-device-control".to_string(),
                "giap-memory".to_string(),
                "giap-schedule".to_string(),
                "giap-weather".to_string(),
            ]
        );
        assert_eq!(added, vec!["giap-schedule".to_string()]);
    }

    #[test]
    fn a_union_that_adds_nothing_reports_nothing() {
        let held = vec!["giap-memory".to_string(), "giap-weather".to_string()];
        let (groups, added) = union_groups(&held, &["giap-weather".to_string()]);
        assert_eq!(groups, held);
        assert!(added.is_empty());
        let (groups, added) = union_groups(&held, &[]);
        assert_eq!(groups, held);
        assert!(added.is_empty());
    }

    #[test]
    fn unavailable_groups_are_never_selected() {
        // No `giap-memory` here: the last assertion checks an unregistered core group stays out.
        let avail: Vec<String> = vec![
            "giap-knowledge".into(),
            "giap-toolkit".into(),
            "giap-weather".into(),
        ];
        let scores = vec![score("giap-schedule", 0.99), score("giap-weather", 0.50)];
        let sel = select_groups(&avail, Some(&scores), MINILM);
        assert!(!sel.groups.contains(&"giap-schedule".to_string()));
        assert!(sel.groups.contains(&"giap-weather".to_string()));
        // giap-memory / giap-system are core but not registered here.
        assert!(!sel.groups.contains(&"giap-memory".to_string()));
    }

    // ── Guest boundary ────────────────────────────────────────────────────

    #[test]
    fn a_guest_is_neither_given_nor_offered_a_personal_group() {
        use crate::user_data::domain::profile::ProfileScope;

        let all = available();
        let denied = crate::mcp::domain::tool_group::groups_denied_to_guests();
        assert!(
            !denied.is_empty(),
            "the guest denylist is empty, so this test would pass against anything"
        );

        let permitted = permitted_groups(&all, &ProfileScope::Guest);

        // Held: nothing denied survives into the ceiling.
        for d in denied {
            assert!(
                !permitted.iter().any(|p| p == d),
                "'{d}' is denied to guests but is in the permitted set"
            );
        }
        assert!(
            permitted.len() < all.len(),
            "the guest ceiling is the whole catalog — the subtraction did nothing"
        );

        // Offered: the note may name only permitted groups; empty `loaded` is the worst case.
        let note = dormant_groups_note(&permitted, &[], |_| false);
        assert!(
            !note.is_empty(),
            "no note rendered, so the assertions below prove nothing"
        );
        for d in denied {
            assert!(
                !note.contains(d),
                "the dormant-groups note offers '{d}' to a guest:\n{note}"
            );
        }
    }

    /// An identified speaker loses nothing. The boundary is for guests only.
    #[test]
    fn an_identified_speaker_keeps_the_whole_catalog() {
        use crate::user_data::domain::profile::ProfileScope;

        let all = available();
        for scope in [
            ProfileScope::Household,
            ProfileScope::Owner("member-1".to_string()),
        ] {
            let permitted = permitted_groups(&all, &scope);
            assert_eq!(
                permitted.len(),
                all.len(),
                "{scope:?} lost groups it is entitled to"
            );
        }
    }

    /// Works because `select_groups` filters `core_group_names()` by `available`.
    #[test]
    fn selecting_from_the_guest_ceiling_drops_even_core_groups() {
        use crate::mcp::domain::tool_group::core_group_names;
        use crate::user_data::domain::profile::ProfileScope;

        let permitted = permitted_groups(&available(), &ProfileScope::Guest);
        let denied = crate::mcp::domain::tool_group::groups_denied_to_guests();

        // Precondition: at least one core group is denied to guests, or this measures nothing.
        let denied_core: Vec<&str> = core_group_names()
            .into_iter()
            .filter(|c| denied.contains(c))
            .collect();
        assert!(
            !denied_core.is_empty(),
            "no core group is denied to guests, so 'the pre-filter also bounds \
             core groups' is untested"
        );

        // No embedder — the widening path, which is what a fresh Jetson takes.
        let selection = select_groups(&permitted, None, MINILM);
        for c in &denied_core {
            assert!(
                !selection.groups.iter().any(|g| g == c),
                "core group '{c}' came back for a guest despite the ceiling"
            );
        }
    }

    #[test]
    fn external_extensions_are_never_narrowed() {
        let mut avail = available();
        avail.push("my-home-assistant-mcp".to_string());
        let scores: Vec<GroupScore> = scorable_groups(&avail)
            .iter()
            .map(|(e, _)| score(e, 0.0))
            .collect();
        let sel = select_groups(&avail, Some(&scores), MINILM);
        assert!(sel.groups.contains(&"my-home-assistant-mcp".to_string()));
    }

    #[test]
    fn scorable_groups_excludes_core_and_unregistered() {
        // Stands in for "registered but not in the catalog".
        let avail: Vec<String> = vec![
            "some-user-mcp-server".into(),
            "giap-memory".into(),
            "giap-weather".into(),
        ];
        let scorable = scorable_groups(&avail);
        assert_eq!(scorable.len(), 1);
        assert_eq!(scorable[0].0, "giap-weather");
    }

    #[test]
    fn tool_filter_keeps_only_selected_groups() {
        let tools: Vec<String> = vec![
            "giap-weather__get_forecast".into(),
            "giap-weather__get_current_weather".into(),
            "giap-schedule__create_schedule".into(),
            "giap-memory__recall_memories".into(),
        ];
        let groups: Vec<String> = vec!["giap-weather".into(), "giap-memory".into()];
        let kept = filter_tools_by_groups(&tools, &groups);
        assert_eq!(kept.len(), 3);
        assert!(!kept.iter().any(|t| t.starts_with("giap-schedule")));
    }

    #[test]
    fn tool_filter_keeps_unknown_and_unprefixed_tools() {
        let tools: Vec<String> = vec![
            "my-mcp__do_thing".into(),
            "unprefixed_tool".into(),
            "giap-knowledge__compute_answer".into(),
        ];
        let groups: Vec<String> = vec!["giap-weather".into()];
        let kept = filter_tools_by_groups(&tools, &groups);
        assert!(kept.contains(&"my-mcp__do_thing".to_string()));
        assert!(kept.contains(&"unprefixed_tool".to_string()));
        assert!(!kept.contains(&"giap-knowledge__compute_answer".to_string()));
    }

    #[test]
    fn question_and_memories_are_scored_separately() {
        let sigs = selection_signals("Check the weather", "- [identity] lives in Nairobi", "");
        assert_eq!(sigs.len(), 2);
        assert_eq!(sigs[0], "Check the weather", "the question stands alone");
        assert!(sigs[1].contains("Nairobi"));
        assert!(
            !sigs[0].contains("Nairobi"),
            "the memories must never be folded into the question"
        );
    }

    #[test]
    fn an_empty_half_is_dropped_not_embedded() {
        assert_eq!(selection_signals("hi", "   ", ""), vec!["hi".to_string()]);
        assert_eq!(
            selection_signals("  ", "mems", ""),
            vec!["mems".to_string()]
        );
        assert!(selection_signals(" ", "", "").is_empty());
    }

    #[test]
    fn skills_signal_is_scored_independently() {
        let sigs = selection_signals(
            "hi",
            "",
            "task-reminder: Creates reminders using the scheduler",
        );
        assert_eq!(sigs.len(), 2);
        assert!(sigs[1].contains("scheduler"));
    }

    #[test]
    fn signals_are_bounded_and_utf8_safe() {
        let memories = "e\u{301}".repeat(4000); // multi-byte, well over the cap
        let sigs = selection_signals("hi", &memories, "");
        assert_eq!(sigs.len(), 2);
        assert!(sigs[1].len() <= 2001);
        assert!(sigs[1].chars().count() > 0);
    }

    #[test]
    fn each_listed_topic_is_a_signal_of_its_own() {
        let brief = "Get me a briefing on weather, calendar, top news(Kenya and The World), \
                     the exchange rate of dollar to ksh.";
        let sigs = selection_signals(brief, "", "");
        assert_eq!(sigs[0], brief, "the whole message still comes first");
        assert_eq!(
            &sigs[1..],
            [
                "Get me a briefing on weather",
                "calendar",
                "top news(Kenya and The World)",
                "the exchange rate of dollar to ksh",
            ]
        );
    }

    #[test]
    fn a_message_naming_one_thing_is_not_split() {
        assert_eq!(
            selection_signals("What's the weather tomorrow?", "", ""),
            vec!["What's the weather tomorrow?".to_string()]
        );
        // Neither a decimal point nor a thousands separator ends an item.
        assert_eq!(
            selection_signals("Set the heat to 21.5 for 1,000 minutes", "", "").len(),
            1
        );
    }

    #[test]
    fn listed_topics_are_capped() {
        let many = (0..20)
            .map(|i| format!("topic {i}"))
            .collect::<Vec<_>>()
            .join(", ");
        let sigs = selection_signals(&many, "", "");
        assert_eq!(sigs.len(), 1 + MAX_LISTED_TOPICS);
    }

    #[test]
    fn merge_takes_the_best_score_per_group() {
        let a = vec![
            GroupScore {
                extension: "giap-weather".into(),
                score: 0.61,
            },
            GroupScore {
                extension: "giap-schedule".into(),
                score: 0.10,
            },
        ];
        let b = vec![
            GroupScore {
                extension: "giap-weather".into(),
                score: 0.05,
            },
            GroupScore {
                extension: "giap-schedule".into(),
                score: 0.31,
            },
        ];
        let merged = merge_scores(&[a, b]);
        let get = |e: &str| merged.iter().find(|m| m.extension == e).unwrap().score;
        assert!((get("giap-weather") - 0.61).abs() < 1e-6);
        assert!((get("giap-schedule") - 0.31).abs() < 1e-6);
    }

    #[test]
    fn a_specific_question_selects_its_group_despite_unrelated_memories() {
        let avail = available();
        let question = vec![
            GroupScore {
                extension: "giap-weather".into(),
                score: 0.62,
            },
            GroupScore {
                extension: "giap-schedule".into(),
                score: 0.08,
            },
        ];
        let mems = vec![
            GroupScore {
                extension: "giap-weather".into(),
                score: 0.04,
            },
            GroupScore {
                extension: "giap-schedule".into(),
                score: 0.17,
            },
        ];
        let merged = merge_scores(&[question, mems]);
        let sel = select_groups(&avail, Some(&merged), MINILM);
        assert!(
            sel.groups.contains(&"giap-weather".to_string()),
            "got {:?}",
            sel.groups
        );
    }

    /// A skill that says to call a tool is worthless if that tool's schema is not in the prompt.
    #[test]
    fn a_skill_signal_selects_its_group_despite_an_unrelated_question() {
        let avail = available();
        let question = vec![
            GroupScore {
                extension: "giap-schedule".into(),
                score: 0.03,
            },
            GroupScore {
                extension: "giap-weather".into(),
                score: 0.02,
            },
        ];
        let skill = vec![
            GroupScore {
                extension: "giap-schedule".into(),
                score: 0.58,
            },
            GroupScore {
                extension: "giap-weather".into(),
                score: 0.01,
            },
        ];
        let merged = merge_scores(&[question, skill]);
        let sel = select_groups(&avail, Some(&merged), MINILM);
        assert!(
            sel.groups.contains(&"giap-schedule".to_string()),
            "got {:?}",
            sel.groups
        );
        assert!(!sel.groups.contains(&"giap-weather".to_string()));
    }

    #[test]
    fn dormant_note_lists_only_unloaded_groups() {
        let avail = available();
        let loaded: Vec<String> = core_group_names().iter().map(|c| c.to_string()).collect();
        let note = dormant_groups_note(&avail, &loaded, |_| false);
        assert!(note.contains("<tool-groups>"));
        assert!(note.contains("giap-weather"));
        assert!(
            !note.contains("- giap-memory"),
            "loaded groups must not be advertised as dormant"
        );
        assert!(note.contains("enable_tool_group"));
    }

    /// The minimal prompt lists a dormant group by the head of its description, before the
    /// first colon; this head was measured on the bench against the line it replaced.
    #[test]
    fn the_knowledge_group_is_listed_by_its_measured_head() {
        let knowledge = crate::mcp::domain::tool_group::find_group("giap-knowledge").unwrap();
        assert_eq!(
            knowledge.description,
            "Looking things up, working things out and searching the web: encyclopedia articles \
             about people, places and events, exact arithmetic, unit conversions and dates, the \
             web for anything current, local or specific, such as news, opening hours, prices \
             and products, and reading a web page from its link."
        );
        let note = dormant_groups_note(&available(), &[], |_| false);
        assert!(
            note.contains(
                "\n- giap-knowledge: Looking things up, working things out and searching the web\n"
            ),
            "{note}"
        );
    }

    /// A pond with no keys stored offers neither keyed tool, so the line promises neither.
    #[test]
    fn a_keyless_pond_is_not_promised_the_web() {
        use crate::mcp::domain::tool_group::{COMPUTE_ANSWER_TOOL, SEARCH_WEB_TOOL};
        let note = dormant_groups_note(&available(), &[], |t| {
            t == SEARCH_WEB_TOOL || t == COMPUTE_ANSWER_TOOL
        });
        assert!(
            note.contains("\n- giap-knowledge: Looking things up\n"),
            "{note}"
        );
        let with_web = dormant_groups_note(&available(), &[], |t| t == COMPUTE_ANSWER_TOOL);
        assert!(
            with_web.contains("\n- giap-knowledge: Looking things up and searching the web\n"),
            "{with_web}"
        );
    }

    /// In the default "all" mode the note must cost zero tokens.
    #[test]
    fn dormant_note_is_empty_when_nothing_is_dormant() {
        let avail = available();
        assert!(dormant_groups_note(&avail, &avail, |_| false).is_empty());
    }

    // ── Guest denial at the tool level ──────────────────────────────────────

    fn tools(names: &[&str]) -> Vec<String> {
        names.iter().map(|s| s.to_string()).collect()
    }

    /// The default "all" mode skips selection, so this must not depend on selection running.
    #[test]
    fn guest_denied_tools_are_removed_from_an_unfiltered_set() {
        // Only tools whose group exists, or the unknown-prefix default-deny passes this vacuously.
        let all = tools(&[
            "giap-memory__recall_memories",
            "giap-memory__forget_memory",
            "giap-memory__keyword_search",
            "giap-sensors__read_sensor",
            "giap-weather__get_forecast",
            "giap-toolkit__enable_tool_group",
        ]);
        for tool in &all {
            let group = group_of_tool(tool).expect("fixture tools are prefixed");
            assert!(
                is_catalog_extension(group),
                "{tool}'s group is gone, so this fixture would exercise the \
                 unknown-prefix arm rather than the denylist"
            );
        }

        let kept = subtract_guest_denied_tools(all.iter());

        for personal in [
            "giap-memory__recall_memories",
            "giap-memory__forget_memory",
            "giap-memory__keyword_search",
            "giap-sensors__read_sensor",
        ] {
            assert!(
                !kept.iter().any(|t| t == personal),
                "{personal} must not reach a guest"
            );
        }

        // The denial is targeted, not a blanket refusal.
        assert!(kept.iter().any(|t| t == "giap-weather__get_forecast"));
        assert!(kept.iter().any(|t| t == "giap-toolkit__enable_tool_group"));
    }

    /// The positive case, so the boundary tests cannot pass vacuously.
    #[test]
    fn a_non_guest_set_is_returned_intact() {
        let all = tools(&["giap-memory__recall_memories", "giap-weather__get_forecast"]);
        // The caller decides when to apply it; it must never drop anything not denied.
        let kept = subtract_guest_denied_tools(all.iter());
        assert!(
            kept.iter().any(|t| t == "giap-weather__get_forecast"),
            "a non-personal tool was dropped: {kept:?}"
        );
        assert_eq!(kept.len(), 1, "exactly the one denied tool should go");
    }

    #[test]
    fn subtracting_twice_equals_subtracting_once() {
        let all = tools(&["giap-memory__recall_memories", "giap-weather__get_forecast"]);
        let once = subtract_guest_denied_tools(all.iter());
        let twice = subtract_guest_denied_tools(once.iter());
        assert_eq!(
            once, twice,
            "must be idempotent -- it runs after a path that may already have subtracted at the group level"
        );
    }

    #[test]
    fn an_ungrouped_tool_is_kept() {
        let all = tools(&["final_output", "platform__final_output"]);
        assert_eq!(
            subtract_guest_denied_tools(all.iter()).len(),
            2,
            "engine plumbing was dropped for a guest — it is not personal data, \
             and the shim's allow-set already governs it"
        );
    }

    /// Default-deny: the `giap-*` denylist can never name a third-party server.
    #[test]
    fn a_third_party_server_is_withheld_from_a_guest() {
        let all = tools(&[
            "acme-mail__read_inbox",
            "giap-weather__get_forecast",
            "platform__manage_schedule",
        ]);
        let kept = subtract_guest_denied_tools(all.iter());
        assert!(
            !kept.iter().any(|t| t.starts_with("acme-mail__")),
            "a user-added MCP server survived the guest boundary: {kept:?}"
        );
        assert!(
            kept.iter().any(|t| t.starts_with("giap-weather__")),
            "a permitted builtin was dropped: {kept:?}"
        );
        assert!(
            kept.iter().any(|t| t.starts_with("platform__")),
            "engine plumbing was dropped: {kept:?}"
        );
    }

    #[test]
    fn every_guest_denied_group_exists_in_the_catalog() {
        for g in crate::mcp::domain::tool_group::groups_denied_to_guests() {
            assert!(
                crate::mcp::domain::tool_group::is_catalog_extension(g),
                "{g} is on the guest denylist but is not a catalog extension -- \
                 the denial would match nothing"
            );
        }
    }

    #[test]
    fn an_unscored_selection_in_a_small_window_offers_the_hatch_not_every_group() {
        let permitted = vec![
            TOOLKIT_EXTENSION.to_string(),
            "giap-weather".to_string(),
            "giap-device".to_string(),
        ];
        for basis in [SelectionBasis::NoEmbedder, SelectionBasis::Unmeasured] {
            let widened = ToolSelection {
                groups: permitted.clone(),
                basis,
            };
            let fitted = fit_unscored_to_window(widened, &permitted, 8_192);
            assert_eq!(fitted.groups, vec![TOOLKIT_EXTENSION.to_string()]);
            assert_eq!(fitted.basis, SelectionBasis::SmallWindowHatch);
        }
    }

    #[test]
    fn a_window_that_holds_every_group_keeps_them_and_a_scored_selection_is_left_alone() {
        let permitted = vec![TOOLKIT_EXTENSION.to_string(), "giap-weather".to_string()];
        let widened = ToolSelection {
            groups: permitted.clone(),
            basis: SelectionBasis::NoEmbedder,
        };
        assert_eq!(
            fit_unscored_to_window(widened.clone(), &permitted, ALL_GROUPS_NEED_WINDOW_TOKENS),
            widened
        );
        let scored = ToolSelection {
            groups: vec!["giap-weather".to_string()],
            basis: SelectionBasis::Scored,
        };
        assert_eq!(
            fit_unscored_to_window(scored.clone(), &permitted, 4_096),
            scored
        );
    }
}
