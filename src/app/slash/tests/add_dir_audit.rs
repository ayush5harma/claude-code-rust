// SPDX-License-Identifier: Apache-2.0

use super::*;
use crate::agent::{client::CommandReceiver, events::ClientEvent, wire::BridgeCommand};

fn submit(app: &mut App, text: &str) {
    app.input.set_text(text);
    crate::app::input_submit::submit_input(app);
}

fn fixture(dir: &std::path::Path) -> (App, CommandReceiver) {
    let (mut app, commands) = crate::app::test_support::app_with_connection();
    app.cwd_raw = dir.display().to_string();
    app.session_runtime.session_id = Some("add-dir-session".into());
    (app, commands)
}

fn no_command(commands: &mut CommandReceiver) {
    assert!(matches!(commands.try_recv(), Err(tokio::sync::mpsc::error::TryRecvError::Empty)));
}

fn last_notice(app: &App) -> (MessageRole, String) {
    let message = app.transcript.messages.last().expect("notice");
    let text = message
        .blocks
        .iter()
        .filter_map(|block| match block {
            MessageBlock::Text(text) => Some(text.text.as_str()),
            MessageBlock::Notice(notice) => Some(notice.text.text.as_str()),
            _ => None,
        })
        .collect::<String>();
    (message.role.clone(), text)
}

#[tokio::test(flavor = "current_thread")]
async fn the_resolved_directory_is_sent_and_only_the_sdk_answer_confirms_it() {
    tokio::task::LocalSet::new()
        .run_until(async {
            let project = tempfile::tempdir().expect("project");
            std::fs::create_dir(project.path().join("shared docs")).expect("directory");
            let (mut app, mut commands) = fixture(project.path());
            let before = app.transcript.messages.len();
            submit(&mut app, "/add-dir shared docs");
            tokio::task::yield_now().await;
            let expected = project.path().join("shared docs").canonicalize().expect("canonical");
            assert_eq!(
                commands.try_recv().expect("add directory command").command,
                BridgeCommand::AddDirectory {
                    session_id: "add-dir-session".to_owned(),
                    directory: expected.to_str().expect("UTF-8").to_owned(),
                }
            );
            // Nothing is reported as added until the bridge says the SDK accepted it.
            assert_eq!(app.status, AppStatus::CommandPending);
            assert_eq!(app.transcript.messages.len(), before);

            crate::app::handle_client_event(
                &mut app,
                ClientEvent::DirectoryAdded {
                    session_id: "add-dir-session".to_owned(),
                    directory: expected.to_str().expect("UTF-8").to_owned(),
                },
            );
            assert_eq!(app.status, AppStatus::Ready);
            let (role, text) = last_notice(&app);
            assert_eq!(role, MessageRole::System(Some(SystemSeverity::Info)));
            assert!(text.contains(expected.to_str().expect("UTF-8")), "{text}");
        })
        .await;
}

#[tokio::test(flavor = "current_thread")]
async fn an_sdk_refusal_releases_the_input_and_reports_the_reason() {
    tokio::task::LocalSet::new()
        .run_until(async {
            let project = tempfile::tempdir().expect("project");
            std::fs::create_dir(project.path().join("extra")).expect("directory");
            let (mut app, mut commands) = fixture(project.path());
            submit(&mut app, "/add-dir extra");
            tokio::task::yield_now().await;
            commands.try_recv().expect("add directory command");
            crate::app::handle_client_event(
                &mut app,
                ClientEvent::SlashCommandError {
                    session_id: Some("add-dir-session".to_owned()),
                    message: "The SDK refused to add extra: invalid".to_owned(),
                },
            );
            assert_eq!(app.status, AppStatus::Ready);
            let (role, text) = last_notice(&app);
            assert_eq!(role, MessageRole::System(Some(SystemSeverity::Error)));
            assert!(text.contains("refused"), "{text}");
        })
        .await;
}

#[tokio::test(flavor = "current_thread")]
async fn an_invalid_path_sends_nothing_and_names_the_problem() {
    tokio::task::LocalSet::new()
        .run_until(async {
            let project = tempfile::tempdir().expect("project");
            std::fs::write(project.path().join("file.txt"), "x").expect("file");
            let (mut app, mut commands) = fixture(project.path());
            for target in ["absent", "file.txt"] {
                submit(&mut app, &format!("/add-dir {target}"));
                tokio::task::yield_now().await;
                no_command(&mut commands);
                assert_eq!(app.status, AppStatus::Ready);
                let (role, text) = last_notice(&app);
                assert!(matches!(role, MessageRole::System(_)));
                assert!(text.contains(target) && text.contains("existing directory"), "{text}");
            }
        })
        .await;
}

#[tokio::test(flavor = "current_thread")]
async fn a_confirmation_for_another_session_does_not_release_the_command() {
    tokio::task::LocalSet::new()
        .run_until(async {
            let project = tempfile::tempdir().expect("project");
            std::fs::create_dir(project.path().join("extra")).expect("directory");
            let (mut app, mut commands) = fixture(project.path());
            submit(&mut app, "/add-dir extra");
            tokio::task::yield_now().await;
            commands.try_recv().expect("add directory command");
            crate::app::handle_client_event(
                &mut app,
                ClientEvent::DirectoryAdded {
                    session_id: "old-session".to_owned(),
                    directory: "/elsewhere".to_owned(),
                },
            );
            assert_eq!(app.status, AppStatus::CommandPending);
        })
        .await;
}

#[test]
fn the_command_needs_a_path_and_runs_only_between_turns() {
    let classify = |input: &str| ResolvedSubmission::resolve(input.to_owned()).class();
    assert_eq!(classify("/add-dir"), SubmissionClass::Invalid);
    assert_eq!(classify("/add-dir ../my docs"), SubmissionClass::TurnExclusive);
}
