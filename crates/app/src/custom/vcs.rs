//! Background TortoiseOverlays (SVN/Git) status state attached to each Explorer tab.

use std::collections::{HashMap, HashSet, VecDeque};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use arke_core::entry::{Entry, EntryKind};
use arke_custom_vcs::VcsStatus;
use gpui::{Context, Task};

use crate::explorer::{AppEvent, Explorer, spawn_thread};

/// Maximum folders retained in the in-memory back/forward cache per tab.
const CACHED_FOLDERS: usize = 32;

/// Immutable snapshot of VCS statuses by entry name for cheap per-frame reads.
pub(crate) type VcsMap = Arc<HashMap<Arc<str>, VcsStatus>>;

/// Per-tab VCS overlay status cache and background query coordinator.
#[derive(Default)]
pub(crate) struct VcsStates {
    dir: Option<PathBuf>,
    version: Option<u64>,
    states: VcsMap,
    asked: HashSet<Arc<str>>,
    inflight: bool,
    queued: Vec<(Arc<str>, bool)>,
    cache: VecDeque<(PathBuf, VcsMap)>,
    recheck: Option<Task<()>>,
    active_before: bool,
}

impl VcsStates {
    /// Returns the current immutable snapshot for `Marks`.
    pub(crate) fn snapshot(&self) -> VcsMap {
        Arc::clone(&self.states)
    }

    /// Remembers `active` and returns `true` only on an inactive -> active transition.
    pub(crate) fn became_active(&mut self, active: bool) -> bool {
        let rose = active && !self.active_before;
        self.active_before = active;
        rose
    }

    fn cached(&self, dir: &Path) -> Option<VcsMap> {
        self.cache
            .iter()
            .rev()
            .find(|(path, _)| path == dir)
            .map(|(_, states)| Arc::clone(states))
    }

    fn remember(&mut self, dir: &Path, states: &VcsMap) {
        self.cache.retain(|(path, _)| path != dir);
        if self.cache.len() >= CACHED_FOLDERS {
            self.cache.pop_front();
        }
        self.cache
            .push_back((dir.to_path_buf(), Arc::clone(states)));
    }
}

impl Explorer {
    /// Keeps `self.vcs` aligned with the active directory model before each render.
    pub(crate) fn sync_vcs_states(&mut self) {
        let Some(model) = self.model.as_ref() else {
            return;
        };
        if arke_core::site::off_disk(&model.path) {
            if self.vcs.dir.is_some() || !self.vcs.states.is_empty() {
                self.vcs.dir = None;
                self.vcs.version = None;
                self.vcs.states = VcsMap::default();
                self.vcs.asked.clear();
                self.vcs.queued.clear();
                self.vcs.inflight = false;
                self.vcs.recheck = None;
            }
            return;
        }
        if self.vcs.dir.as_deref() != Some(model.path.as_path()) {
            let cached = self.vcs.cached(&model.path).unwrap_or_default();
            self.vcs.dir = Some(model.path.clone());
            self.vcs.version = None;
            self.vcs.states = cached;
            self.vcs.asked.clear();
            self.vcs.queued.clear();
            self.vcs.inflight = false;
            self.vcs.recheck = None;
        }
        if model.complete && self.vcs.version != Some(model.version) {
            self.vcs.version = Some(model.version);
            // Keep existing statuses on screen while visible rows re-query to avoid flicker.
            self.vcs.asked.clear();
        }
    }

    /// Queues TortoiseOverlays lookups for visible entries that have not been asked yet.
    pub(crate) fn vcs_items_shown(
        &self,
        entries: &[Entry],
        range: Range<usize>,
        cx: &mut Context<Self>,
    ) {
        if cfg!(test) {
            return;
        }
        let Some(dir) = self.vcs.dir.as_ref() else {
            return;
        };
        if arke_core::site::off_disk(dir) {
            return;
        }
        let end = range.end.min(entries.len());
        let unread: Vec<(Arc<str>, bool)> = entries
            .get(range.start.min(end)..end)
            .unwrap_or_default()
            .iter()
            .filter(|entry| {
                matches!(entry.kind, EntryKind::Dir | EntryKind::File)
                    && !self.vcs.asked.contains(&entry.name)
            })
            .map(|entry| (Arc::clone(&entry.name), entry.kind == EntryKind::Dir))
            .collect();
        if unread.is_empty() {
            return;
        }
        let this = cx.entity().downgrade();
        let dir = dir.clone();
        cx.defer(move |cx| {
            let _ = this.update(cx, |this, cx| this.read_vcs_items(dir, unread, cx));
        });
    }

    /// Applies a finished background batch and dispatches any queued visible rows.
    pub(crate) fn handle_vcs_items(
        &mut self,
        dir: &Path,
        checked: &[Arc<str>],
        found: &[(Arc<str>, VcsStatus)],
        cx: &mut Context<Self>,
    ) {
        self.vcs.inflight = false;
        let same_dir = self.vcs.dir.as_deref() == Some(dir);
        if same_dir {
            let mut next = (*self.vcs.states).clone();
            let mut changed = false;
            let found_map: HashMap<&str, VcsStatus> = found
                .iter()
                .map(|(name, st)| (name.as_ref(), *st))
                .collect();
            for name in checked {
                match found_map.get(name.as_ref()).copied() {
                    Some(status) => {
                        if next.get(name).copied() != Some(status) {
                            next.insert(Arc::clone(name), status);
                            changed = true;
                        }
                    }
                    None => {
                        if next.remove(name).is_some() {
                            changed = true;
                        }
                    }
                }
            }
            if changed {
                let updated = Arc::new(next);
                self.vcs.remember(dir, &updated);
                self.vcs.states = updated;
                cx.notify();
            } else {
                let current = Arc::clone(&self.vcs.states);
                self.vcs.remember(dir, &current);
            }
        }
        if !self.vcs.queued.is_empty() {
            let pending = std::mem::take(&mut self.vcs.queued);
            if let Some(current) = self.vcs.dir.clone() {
                self.read_vcs_items(current, pending, cx);
            }
        }
    }

    /// Marks the current directory stale so visible rows re-query TortoiseOverlays.
    pub(crate) fn invalidate_vcs(&mut self, delay: Option<Duration>, cx: &mut Context<Self>) {
        if self.vcs.dir.is_none() {
            return;
        }
        match delay {
            None => {
                self.vcs.recheck = None;
                self.vcs.asked.clear();
                cx.notify();
            }
            Some(wait) => {
                self.vcs.recheck = Some(cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(wait).await;
                    let _ = this.update(cx, |this, cx| {
                        this.vcs.recheck = None;
                        this.vcs.asked.clear();
                        cx.notify();
                    });
                }));
            }
        }
    }

    fn read_vcs_items(
        &mut self,
        dir: PathBuf,
        items: Vec<(Arc<str>, bool)>,
        _cx: &mut Context<Self>,
    ) {
        if self.vcs.dir.as_deref() != Some(dir.as_path()) {
            return;
        }
        let fresh: Vec<(Arc<str>, bool)> = items
            .into_iter()
            .filter(|(name, _)| self.vcs.asked.insert(Arc::clone(name)))
            .collect();
        if fresh.is_empty() {
            return;
        }
        if self.vcs.inflight {
            self.vcs.queued.extend(fresh);
            return;
        }
        self.vcs.inflight = true;
        let checked: Vec<Arc<str>> = fresh.iter().map(|(name, _)| Arc::clone(name)).collect();
        let query: Vec<arke_custom_vcs::QueryItem> = fresh
            .into_iter()
            .map(|(name, is_dir)| arke_custom_vcs::QueryItem {
                name: name.to_string(),
                is_dir,
            })
            .collect();
        let tx = self.events_tx.clone();
        spawn_thread("vcs-overlay", move || {
            let found = arke_custom_vcs::query_batch(&dir, &query)
                .into_iter()
                .map(|(name, status)| (Arc::from(name), status))
                .collect();
            let _ = tx.send(AppEvent::VcsItems {
                dir,
                checked,
                found,
            });
        });
    }
}
