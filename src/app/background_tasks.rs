// SPDX-License-Identifier: Apache-2.0

//! Moving a foreground task, a Bash command or subagent its tool call blocks
//! on, to the background: the official CLI's Ctrl+B.
//!
//! Which tasks are in the foreground is read from the task lifecycle the app
//! already holds (`sdk_inventory.tasks`). The SDK reports `is_backgrounded`
//! false when a foreground task starts and true once it moves, so nothing here
//! records what was asked: the row changes through that lifecycle, and the
//! blocked tool call returns its own "running in the background" result. Only
//! what did not happen is explained.

use super::agents::{Notice, NoticeKind};
use super::events::push_submission_feedback;
use super::{App, FullscreenView, SurfaceMode, SystemSeverity};
use crate::agent::model::{TaskItem, TaskStatus};

const NOTHING_IN_FOREGROUND: &str = "No task is running in the foreground.";
const SELECTION_NOT_IN_FOREGROUND: &str =
    "Only an agent running in the foreground can be moved to the background.";
const LEFT_FOREGROUND: &str = "That task was no longer running in the foreground.";

/// A task its spawning tool call is still blocked on. The SDK sets
/// `is_backgrounded` on Bash and subagent tasks only; any other task, or one
/// it has not described, is not offered.
fn is_foreground(task: &TaskItem) -> bool {
    task.status == TaskStatus::InProgress
        && task.metadata.as_ref().and_then(|metadata| metadata.get("is_backgrounded")?.as_bool())
            == Some(false)
}

/// From the composer: every foreground task, as Ctrl+B does in the official CLI.
pub(crate) fn background_all(app: &mut App) -> bool {
    if app.session_runtime.session_id.is_none() {
        return false;
    }
    if !app.sdk_inventory.tasks.iter().any(is_foreground) {
        explain(app, SystemSeverity::Info, NOTHING_IN_FOREGROUND);
        return true;
    }
    send(app, None);
    true
}

/// From the Ctrl+T list or the agents view: only the selected agent, named by
/// the tool call that started it.
pub(crate) fn background_selected(app: &mut App) {
    if app.session_runtime.session_id.is_none() {
        return;
    }
    let target = app.agents.selected_task_id.as_deref().and_then(|id| {
        app.sdk_inventory
            .tasks
            .iter()
            .find(|task| task.task_id == id && is_foreground(task))?
            .source_tool_call_id
            .clone()
    });
    match target {
        Some(tool_use_id) => send(app, Some(tool_use_id)),
        None => explain(app, SystemSeverity::Info, SELECTION_NOT_IN_FOREGROUND),
    }
}

fn send(app: &mut App, tool_use_id: Option<String>) {
    let (Some(session_id), Some(conn)) =
        (app.session_runtime.session_id.as_ref(), app.session_runtime.conn.clone())
    else {
        return;
    };
    if let Err(error) = conn.background_tasks(session_id.to_string(), tool_use_id) {
        explain(app, SystemSeverity::Error, &format!("Could not move to the background: {error}"));
    }
}

/// The SDK's answer. Success needs no words: the task row and the tool result
/// already show it.
pub(crate) fn apply_result(
    app: &mut App,
    tool_use_id: Option<&str>,
    backgrounded: bool,
    error: Option<String>,
) {
    match (backgrounded, error) {
        // The SDK throws when background tasks are disabled for the session.
        (_, Some(error)) => explain(
            app,
            SystemSeverity::Warning,
            &format!("Could not move to the background: {error}"),
        ),
        // Only a named task can be refused, when it left the foreground first.
        (false, None) => {
            tracing::debug!(
                target: crate::logging::targets::APP_SESSION,
                event_name = "background_task_not_foreground",
                message = "background request named a task no longer in the foreground",
                outcome = "skipped",
                tool_use_id = tool_use_id.unwrap_or("<all>"),
            );
            explain(app, SystemSeverity::Info, LEFT_FOREGROUND);
        }
        (true, None) => {}
    }
}

/// The agents view has a notice line of its own; anywhere else, including the
/// Ctrl+T list, the note goes to the chat, where it stays after the list closes.
fn explain(app: &mut App, severity: SystemSeverity, text: &str) {
    if app.surface_mode == SurfaceMode::Fullscreen(FullscreenView::Agents) {
        let kind = match severity {
            SystemSeverity::Info => NoticeKind::Info,
            SystemSeverity::Warning | SystemSeverity::Error => NoticeKind::Error,
        };
        app.agents.notice = Some(Notice { kind, text: text.to_owned() });
        return;
    }
    push_submission_feedback(app, severity, text);
}

#[cfg(test)]
mod tests;
