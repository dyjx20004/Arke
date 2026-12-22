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

/// Follow-up wait intervals after the first re-check so slow TortoiseSVN cache updates catch up.
const FOLLOW_UP_DELAYS: &[Duration] = &[
    Duration::from_millis(1200),
    Duration::from_millis(2500),
    Duration::from_millis(4000),
];

/// Builds progressive delay intervals for VCS re-checks (`None` starts immediately).
fn recheck_schedule(initial: Option<Duration>) -> Vec<Duration> {
    let mut delays = Vec::with_capacity(FOLLOW_UP_DELAYS.len() + usize::from(initial.is_some()));
    if let Some(wait) = initial {
        delays.push(wait);
    }
    delays.extend_from_slice(FOLLOW_UP_DELAYS);
    delays
}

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

    fn queue_or_take_fresh(
        &mut self,
        dir: &Path,
        items: Vec<(Arc<str>, bool)>,
    ) -> Option<Vec<(Arc<str>, bool)>> {
        if self.dir.as_deref() != Some(dir) {
            return None;
        }
        if self.inflight {
            for (name, is_dir) in items {
                if !self.asked.contains(&name)
                    && !self.queued.iter().any(|(existing, _)| existing == &name)
                {
                    self.queued.push((name, is_dir));
                }
            }
            return None;
        }
        let fresh: Vec<(Arc<str>, bool)> = items
            .into_iter()
            .filter(|(name, _)| self.asked.insert(Arc::clone(name)))
            .collect();
        if fresh.is_empty() {
            return None;
        }
        self.inflight = true;
        Some(fresh)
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

    /// Marks the current directory stale so visible rows re-query TortoiseOverlays now or progressively.
    pub(crate) fn invalidate_vcs(&mut self, delay: Option<Duration>, cx: &mut Context<Self>) {
        if self.vcs.dir.is_none() {
            return;
        }
        let target_dir = self.vcs.dir.clone();
        if delay.is_none() {
            self.vcs.asked.clear();
            cx.notify();
        }
        let waits = recheck_schedule(delay);
        self.vcs.recheck = Some(cx.spawn(async move |this, cx| {
            for wait in waits {
                cx.background_executor().timer(wait).await;
                let keep_going = this
                    .update(cx, |this, cx| {
                        if this.vcs.dir != target_dir {
                            this.vcs.recheck = None;
                            return false;
                        }
                        this.vcs.asked.clear();
                        cx.notify();
                        true
                    })
                    .unwrap_or(false);
                if !keep_going {
                    return;
                }
            }
            let _ = this.update(cx, |this, _| {
                this.vcs.recheck = None;
            });
        }));
    }

    fn read_vcs_items(
        &mut self,
        dir: PathBuf,
        items: Vec<(Arc<str>, bool)>,
        _cx: &mut Context<Self>,
    ) {
        let Some(fresh) = self.vcs.queue_or_take_fresh(&dir, items) else {
            return;
        };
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn queued_items_while_inflight_are_dispatched_next() {
        let dir = PathBuf::from(r"D:\work");
        let mut state = VcsStates {
            dir: Some(dir.clone()),
            ..VcsStates::default()
        };
        let first = state.queue_or_take_fresh(&dir, vec![(Arc::from("cqbaobei"), true)]);
        assert_eq!(first.as_ref().map(Vec::len), Some(1));
        assert!(state.inflight);

        // Second batch arrives while first is in flight: must wait without marking `asked`.
        let second = state.queue_or_take_fresh(
            &dir,
            vec![(Arc::from("ai-gzh"), true), (Arc::from("baobei"), true)],
        );
        assert!(second.is_none());
        assert_eq!(state.queued.len(), 2);

        // Duplicate while still in flight must not duplicate the queue entry.
        let dup = state.queue_or_take_fresh(&dir, vec![(Arc::from("ai-gzh"), true)]);
        assert!(dup.is_none());
        assert_eq!(state.queued.len(), 2);

        // First finishes; drained queue must dispatch all queued items without dropping them.
        state.inflight = false;
        let pending = std::mem::take(&mut state.queued);
        let dispatched = state.queue_or_take_fresh(&dir, pending);
        assert_eq!(dispatched.as_ref().map(Vec::len), Some(2));
    }

    #[test]
    fn recheck_schedule_includes_progressive_follow_ups() {
        let with_initial = recheck_schedule(Some(Duration::from_millis(300)));
        assert_eq!(
            with_initial,
            vec![
                Duration::from_millis(300),
                Duration::from_millis(1200),
                Duration::from_millis(2500),
                Duration::from_millis(4000),
            ]
        );
        let immediate = recheck_schedule(None);
        assert_eq!(immediate.len(), 3);
        assert_eq!(immediate[0], Duration::from_millis(1200));
    }
}
