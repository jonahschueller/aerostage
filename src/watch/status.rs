use std::path::Path;

use anyhow::{Result, bail};
use serde::{Deserialize, Serialize};

use crate::{
    aerospace::AerospaceWorkspaceId,
    cli::CommandHandler,
    common::format::format_table,
    config::Config,
    stage::{StageWindow, WorkspaceRef, run_files::RunFiles},
    watch::{
        control::{
            Request, Response,
            client::{self, ControlError},
        },
        watched_stage::StageEntry,
    },
};

pub struct StatusCommandHandler {
    pub stage: Option<String>,
    pub json_output: bool,
}

impl CommandHandler for StatusCommandHandler {
    fn run_command(&self, config: &Config) -> Result<()> {
        let stage_name = config.resolve_stage_name(self.stage.as_deref());
        let files = RunFiles::for_stage(config, &config.stage_directory.join(stage_name))?;
        let entries = query(&files)?;

        if self.json_output {
            let output = StatusOutput {
                stage: stage_name,
                path: &files.stage,
                watched: entries.is_some(),
                entries: entries.as_deref().unwrap_or_default(),
            };
            println!("{}", serde_json::to_string_pretty(&output)?);
        } else {
            match entries {
                Some(entries) => print!("{}", render(stage_name, &entries)?),
                None => println!("Stage '{stage_name}' is not watched."),
            }
        }
        Ok(())
    }
}

#[derive(Serialize)]
struct StatusOutput<'a> {
    stage: &'a str,
    path: &'a Path,
    watched: bool,
    entries: &'a [EntryStatus],
}

fn query(files: &RunFiles) -> Result<Option<Vec<EntryStatus>>> {
    match client::send(files, &Request::Status) {
        Ok(Response::Status { entries }) => Ok(Some(entries)),
        Ok(Response::Error { message }) => {
            bail!("the watch could not report its status: {message}")
        }
        Ok(other) => bail!("unexpected reply to status: {other:?}"),
        Err(ControlError::NotWatched { .. }) => Ok(None),
        Err(err) => Err(err.into()),
    }
}

fn render(stage_name: &str, entries: &[EntryStatus]) -> Result<String> {
    let bound = entries
        .iter()
        .filter(|entry| matches!(entry.state, EntryState::Bound { .. }))
        .count();
    let mut output = format!(
        "Stage '{stage_name}' is watched: {bound} of {} entries bound.\n",
        entries.len()
    );
    if entries.is_empty() {
        return Ok(output);
    }

    let mut rows = vec![["WORKSPACE", "APP", "TITLE", "STATE"].map(String::from)];
    rows.extend(entries.iter().map(|entry| {
        let workspace = match (&entry.workspace, &entry.state) {
            (WorkspaceRef::Focused, EntryState::Bound { window_workspace }) => {
                format!("{} ({window_workspace})", entry.workspace)
            }
            (workspace, _) => workspace.to_string(),
        };
        let window = &entry.window;
        let app = window.app.as_ref().or(window.bundle_id.as_ref());
        let state = match entry.state {
            EntryState::Bound { .. } => "bound",
            EntryState::Waiting => "waiting",
        };
        [
            workspace,
            app.cloned().unwrap_or_default(),
            window.title.clone().unwrap_or_default(),
            state.to_string(),
        ]
    }));
    let rows: Vec<Vec<&str>> = rows
        .iter()
        .map(|row| row.iter().map(String::as_str).collect())
        .collect();
    let rows: Vec<&[&str]> = rows.iter().map(Vec::as_slice).collect();

    output.push('\n');
    output.push_str(&format_table(&rows)?);
    Ok(output)
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EntryStatus {
    pub workspace: WorkspaceRef,
    #[serde(flatten)]
    pub window: StageWindow,
    #[serde(flatten)]
    pub state: EntryState,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum EntryState {
    Bound {
        window_workspace: AerospaceWorkspaceId,
    },
    Waiting,
}

impl From<&StageEntry> for EntryStatus {
    fn from(entry: &StageEntry) -> Self {
        let state = match &entry.binding {
            Some(binding) => EntryState::Bound {
                window_workspace: binding.workspace.clone(),
            },
            None => EntryState::Waiting,
        };
        Self {
            workspace: entry.workspace.clone(),
            window: entry.window.clone(),
            state,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    fn slack(state: EntryState) -> EntryStatus {
        EntryStatus {
            workspace: WorkspaceRef::Focused,
            window: StageWindow {
                app: Some("Slack".into()),
                title: None,
                bundle_id: None,
            },
            state,
        }
    }

    #[test]
    fn an_entry_status_is_one_flat_json_object() {
        let bound = slack(EntryState::Bound {
            window_workspace: "4".into(),
        });

        assert_eq!(
            serde_json::to_string(&bound).unwrap(),
            r#"{"workspace":"@focused","app":"Slack","title":null,"bundle_id":null,"state":"bound","window_workspace":"4"}"#
        );
    }

    #[test]
    fn an_entry_status_reads_back_as_written() {
        for status in [
            slack(EntryState::Waiting),
            slack(EntryState::Bound {
                window_workspace: "4".into(),
            }),
        ] {
            let json = serde_json::to_string(&status).unwrap();

            assert_eq!(serde_json::from_str::<EntryStatus>(&json).unwrap(), status);
        }
    }

    fn entry(workspace: &str, app: &str, title: Option<&str>, state: EntryState) -> EntryStatus {
        EntryStatus {
            workspace: WorkspaceRef::from(workspace),
            window: StageWindow {
                app: Some(app.into()),
                title: title.map(String::from),
                bundle_id: None,
            },
            state,
        }
    }

    #[test]
    fn render_lists_each_entry_with_its_state() {
        let entries = [
            entry(
                "1",
                "Safari",
                Some("Docs"),
                EntryState::Bound {
                    window_workspace: "1".into(),
                },
            ),
            entry(
                "@focused",
                "Slack",
                None,
                EntryState::Bound {
                    window_workspace: "4".into(),
                },
            ),
            entry("2", "Zed", None, EntryState::Waiting),
        ];

        assert_eq!(
            render("work", &entries).unwrap(),
            "Stage 'work' is watched: 2 of 3 entries bound.\n\n\
             WORKSPACE    | APP    | TITLE | STATE  \n\
             1            | Safari | Docs  | bound  \n\
             @focused (4) | Slack  |       | bound  \n\
             2            | Zed    |       | waiting\n"
        );
    }

    #[test]
    fn render_of_an_empty_stage_has_no_table() {
        assert_eq!(
            render("work", &[]).unwrap(),
            "Stage 'work' is watched: 0 of 0 entries bound.\n"
        );
    }

    #[test]
    fn an_unwatched_stage_has_no_status() {
        let dir = std::env::temp_dir().join(format!("aerostage-status-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let config = Config {
            run_directory: dir.join("run"),
            ..Config::with_stage_dir(dir.join("stages"))
        };
        let files = RunFiles::for_stage(&config, &dir.join("stages/work")).unwrap();

        assert!(query(&files).unwrap().is_none());
        let _ = fs::remove_dir_all(dir);
    }
}
