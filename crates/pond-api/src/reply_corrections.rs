//! A member's one-line correction of a reply. It is kept on the reply and becomes one of Goose's
//! lessons, which a later conversation is shown; it never edits the system prompt. Undoing the
//! correction takes the lesson away.

use std::sync::Arc;

use axum::{
    extract::{Path, State},
    http::StatusCode,
    routing::put,
    Extension, Json, Router,
};
use serde::Deserialize;
use serde_json::{json, Value};

use pond_core::models::domain::message::Role;
use pond_core::security::ports::policy::Principal;
use pond_core::shared::domain::agent_note::{lesson_from_correction, tidy, NoteKind};
use pond_core::shared::services::agent_notes::{keep_note, Kept};
use pond_core::user_data::domain::profile::ProfileScope;
use pond_core::user_data::domain::session::{KeptLesson, ReplyCorrection, SessionMessage};
use pond_core::user_data::ports::session_storage::SessionStorageError;

use crate::me::{caller_member, failure, server_error, Failure};
use crate::AppState;

pub(crate) fn routes() -> Router<Arc<AppState>> {
    Router::new().route(
        "/sessions/{session_id}/messages/{message_id}/correction",
        put(correct).delete(undo),
    )
}

#[derive(Deserialize)]
struct CorrectionRequest {
    text: String,
}

fn storage_failure(e: SessionStorageError) -> Failure {
    match e {
        SessionStorageError::SessionNotFound(_) | SessionStorageError::MessageNotFound(_) => {
            failure(StatusCode::NOT_FOUND, e.to_string())
        }
        other => server_error(other),
    }
}

/// The reply asked for and the member's request before it, from a conversation the caller may
/// read; the lesson's owner is the conversation's member, else the household.
struct Reply {
    message: SessionMessage,
    request: Option<String>,
    owner: Option<String>,
}

async fn reply_of(
    state: &Arc<AppState>,
    principal: Option<&Extension<Principal>>,
    session_id: &str,
    message_id: &str,
) -> Result<Reply, Failure> {
    if !crate::routes::caller_may_read_session(state, principal, session_id).await {
        return Err(storage_failure(SessionStorageError::SessionNotFound(
            session_id.to_string(),
        )));
    }
    let storage = &state.session_storage;
    let owner = storage
        .get_session(session_id)
        .await
        .map_err(storage_failure)?
        .profile_id;
    let mut messages = storage
        .get_messages(session_id)
        .await
        .map_err(storage_failure)?;
    let at = messages
        .iter()
        .position(|m| m.id == message_id)
        .ok_or_else(|| storage_failure(SessionStorageError::MessageNotFound(message_id.into())))?;
    let request = messages[..at]
        .iter()
        .rev()
        .find(|m| m.message.role == Role::User)
        .map(|m| m.message.content.clone());
    let message = messages.swap_remove(at);
    if message.message.role != Role::Assistant {
        return Err(failure(
            StatusCode::UNPROCESSABLE_ENTITY,
            "only Goose's replies can be corrected",
        ));
    }
    Ok(Reply {
        message,
        request,
        owner,
    })
}

fn scope_of(owner: &Option<String>) -> ProfileScope {
    owner
        .clone()
        .map_or(ProfileScope::Household, ProfileScope::Owner)
}

/// Take away the lesson an earlier correction of this reply left, if Goose still keeps it.
async fn forget_lesson(state: &AppState, reply: &Reply) -> Result<(), Failure> {
    let Some(lesson) = reply
        .message
        .correction
        .as_ref()
        .and_then(|c| c.lesson.as_ref())
    else {
        return Ok(());
    };
    crate::agent_notes::repo(state)
        .remove(&lesson.id, &scope_of(&reply.owner))
        .await
        .map(|_| ())
        .map_err(server_error)
}

/// `PUT …/correction`: keep the correction on the reply and the lesson it becomes, replacing
/// any earlier one. A correction is also a down vote.
async fn correct(
    State(state): State<Arc<AppState>>,
    principal: Option<Extension<Principal>>,
    Path((session_id, message_id)): Path<(String, String)>,
    Json(req): Json<CorrectionRequest>,
) -> Result<Json<Value>, Failure> {
    let reply = reply_of(&state, principal.as_ref(), &session_id, &message_id).await?;
    let empty = || {
        failure(
            StatusCode::BAD_REQUEST,
            "send `text`: the correction, in one line",
        )
    };
    let text = tidy(&req.text).map_err(|_| empty())?;
    let lesson = lesson_from_correction(reply.request.as_deref(), &text).map_err(|_| empty())?;

    forget_lesson(&state, &reply).await?;
    let kept = keep_note(
        crate::agent_notes::repo(&state).as_ref(),
        &scope_of(&reply.owner),
        reply.owner.clone(),
        NoteKind::Lesson,
        lesson.clone(),
    )
    .await
    .map_err(server_error)?;
    // Undo removes the lesson stored here, so one Goose already had is never this reply's.
    let own_lesson = match &kept {
        Kept::Added(id) => Some(id.as_str()),
        Kept::Already(_) => None,
    };
    let by = caller_member(&state, principal.as_ref()).await.ok();
    state
        .session_storage
        .set_message_correction(
            &session_id,
            &message_id,
            Some(&text),
            own_lesson,
            by.as_deref(),
        )
        .await
        .map_err(storage_failure)?;
    tracing::info!(
        target: "giap::trace",
        kind = "reply_corrected",
        chars = text.chars().count(),
        "a member corrected a reply and Goose kept a lesson"
    );
    Ok(Json(json!({
        "correction": ReplyCorrection {
            text,
            lesson: Some(KeptLesson {
                id: kept.id().to_string(),
                text: lesson,
            }),
        },
    })))
}

/// `DELETE …/correction`: undo it, taking away the lesson Goose kept. The vote stays.
async fn undo(
    State(state): State<Arc<AppState>>,
    principal: Option<Extension<Principal>>,
    Path((session_id, message_id)): Path<(String, String)>,
) -> Result<StatusCode, Failure> {
    let reply = reply_of(&state, principal.as_ref(), &session_id, &message_id).await?;
    forget_lesson(&state, &reply).await?;
    state
        .session_storage
        .set_message_correction(&session_id, &message_id, None, None, None)
        .await
        .map_err(storage_failure)?;
    Ok(StatusCode::NO_CONTENT)
}
