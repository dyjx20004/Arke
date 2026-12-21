//! Custom TortoiseOverlays (SVN/Git) status probe crate.
//!
//! Runs `IShellIconOverlayIdentifier` queries inside an isolated helper process
//! (`arke.exe --vcs-host`) so no third-party shell DLL is ever loaded into the
//! main Arke process.

mod client;
mod config;
mod host;

use serde::{Deserialize, Serialize};

pub use client::{query_batch, should_probe_dir};
pub use config::VcsConfig;
pub use host::run_host;

/// CLI flag that starts the executable as the isolated VCS overlay host.
pub const HOST_ARG: &str = "--vcs-host";

/// Version-control overlay state reported by TortoiseOverlays handlers.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum VcsStatus {
    /// Tracked and clean (green check).
    Normal,
    /// Modified locally (red exclamation).
    Modified,
    /// Merge or update conflict (yellow warning triangle).
    Conflict,
    /// Locked in VCS (gold lock).
    Locked,
    /// Read-only / needs lock (gray check).
    ReadOnly,
    /// Scheduled for deletion (red cross).
    Deleted,
    /// Scheduled for addition (blue plus).
    Added,
    /// Ignored by VCS (gray minus).
    Ignored,
    /// Unversioned / untracked (blue question mark).
    Unversioned,
}

/// One directory entry sent to the VCS overlay host for classification.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct QueryItem {
    /// File or subfolder name relative to the requested directory.
    pub name: String,
    /// Whether the entry is a directory.
    pub is_dir: bool,
}

/// JSON request line sent from Arke to `--vcs-host`.
#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct Request {
    pub(crate) id: u64,
    pub(crate) dir: std::path::PathBuf,
    pub(crate) items: Vec<QueryItem>,
}

/// JSON reply line sent from `--vcs-host` back to Arke.
#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct Reply {
    pub(crate) id: u64,
    /// `false` when no TortoiseOverlays COM handlers are installed on this PC.
    pub(crate) available: bool,
    /// Items that matched one of the overlay handlers; absent items have no badge.
    pub(crate) statuses: Vec<(String, VcsStatus)>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_protocol_json() {
        let req = Request {
            id: 7,
            dir: std::path::PathBuf::from("D:\\work"),
            items: vec![
                QueryItem {
                    name: "repo".into(),
                    is_dir: true,
                },
                QueryItem {
                    name: "notes.txt".into(),
                    is_dir: false,
                },
            ],
        };
        let encoded = serde_json::to_string(&req).unwrap_or_default();
        let decoded: Request = serde_json::from_str(&encoded).unwrap_or(Request {
            id: 0,
            dir: std::path::PathBuf::new(),
            items: Vec::new(),
        });
        assert_eq!(decoded.id, 7);
        assert_eq!(decoded.items.len(), 2);
        assert!(decoded.items[0].is_dir);

        let reply = Reply {
            id: 7,
            available: true,
            statuses: vec![("repo".into(), VcsStatus::Modified)],
        };
        let encoded = serde_json::to_string(&reply).unwrap_or_default();
        assert!(encoded.starts_with("{\"id\":"));
        let decoded: Reply = serde_json::from_str(&encoded).unwrap_or(Reply {
            id: 0,
            available: false,
            statuses: Vec::new(),
        });
        assert!(decoded.available);
        assert_eq!(decoded.statuses, vec![("repo".into(), VcsStatus::Modified)]);
    }
}
