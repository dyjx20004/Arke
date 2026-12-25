//! Global account center state and background GitHub Gist sync coordinator.
//!
//! Token never touches JSON files; it lives exclusively in Windows Credential Manager.
//! Metadata (`account_sync.json`) and cached avatar (`account_avatar.img`) sit beside
//! `settings.json` (so portable mode works automatically).

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use gpui::{App, AppContext, ClipboardItem, Context, Entity, Global, Task};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::custom::gist_sync::{
    PollResult, SyncDecision, SyncEnvelope, SyncError, build_envelope, create_sync_gist,
    decide_sync, delete_token, download_avatar, fetch_user, find_sync_gist, load_token,
    poll_device_token, request_device_code, save_token, unix_now, update_sync_gist,
};
use crate::custom::sync_scope;
use crate::settings::{Settings, SettingsStore};

/// Delay before running the startup sync check so launch frames stay instantaneous.
const STARTUP_SYNC_DELAY: Duration = Duration::from_millis(1500);
/// Debounce window before uploading local settings changes.
const UPLOAD_DEBOUNCE: Duration = Duration::from_secs(3);

/// Non-secret local metadata stored in `account_sync.json`.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct AccountMeta {
    pub(crate) custom_nickname: String,
    pub(crate) github_login: String,
    pub(crate) github_name: Option<String>,
    pub(crate) avatar_url: Option<String>,
    pub(crate) gist_id: Option<String>,
    pub(crate) base_hash: Option<String>,
    pub(crate) last_synced_at: Option<u64>,
    pub(crate) auto_sync: bool,
}

impl AccountMeta {
    fn new_default() -> Self {
        Self {
            auto_sync: true,
            ..Self::default()
        }
    }

    /// Best display name: custom nickname, then GitHub display name, then GitHub login.
    pub(crate) fn display_name(&self) -> Option<&str> {
        let custom = self.custom_nickname.trim();
        if !custom.is_empty() {
            return Some(custom);
        }
        if let Some(name) = self.github_name.as_deref().map(str::trim)
            && !name.is_empty()
        {
            return Some(name);
        }
        let login = self.github_login.trim();
        (!login.is_empty()).then_some(login)
    }
}

/// Live sync conflict awaiting user resolution.
#[derive(Clone, Debug)]
pub(crate) struct SyncConflict {
    pub(crate) gist_id: String,
    pub(crate) device: String,
    pub(crate) hash: String,
    pub(crate) settings: Value,
}

/// Current sync status shown on the avatar dot and inside the account panel.
#[derive(Clone, Debug)]
pub(crate) enum SyncStatus {
    Unlinked,
    Syncing,
    Synced,
    Conflict(SyncConflict),
    Error(SyncError),
}

/// Active GitHub OAuth Device Flow session waiting for browser approval.
#[derive(Clone, Debug)]
pub(crate) struct DeviceLogin {
    pub(crate) user_code: String,
    pub(crate) verification_uri: String,
}

/// Global handle to the `AccountStore` entity.
pub(crate) struct GlobalAccount(pub(crate) Entity<AccountStore>);

impl Global for GlobalAccount {}

/// Account center store observed by the sidebar and floating panel.
#[expect(
    clippy::struct_excessive_bools,
    reason = "independent account lifecycle and sync flags"
)]
pub(crate) struct AccountStore {
    pub(crate) meta: AccountMeta,
    pub(crate) status: SyncStatus,
    pub(crate) connected: bool,
    pub(crate) avatar_path: Option<PathBuf>,
    pub(crate) avatar_rev: u64,
    pub(crate) panel_open: bool,
    pub(crate) loaded: bool,
    pub(crate) busy: bool,
    pub(crate) device_login: Option<DeviceLogin>,
    meta_path: Option<PathBuf>,
    avatar_file: Option<PathBuf>,
    upload_task: Option<Task<()>>,
    startup_task: Option<Task<()>>,
    cancel_login: Arc<AtomicBool>,
}

fn dir_beside_settings() -> Option<PathBuf> {
    crate::settings::default_path().and_then(|p| p.parent().map(Path::to_path_buf))
}

fn meta_file_in(dir: &Path) -> PathBuf {
    dir.join("account_sync.json")
}

fn avatar_file_in(dir: &Path) -> PathBuf {
    dir.join("account_avatar.img")
}

fn load_meta(path: &Path) -> AccountMeta {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|text| serde_json::from_str::<AccountMeta>(&text).ok())
        .unwrap_or_else(AccountMeta::new_default)
}

fn save_meta(path: &Path, meta: &AccountMeta) {
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(json) = serde_json::to_vec_pretty(meta) {
        let tmp = path.with_extension("json.tmp");
        let _ = arke_core::fs::replace_file(path, &tmp, json);
    }
}

fn device_name() -> String {
    std::env::var("COMPUTERNAME")
        .or_else(|_| std::env::var("HOSTNAME"))
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "Windows-PC".to_owned())
}

#[derive(Clone, Copy)]
enum SyncMode {
    Auto,
    ForcePull,
    ForcePush,
}

struct SyncOutcome {
    status: SyncStatus,
    gist_id: Option<String>,
    base_hash: Option<String>,
    last_synced_at: Option<u64>,
    apply_remote: Option<Value>,
}

impl SyncOutcome {
    fn error(err: SyncError, gist_id: Option<String>, base_hash: Option<String>) -> Self {
        Self {
            status: SyncStatus::Error(err),
            gist_id,
            base_hash,
            last_synced_at: None,
            apply_remote: None,
        }
    }

    fn synced(gist_id: String, base_hash: String, apply_remote: Option<Value>) -> Self {
        Self {
            status: SyncStatus::Synced,
            gist_id: Some(gist_id),
            base_hash: Some(base_hash),
            last_synced_at: Some(unix_now()),
            apply_remote,
        }
    }
}

fn run_sync_worker(
    token: &str,
    known_gist_id: Option<&str>,
    base_hash: Option<&str>,
    local_settings: &Settings,
    mode: SyncMode,
) -> SyncOutcome {
    let known = known_gist_id.map(ToOwned::to_owned);
    let base = base_hash.map(ToOwned::to_owned);
    let extracted = match sync_scope::extract(local_settings) {
        Ok(val) => val,
        Err(err) => {
            return SyncOutcome::error(SyncError::BadResponse(err.to_string()), known, base);
        }
    };
    let local_hash = sync_scope::hash(&extracted);
    let device = device_name();

    let found = match find_sync_gist(token, known_gist_id) {
        Ok(found) => found,
        Err(err) => return SyncOutcome::error(err, known, base),
    };

    let Some(remote) = found else {
        if matches!(mode, SyncMode::ForcePull) {
            return SyncOutcome::error(SyncError::NotFound, None, base);
        }
        let env = build_envelope(extracted, local_hash.clone(), device);
        return match create_sync_gist(token, &env) {
            Ok(new_id) => SyncOutcome::synced(new_id, local_hash, None),
            Err(err) => SyncOutcome::error(err, None, base),
        };
    };

    let remote_id = remote.id;
    let remote_env: SyncEnvelope = remote.envelope;
    let remote_hash = if remote_env.hash.is_empty() {
        sync_scope::hash(&remote_env.settings)
    } else {
        remote_env.hash.clone()
    };

    let decision = match mode {
        SyncMode::ForcePull => SyncDecision::PullRemote,
        SyncMode::ForcePush => SyncDecision::PushLocal,
        SyncMode::Auto => decide_sync(&local_hash, base_hash, &remote_hash),
    };

    match decision {
        SyncDecision::NoOp => SyncOutcome::synced(remote_id, local_hash, None),
        SyncDecision::PullRemote => {
            SyncOutcome::synced(remote_id, remote_hash, Some(remote_env.settings))
        }
        SyncDecision::PushLocal => {
            let env = build_envelope(extracted, local_hash.clone(), device);
            match update_sync_gist(token, &remote_id, &env) {
                Ok(()) => SyncOutcome::synced(remote_id, local_hash, None),
                Err(err) => SyncOutcome::error(err, Some(remote_id), base),
            }
        }
        SyncDecision::Conflict => SyncOutcome {
            status: SyncStatus::Conflict(SyncConflict {
                gist_id: remote_id.clone(),
                device: remote_env.device,
                hash: remote_hash,
                settings: remote_env.settings,
            }),
            gist_id: Some(remote_id),
            base_hash: base,
            last_synced_at: None,
            apply_remote: None,
        },
    }
}

impl AccountStore {
    /// Initializes the global account store; reads metadata and Credential Manager off the UI thread.
    pub(crate) fn init(cx: &mut App) -> Entity<Self> {
        let dir = if cfg!(test) {
            None
        } else {
            dir_beside_settings()
        };
        let meta_path = dir.as_deref().map(meta_file_in);
        let avatar_file = dir.as_deref().map(avatar_file_in);

        let store = cx.new(|_| Self {
            meta: AccountMeta::new_default(),
            status: SyncStatus::Unlinked,
            connected: false,
            avatar_path: None,
            avatar_rev: 0,
            panel_open: false,
            loaded: false,
            busy: false,
            device_login: None,
            meta_path: meta_path.clone(),
            avatar_file: avatar_file.clone(),
            upload_task: None,
            startup_task: None,
            cancel_login: Arc::new(AtomicBool::new(false)),
        });
        cx.set_global(GlobalAccount(store.clone()));

        if let Some(meta_path) = meta_path {
            let (tx, rx) = flume::bounded::<(AccountMeta, bool, bool)>(1);
            let avatar_check = avatar_file.clone();
            let _ = std::thread::Builder::new()
                .name("account-load".into())
                .spawn(move || {
                    let meta = load_meta(&meta_path);
                    let has_token = load_token().is_some();
                    let has_avatar = avatar_check.as_ref().is_some_and(|p| p.is_file());
                    let _ = tx.send((meta, has_token, has_avatar));
                });
            let weak = store.downgrade();
            cx.spawn(async move |cx| {
                if let Ok((meta, has_token, has_avatar)) = rx.recv_async().await {
                    let _ = weak.update(cx, |this, cx| {
                        this.meta = meta;
                        this.connected = has_token;
                        this.loaded = true;
                        this.avatar_path = has_avatar.then(|| this.avatar_file.clone()).flatten();
                        this.status = if has_token {
                            SyncStatus::Synced
                        } else {
                            SyncStatus::Unlinked
                        };
                        cx.notify();
                        if has_token && this.meta.auto_sync {
                            this.schedule_startup_sync(cx);
                        }
                    });
                }
            })
            .detach();
        }
        store
    }

    pub(crate) fn try_global(cx: &App) -> Option<Entity<Self>> {
        cx.try_global::<GlobalAccount>().map(|g| g.0.clone())
    }

    pub(crate) fn toggle_panel(&mut self, cx: &mut Context<Self>) {
        self.panel_open = !self.panel_open;
        cx.notify();
    }

    pub(crate) fn close_panel(&mut self, cx: &mut Context<Self>) {
        if self.panel_open {
            self.panel_open = false;
            cx.notify();
        }
    }

    fn persist_meta(&self) {
        let Some(path) = self.meta_path.clone() else {
            return;
        };
        let meta = self.meta.clone();
        let _ = std::thread::Builder::new()
            .name("account-meta-save".into())
            .spawn(move || save_meta(&path, &meta));
    }

    pub(crate) fn set_nickname(&mut self, nickname: String, cx: &mut Context<Self>) {
        let trimmed = nickname.trim().to_owned();
        if self.meta.custom_nickname != trimmed {
            self.meta.custom_nickname = trimmed;
            self.persist_meta();
            cx.notify();
        }
    }

    pub(crate) fn set_auto_sync(&mut self, on: bool, cx: &mut Context<Self>) {
        if self.meta.auto_sync != on {
            self.meta.auto_sync = on;
            self.persist_meta();
            cx.notify();
        }
    }

    /// Called by `SettingsStore::schedule_save` when local settings change.
    pub(crate) fn note_settings_changed(cx: &mut App) {
        let Some(entity) = Self::try_global(cx) else {
            return;
        };
        entity.update(cx, |this, cx| {
            if !this.connected || !this.meta.auto_sync {
                return;
            }
            this.schedule_upload(cx);
        });
    }

    /// Called by `SettingsStore::merge_loaded` once startup settings are read.
    pub(crate) fn note_settings_loaded(cx: &mut App) {
        let Some(entity) = Self::try_global(cx) else {
            return;
        };
        entity.update(cx, |this, cx| {
            if this.loaded && this.connected && this.meta.auto_sync {
                this.schedule_startup_sync(cx);
            }
        });
    }

    fn schedule_startup_sync(&mut self, cx: &mut Context<Self>) {
        let task = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(STARTUP_SYNC_DELAY).await;
            let _ = this.update(cx, |store, cx| {
                if store.connected && !store.busy {
                    store.start_sync(SyncMode::Auto, true, cx);
                }
            });
        });
        self.startup_task = Some(task);
    }

    fn schedule_upload(&mut self, cx: &mut Context<Self>) {
        let task = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(UPLOAD_DEBOUNCE).await;
            let _ = this.update(cx, |store, cx| {
                if store.connected && store.meta.auto_sync && !store.busy {
                    store.start_sync(SyncMode::Auto, false, cx);
                }
            });
        });
        self.upload_task = Some(task);
    }

    /// Starts GitHub OAuth Device Flow: opens the browser, copies the code, and polls until signed in.
    #[expect(
        clippy::too_many_lines,
        reason = "coordinates device code request, clipboard/browser launch, and token polling"
    )]
    pub(crate) fn start_device_login(&mut self, cx: &mut Context<Self>) {
        if self.busy || self.device_login.is_some() {
            return;
        }
        self.busy = true;
        self.status = SyncStatus::Syncing;
        self.cancel_login = Arc::new(AtomicBool::new(false));
        let cancel = Arc::clone(&self.cancel_login);
        cx.notify();

        let (tx, rx) = flume::bounded(1);
        let _ = std::thread::Builder::new()
            .name("account-device-code".into())
            .spawn(move || {
                let _ = tx.send(request_device_code());
            });

        cx.spawn(async move |this, cx| {
            let Ok(result) = rx.recv_async().await else {
                return;
            };
            let code = match result {
                Ok(code) => code,
                Err(err) => {
                    let _ = this.update(cx, |store, cx| {
                        store.busy = false;
                        store.status = SyncStatus::Error(err);
                        cx.notify();
                    });
                    return;
                }
            };
            let user_code = code.user_code.clone();
            let uri = code.verification_uri.clone();
            let _ = this.update(cx, |store, cx| {
                if cancel.load(Ordering::Relaxed) {
                    store.busy = false;
                    store.status = SyncStatus::Unlinked;
                    cx.notify();
                    return;
                }
                cx.write_to_clipboard(ClipboardItem::new_string(user_code.clone()));
                crate::workspace::update_page::open_url(&uri, cx);
                store.device_login = Some(DeviceLogin {
                    user_code,
                    verification_uri: uri,
                });
                cx.notify();
            });
            if cancel.load(Ordering::Relaxed) {
                return;
            }

            let (ptx, prx) = flume::bounded(1);
            let cancel_poll = Arc::clone(&cancel);
            let _ = std::thread::Builder::new()
                .name("account-device-poll".into())
                .spawn(move || {
                    let deadline = Instant::now() + Duration::from_secs(code.expires_in.max(60));
                    let mut interval = code.interval.max(1);
                    while Instant::now() < deadline && !cancel_poll.load(Ordering::Relaxed) {
                        std::thread::sleep(Duration::from_secs(interval));
                        if cancel_poll.load(Ordering::Relaxed) {
                            let _ = ptx.send(None);
                            return;
                        }
                        match poll_device_token(&code.code) {
                            PollResult::Pending => {}
                            PollResult::SlowDown(next) => interval = next.max(interval + 1),
                            PollResult::Authorized(token) => {
                                let _ = ptx.send(Some(Ok(token)));
                                return;
                            }
                            PollResult::Denied => {
                                let _ = ptx.send(Some(Err(SyncError::Unauthorized)));
                                return;
                            }
                            PollResult::Expired => {
                                let _ = ptx.send(Some(Err(SyncError::BadResponse(
                                    "device code expired".to_owned(),
                                ))));
                                return;
                            }
                            PollResult::Error(err) => {
                                let _ = ptx.send(Some(Err(err)));
                                return;
                            }
                        }
                    }
                    let _ = ptx.send(None);
                });

            let Ok(poll_outcome) = prx.recv_async().await else {
                return;
            };
            let _ = this.update(cx, |store, cx| {
                store.device_login = None;
                store.busy = false;
                match poll_outcome {
                    Some(Ok(token)) => store.connect(token, cx),
                    Some(Err(err)) => {
                        store.status = SyncStatus::Error(err);
                        cx.notify();
                    }
                    None => {
                        store.status = SyncStatus::Unlinked;
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    /// Cancels an active GitHub OAuth Device Flow attempt.
    pub(crate) fn cancel_device_login(&mut self, cx: &mut Context<Self>) {
        self.cancel_login.store(true, Ordering::Relaxed);
        self.device_login = None;
        self.busy = false;
        self.status = SyncStatus::Unlinked;
        cx.notify();
    }

    /// Connects a GitHub PAT, fetches profile + avatar, saves token in Credential Manager, and syncs.
    pub(crate) fn connect(&mut self, raw_token: String, cx: &mut Context<Self>) {
        let token = raw_token.trim().to_owned();
        if token.is_empty() || self.busy {
            return;
        }
        self.busy = true;
        self.status = SyncStatus::Syncing;
        cx.notify();

        let avatar_dest = self.avatar_file.clone();
        let known_gist_id = self.meta.gist_id.clone();
        let base_hash = self.meta.base_hash.clone();
        let local_settings = SettingsStore::global(cx).read(cx).settings.clone();

        let (tx, rx) = flume::bounded(1);
        let _ = std::thread::Builder::new()
            .name("account-connect".into())
            .spawn(move || {
                let profile = match fetch_user(&token) {
                    Ok(p) => p,
                    Err(err) => {
                        let _ = tx.send(Err(err));
                        return;
                    }
                };
                save_token(&token);
                let mut avatar_ok = false;
                if let (Some(url), Some(dest)) = (&profile.avatar_url, &avatar_dest) {
                    avatar_ok = download_avatar(url, dest).is_ok();
                }
                let outcome = run_sync_worker(
                    &token,
                    known_gist_id.as_deref(),
                    base_hash.as_deref(),
                    &local_settings,
                    SyncMode::Auto,
                );
                let _ = tx.send(Ok((profile, avatar_ok, outcome)));
            });

        cx.spawn(async move |this, cx| {
            let Ok(result) = rx.recv_async().await else {
                return;
            };
            let _ = this.update(cx, |store, cx| {
                store.busy = false;
                match result {
                    Ok((profile, avatar_ok, outcome)) => {
                        store.connected = true;
                        store.meta.github_login = profile.login;
                        store.meta.github_name = profile.name;
                        store.meta.avatar_url = profile.avatar_url;
                        if avatar_ok {
                            store.avatar_path = store.avatar_file.clone();
                            store.avatar_rev = store.avatar_rev.wrapping_add(1);
                        }
                        store.finish_sync_outcome(outcome, cx);
                    }
                    Err(err) => {
                        store.status = SyncStatus::Error(err);
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    /// Removes the stored token from Credential Manager and resets sync state.
    pub(crate) fn disconnect(&mut self, cx: &mut Context<Self>) {
        self.cancel_login.store(true, Ordering::Relaxed);
        self.device_login = None;
        self.upload_task = None;
        self.startup_task = None;
        self.connected = false;
        self.busy = false;
        self.status = SyncStatus::Unlinked;
        self.meta.github_login.clear();
        self.meta.github_name = None;
        self.meta.avatar_url = None;
        self.meta.base_hash = None;
        self.meta.gist_id = None;
        self.meta.last_synced_at = None;
        self.avatar_path = None;
        self.avatar_rev = self.avatar_rev.wrapping_add(1);
        let avatar_file = self.avatar_file.clone();
        let meta_path = self.meta_path.clone();
        let meta = self.meta.clone();
        let _ = std::thread::Builder::new()
            .name("account-disconnect".into())
            .spawn(move || {
                delete_token();
                if let Some(p) = avatar_file {
                    let _ = std::fs::remove_file(p);
                }
                if let Some(p) = meta_path {
                    save_meta(&p, &meta);
                }
            });
        cx.notify();
    }

    pub(crate) fn sync_now(&mut self, cx: &mut Context<Self>) {
        if self.connected && !self.busy {
            self.start_sync(SyncMode::Auto, true, cx);
        }
    }

    pub(crate) fn pull_force(&mut self, cx: &mut Context<Self>) {
        if self.connected && !self.busy {
            self.start_sync(SyncMode::ForcePull, false, cx);
        }
    }

    pub(crate) fn push_force(&mut self, cx: &mut Context<Self>) {
        if self.connected && !self.busy {
            self.start_sync(SyncMode::ForcePush, false, cx);
        }
    }

    /// Resolves a live conflict by applying the remote settings already fetched.
    pub(crate) fn resolve_use_remote(&mut self, cx: &mut Context<Self>) {
        let SyncStatus::Conflict(conflict) = self.status.clone() else {
            return;
        };
        let outcome = SyncOutcome::synced(conflict.gist_id, conflict.hash, Some(conflict.settings));
        self.finish_sync_outcome(outcome, cx);
    }

    /// Resolves a live conflict by overwriting the remote Gist with local settings.
    pub(crate) fn resolve_use_local(&mut self, cx: &mut Context<Self>) {
        self.push_force(cx);
    }

    fn start_sync(&mut self, mode: SyncMode, refresh_profile: bool, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.busy = true;
        self.status = SyncStatus::Syncing;
        cx.notify();

        let known_gist_id = self.meta.gist_id.clone();
        let base_hash = self.meta.base_hash.clone();
        let avatar_dest = self.avatar_file.clone();
        let local_settings = SettingsStore::global(cx).read(cx).settings.clone();

        let (tx, rx) = flume::bounded(1);
        let _ = std::thread::Builder::new()
            .name("account-sync".into())
            .spawn(move || {
                let Some(token) = load_token() else {
                    let _ = tx.send((None, false, None));
                    return;
                };
                let mut refreshed_profile = None;
                let mut avatar_ok = false;
                if refresh_profile && let Ok(profile) = fetch_user(&token) {
                    if let (Some(url), Some(dest)) = (&profile.avatar_url, &avatar_dest) {
                        avatar_ok = download_avatar(url, dest).is_ok();
                    }
                    refreshed_profile = Some(profile);
                }
                let outcome = run_sync_worker(
                    &token,
                    known_gist_id.as_deref(),
                    base_hash.as_deref(),
                    &local_settings,
                    mode,
                );
                let _ = tx.send((refreshed_profile, avatar_ok, Some(outcome)));
            });

        cx.spawn(async move |this, cx| {
            let Ok((profile, avatar_ok, outcome)) = rx.recv_async().await else {
                return;
            };
            let _ = this.update(cx, |store, cx| {
                store.busy = false;
                if let Some(profile) = profile {
                    store.meta.github_login = profile.login;
                    store.meta.github_name = profile.name;
                    store.meta.avatar_url = profile.avatar_url;
                    if avatar_ok {
                        store.avatar_path = store.avatar_file.clone();
                        store.avatar_rev = store.avatar_rev.wrapping_add(1);
                    }
                }
                if let Some(outcome) = outcome {
                    store.finish_sync_outcome(outcome, cx);
                } else {
                    store.connected = false;
                    store.status = SyncStatus::Unlinked;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn finish_sync_outcome(&mut self, outcome: SyncOutcome, cx: &mut Context<Self>) {
        if let Some(gist_id) = outcome.gist_id {
            self.meta.gist_id = Some(gist_id);
        }
        if let Some(base_hash) = outcome.base_hash {
            self.meta.base_hash = Some(base_hash);
        }
        if let Some(at) = outcome.last_synced_at {
            self.meta.last_synced_at = Some(at);
        }
        self.status = outcome.status;
        if let Some(remote_settings) = outcome.apply_remote {
            let settings_entity = SettingsStore::global(cx);
            let local = settings_entity.read(cx).settings.clone();
            match sync_scope::apply(&local, &remote_settings) {
                Ok(merged) => {
                    settings_entity.update(cx, |store, cx| {
                        store.apply_synced(merged, cx);
                    });
                }
                Err(err) => {
                    self.status = SyncStatus::Error(SyncError::BadResponse(err.to_string()));
                }
            }
        }
        self.persist_meta();
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::ThemeMode;

    #[gpui::test]
    fn applying_remote_settings_does_not_reenter_account_store(cx: &mut gpui::TestAppContext) {
        let dir =
            std::env::temp_dir().join(format!("arke-account-sync-test-{}", std::process::id()));
        let path = dir.join("settings.json");
        let (settings, account) = cx.update(|cx| {
            let settings = SettingsStore::init(Some(path), cx);
            settings.update(cx, SettingsStore::mark_loaded);
            let account = AccountStore::init(cx);
            (settings, account)
        });
        let remote = serde_json::json!({ "theme": "light" });
        account.update(cx, |store, cx| {
            store.finish_sync_outcome(
                SyncOutcome::synced("gist-1".to_owned(), "hash-1".to_owned(), Some(remote)),
                cx,
            );
        });
        let theme = cx.update(|cx| settings.read(cx).settings.theme);
        assert_eq!(theme, ThemeMode::Light);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
