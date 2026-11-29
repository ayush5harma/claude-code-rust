// SPDX-License-Identifier: Apache-2.0

use crate::agent::client::{AgentConnection, CommandReceiver};
use crate::agent::events::ClientEvent;
use crate::agent::model::{self, SessionId, TaskItem, TaskStatus, TaskUpdateSource};
use crate::agent::wire::BridgeCommand;
use crate::app::events::{handle_client_event, handle_terminal_event};
use crate::app::keymap::{
    AppAction, KeyAction, KeyBinding, KeyBindingSource, KeyContext, ResolvedKeymap,
};
use crate::app::{App, MessageBlock};
use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};
use std::rc::Rc;

const SESSION: &str = "session-1";

fn connected_app() -> (App, CommandReceiver) {
    let mut app = App::test_default();
    let (conn, commands) = AgentConnection::test_channel();
    app.session_runtime.conn = Some(Rc::new(conn));
    app.session_runtime.session_id = Some(SessionId::new(SESSION));
    (app, commands)
}

fn key(app: &mut App, code: KeyCode, modifiers: KeyModifiers) {
    handle_terminal_event(app, Event::Key(KeyEvent::new(code, modifiers)));
}

fn ctrl(app: &mut App, ch: char) {
    key(app, KeyCode::Char(ch), KeyModifiers::CONTROL);
}

/// A task row as the bridge projects the SDK lifecycle: `is_backgrounded` is
/// false while the spawning tool call blocks on it and true once it moved.
fn task(id: &str, task_type: &str, status: TaskStatus, backgrounded: bool) -> TaskItem {
    let mut task = TaskItem::new(id, format!("Task {id}"), status);
    task.metadata =
        Some(serde_json::json!({ "task_type": task_type, "is_backgrounded": backgrounded }));
    task.source_tool_call_id = Some(format!("toolu-{id}"));
    task
}

fn lifecycle(app: &mut App, tasks: Vec<TaskItem>) {
    handle_client_event(
        app,
        ClientEvent::SessionUpdate {
            session_id: SESSION.to_owned(),
            update: model::SessionUpdate::TaskStateUpdate(
                model::TaskStateUpdate::new(TaskUpdateSource::Lifecycle).tasks(tasks),
            ),
        },
    );
}

fn sent(commands: &mut CommandReceiver) -> Vec<BridgeCommand> {
    std::iter::from_fn(|| commands.try_recv().ok()).map(|envelope| envelope.command).collect()
}

fn background(tool_use_id: Option<&str>) -> BridgeCommand {
    BridgeCommand::BackgroundTasks {
        session_id: SESSION.to_owned(),
        tool_use_id: tool_use_id.map(str::to_owned),
    }
}

/// Text of the system notices in the chat transcript, oldest first.
fn chat_notices(app: &App) -> Vec<String> {
    app.transcript
        .messages
        .iter()
        .flat_map(|message| &message.blocks)
        .filter_map(|block| match block {
            MessageBlock::Notice(notice) => Some(notice.text.text.clone()),
            MessageBlock::Text(text) => Some(text.text.clone()),
            _ => None,
        })
        .collect()
}

fn answer(app: &mut App, session_id: &str, backgrounded: bool, error: Option<&str>) {
    handle_client_event(
        app,
        ClientEvent::BackgroundTasksResult {
            session_id: session_id.to_owned(),
            tool_use_id: None,
            backgrounded,
            error: error.map(str::to_owned),
        },
    );
}

#[test]
fn the_background_key_asks_for_every_foreground_task_only_while_one_runs() {
    let (mut app, mut commands) = connected_app();
    lifecycle(
        &mut app,
        vec![
            task("shell-bg", "local_bash", TaskStatus::InProgress, true),
            task("shell-done", "local_bash", TaskStatus::Completed, false),
        ],
    );
    ctrl(&mut app, 'x');
    assert_eq!(sent(&mut commands), [], "a background or finished task is not in the foreground");
    let notices = chat_notices(&app);
    assert!(
        notices.iter().any(|text| text.contains("No task is running in the foreground")),
        "{notices:?}"
    );

    lifecycle(&mut app, vec![task("shell-fg", "local_bash", TaskStatus::InProgress, false)]);
    ctrl(&mut app, 'x');
    // From the composer it is the official Ctrl+B: every foreground task, named by none.
    assert_eq!(sent(&mut commands), [background(None)]);
    assert!(app.input.is_empty(), "the key does not type into the draft");
}

#[test]
fn readline_ctrl_b_keeps_moving_the_cursor_and_never_backgrounds() {
    let (mut app, mut commands) = connected_app();
    lifecycle(&mut app, vec![task("shell-fg", "local_bash", TaskStatus::InProgress, false)]);
    for ch in ['a', 'b'] {
        key(&mut app, KeyCode::Char(ch), KeyModifiers::NONE);
    }
    ctrl(&mut app, 'b');
    key(&mut app, KeyCode::Char('x'), KeyModifiers::NONE);
    assert_eq!(app.input.text(), "axb");
    assert_eq!(sent(&mut commands), []);
}

#[test]
fn the_agents_list_and_view_target_only_the_selected_foreground_agent() {
    let (mut app, mut commands) = connected_app();
    lifecycle(
        &mut app,
        vec![
            task("agent-fg", "local_agent", TaskStatus::InProgress, false),
            task("agent-bg", "local_agent", TaskStatus::InProgress, true),
        ],
    );
    // The agents view has its own notice line; the Ctrl+T list has none, so its
    // explanation waits in the chat it returns to.
    for (open, in_view) in [
        (crate::app::agents::open_task_list as fn(&mut App), false),
        (crate::app::agents::open as fn(&mut App), true),
    ] {
        open(&mut app);
        app.agents.selected_task_id = Some("agent-fg".to_owned());
        let _ = sent(&mut commands);
        ctrl(&mut app, 'x');
        assert_eq!(sent(&mut commands), [background(Some("toolu-agent-fg"))], "view {in_view}");

        app.agents.selected_task_id = Some("agent-bg".to_owned());
        app.agents.notice = None;
        let chat_before = chat_notices(&app).len();
        ctrl(&mut app, 'x');
        let _ = sent(&mut commands);
        let explained = app.agents.notice.as_ref().map(|notice| notice.text.clone());
        let chat_after = chat_notices(&app);
        if in_view {
            assert!(explained.is_some_and(|text| text.contains("foreground")));
            assert_eq!(chat_after.len(), chat_before);
        } else {
            assert_eq!(explained, None);
            assert!(chat_after[chat_before..].iter().any(|text| text.contains("foreground")));
        }
        crate::app::view::set_chat_surface(&mut app);
    }
    ctrl(&mut app, 'x');
    assert_eq!(
        sent(&mut commands),
        [background(None)],
        "back in chat, a selection left from the list does not narrow the request"
    );
}

#[test]
fn answers_explain_only_what_did_not_happen_and_leave_rows_to_the_lifecycle() {
    let (mut app, _commands) = connected_app();
    lifecycle(&mut app, vec![task("shell-fg", "local_bash", TaskStatus::InProgress, false)]);
    let rows_before = app.sdk_inventory.tasks.clone();

    answer(&mut app, SESSION, true, None);
    assert_eq!(chat_notices(&app), Vec::<String>::new(), "success shows through the task row");

    answer(&mut app, SESSION, false, Some("Background tasks are disabled in this session."));
    let notices = chat_notices(&app);
    assert_eq!(notices.len(), 1, "{notices:?}");
    assert!(notices[0].contains("Background tasks are disabled in this session."));

    answer(&mut app, SESSION, false, None);
    let notices = chat_notices(&app);
    assert_eq!(notices.len(), 2, "{notices:?}");
    assert!(notices[1].contains("no longer running in the foreground"), "{notices:?}");

    answer(&mut app, "another-session", false, Some("stale"));
    assert_eq!(chat_notices(&app).len(), 2, "an answer for another session is dropped");
    assert_eq!(app.sdk_inventory.tasks, rows_before, "only the lifecycle moves a task row");
}

#[test]
fn the_background_action_follows_a_remapped_key() {
    let (mut app, mut commands) = connected_app();
    let action = KeyAction::from_id("app.background_tasks").expect("catalogued action id");
    assert_eq!(action, KeyAction::App(AppAction::BackgroundTasks));
    app.keymap = ResolvedKeymap::from_bindings([KeyBinding::new(
        KeyContext::ChatInput,
        "ctrl-n".parse().expect("key"),
        action,
        KeyBindingSource::Config,
    )])
    .expect("remapped keymap");
    lifecycle(&mut app, vec![task("shell-fg", "local_bash", TaskStatus::InProgress, false)]);
    ctrl(&mut app, 'x');
    assert_eq!(sent(&mut commands), []);
    ctrl(&mut app, 'n');
    assert_eq!(sent(&mut commands), [background(None)]);
}
