//! Writing one of Goose's own notes: once, with room made for it.

use anyhow::Result;

use crate::shared::domain::agent_note::{dropped_for_room, same_note, AgentNote, NoteKind};
use crate::shared::ports::agent_notes::AgentNotesRepository;
use crate::user_data::domain::profile::ProfileScope;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Kept {
    Added(String),
    /// The owner already had a note saying the same; its id.
    Already(String),
}

impl Kept {
    pub fn id(&self) -> &str {
        match self {
            Self::Added(id) | Self::Already(id) => id,
        }
    }
}

/// Keep `text` (already [`tidy`](crate::shared::domain::agent_note::tidy)) as `owner`'s note of
/// `kind`, dropping the oldest that `scope` reaches when the owner has no room for it.
pub async fn keep_note(
    notes: &dyn AgentNotesRepository,
    scope: &ProfileScope,
    owner: Option<String>,
    kind: NoteKind,
    text: String,
) -> Result<Kept> {
    let existing = notes.owned(owner.as_deref(), kind).await?;
    if let Some(same) = existing.iter().find(|note| same_note(&note.text, &text)) {
        return Ok(Kept::Already(same.id.clone()));
    }
    for old in dropped_for_room(kind, &existing) {
        let _ = notes.remove(&old, scope).await;
    }
    let id = uuid::Uuid::new_v4().to_string();
    notes
        .add(AgentNote {
            id: id.clone(),
            profile_id: owner,
            kind,
            text,
            created_at: chrono::Utc::now(),
        })
        .await?;
    Ok(Kept::Added(id))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shared::domain::agent_note::LESSONS_KEPT;
    use crate::shared::mocks::mock_agent_notes::MockAgentNotes;

    #[tokio::test]
    async fn a_note_is_kept_once_and_the_oldest_makes_room() {
        let notes = MockAgentNotes::new();
        let scope = ProfileScope::Owner("amina".into());
        let keep =
            |text: String| keep_note(&notes, &scope, Some("amina".into()), NoteKind::Lesson, text);

        let first = keep("Lesson 0.".into()).await.unwrap();
        assert!(matches!(first, Kept::Added(_)));
        assert_eq!(
            keep("lesson 0".into()).await.unwrap(),
            Kept::Already(first.id().into())
        );

        for i in 1..=LESSONS_KEPT {
            keep(format!("Lesson {i}.")).await.unwrap();
        }
        let kept = notes.all().await;
        assert_eq!(kept.len(), LESSONS_KEPT);
        assert!(
            kept.iter().all(|note| note.id != first.id()),
            "the oldest was not dropped"
        );
    }
}
