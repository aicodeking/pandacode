//! Turn launches whose origin is fixed by where they come from: the webview's send command
//! and the launches nobody at this Mac started (agent tools, bots). See `turn_origin`.

use crate::turn_origin::Origin;
use crate::{AppState, Result};
use tauri::State;

/// The webview's send: unattended unless `attended: true`, a queued entry's recorded origin or
/// a `follow_up`'s run origin says otherwise (`turn_origin::send_origin`). In a module so the
/// crate's own callers (headless, overlay) keep `crate::send_message`.
pub(crate) mod send_command {
    use crate::{AppState, Result};
    use tauri::State;

    #[tauri::command]
    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn send_message(
        app: tauri::AppHandle,
        state: State<'_, AppState>,
        session_id: String,
        text: String,
        image_ids: Option<Vec<String>>,
        moodboard_ids: Option<Vec<String>>,
        queue_entry_id: Option<String>,
        follow_up: Option<bool>,
        attended: Option<bool>,
    ) -> Result<()> {
        let origin = crate::turn_origin::send_origin(&session_id, queue_entry_id.as_deref(), follow_up, attended);
        let queued = queue_entry_id.as_deref().and_then(|id| Some(crate::message_queue::send_id(id, crate::turn_origin::taken_digest(id)?)));
        crate::send_message_from(app, state, session_id, text, image_ids, moodboard_ids, origin, queued).await?;
        crate::turn_origin::delivered(queue_entry_id.as_deref());
        Ok(())
    }
}

/// A turn an agent tool starts in another task (`start_task`, `send_message`): nobody at this
/// Mac asked for it, so it is unattended and gets no host computer tools.
pub(crate) async fn launch_agent_started(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    session_id: String,
    text: Option<String>,
    expected_project: Option<String>,
) -> Result<()> {
    crate::launch_operation_admitted(
        app,
        state,
        session_id,
        text,
        None,
        crate::OperationAdmission {
            expected_project,
            goal: None,
            team: None,
            cloud_attach: false,
            kind: None,
            command: None,
            retry: None,
            origin: Origin::Unattended,
        },
    )
    .await
}

/// A turn nobody at this Mac started, with attachments: an agent tool's, or a bot's chat turn
/// (`bots::gateway`, `bots::failover`), so a webview follow-up after the thread leaves its bot
/// still takes an unattended origin.
pub(crate) async fn launch_unattended(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    session_id: String,
    text: Option<String>,
    image_ids: Option<Vec<String>>,
    expected_project: Option<String>,
) -> Result<()> {
    crate::launch_operation_admitted(
        app,
        state,
        session_id,
        text,
        image_ids,
        crate::OperationAdmission {
            expected_project,
            goal: None,
            team: None,
            cloud_attach: false,
            kind: None,
            command: None,
            retry: None,
            origin: Origin::Unattended,
        },
    )
    .await
}
