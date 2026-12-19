use serde::{Deserialize, Serialize};

use crate::{
    aerospace::AerospaceWorkspaceId,
    stage::{StageWindow, WorkspaceRef},
    watch::watched_stage::StageEntry,
};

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
}
