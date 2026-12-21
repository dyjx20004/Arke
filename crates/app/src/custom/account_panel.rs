//! Sidebar avatar button and floating account center panel (GitHub private Gist sync).

use std::path::PathBuf;

use gpui::{
    AnyElement, App, ClickEvent, Context, Entity, FocusHandle, Focusable, MouseButton,
    MouseDownEvent, Subscription, Window, div, img, prelude::*, svg,
};
use rust_i18n::t;

use crate::a11y::A11yExt as _;
use crate::assets::Icon;
use crate::components::{Button, ButtonSize, ButtonVariant, Switch};
use crate::custom::account::{AccountStore, SyncStatus};
use crate::custom::gist_sync::SyncError;
use crate::text_input::{InputEvent, TextInput};
use crate::theme::{self, UiFont as _};

/// Status indicator dot color for the current sync state.
fn status_dot_color(status: &SyncStatus) -> Option<gpui::Rgba> {
    match status {
        SyncStatus::Unlinked => None,
        SyncStatus::Syncing => Some(theme::signal()),
        SyncStatus::Synced => Some(theme::vcs_normal()),
        SyncStatus::Conflict(_) => Some(theme::vcs_conflict()),
        SyncStatus::Error(_) => Some(theme::danger()),
    }
}

fn format_error(err: &SyncError) -> String {
    match err {
        SyncError::Unauthorized => t!("account.err_unauthorized").into_owned(),
        SyncError::Forbidden => t!("account.err_forbidden").into_owned(),
        SyncError::NotFound => t!("account.err_not_found").into_owned(),
        SyncError::Network(detail) => t!("account.err_network", detail = detail).into_owned(),
        SyncError::BadResponse(detail) => t!("account.err_response", detail = detail).into_owned(),
    }
}

fn format_timestamp(unix: Option<u64>) -> String {
    let Some(secs) = unix.filter(|s| *s > 0) else {
        return t!("account.last_synced_never").into_owned();
    };
    let now = crate::custom::gist_sync::unix_now();
    let diff = now.saturating_sub(secs);
    let label = if diff < 60 {
        format!("{diff}s")
    } else if diff < 3600 {
        format!("{}m", diff / 60)
    } else if diff < 86_400 {
        format!("{}h", diff / 3600)
    } else {
        format!("{}d", diff / 86_400)
    };
    t!("account.last_synced_at", time = label).into_owned()
}

fn avatar_circle(
    path: Option<&PathBuf>,
    size: gpui::Pixels,
    icon_size: gpui::Pixels,
) -> AnyElement {
    let frame = div()
        .flex_none()
        .size(size)
        .rounded(theme::R_FULL)
        .overflow_hidden()
        .bg(theme::wash_strong())
        .border_1()
        .border_color(theme::line())
        .flex()
        .items_center()
        .justify_center();
    if let Some(path) = path {
        frame
            .child(
                img(path.clone())
                    .size(size)
                    .rounded(theme::R_FULL)
                    .object_fit(gpui::ObjectFit::Cover),
            )
            .into_any_element()
    } else {
        frame
            .child(
                svg()
                    .path(Icon::KfUser.path())
                    .size(icon_size)
                    .text_color(theme::text_muted()),
            )
            .into_any_element()
    }
}

/// Full-sidebar avatar entry placed right above the Settings button.
pub(crate) fn sidebar_account_entry(cx: &App) -> AnyElement {
    let Some(store) = AccountStore::try_global(cx) else {
        return div().into_any_element();
    };
    let read = store.read(cx);
    let open = read.panel_open;
    let connected = read.connected;
    let label = if connected {
        read.meta
            .display_name()
            .map_or_else(|| t!("account.title").into_owned(), ToOwned::to_owned)
    } else {
        t!("account.not_signed_in").into_owned()
    };
    let dot = status_dot_color(&read.status);
    let avatar = avatar_circle(
        read.avatar_path.as_ref(),
        theme::scaled_px(20.),
        theme::icon_sm(),
    );
    let handle = store.clone();

    div()
        .id("open-account")
        .debug_selector(|| "open-account".to_owned())
        .a11y(gpui::Role::Button, t!("account.title"))
        .relative()
        .flex_none()
        .h(theme::h_row_side())
        .ml(theme::s_12())
        .mr(theme::s_8())
        .mb(theme::s_2())
        .pl(theme::s_8())
        .pr(theme::s_8())
        .flex()
        .items_center()
        .gap(theme::s_8())
        .rounded(theme::r_8())
        .cursor_pointer()
        .when(open, |d| d.bg(theme::wash()).text_color(theme::text()))
        .when(!open, |d| {
            d.text_color(theme::text_muted())
                .hover(|s| s.bg(theme::wash()).text_color(theme::text()))
        })
        .child(avatar)
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(theme::fs_13())
                .child(label),
        )
        .children(dot.map(|color| {
            div()
                .flex_none()
                .size(theme::scaled_px(7.))
                .rounded(theme::R_FULL)
                .bg(color)
        }))
        .on_click(move |_: &ClickEvent, _, cx| {
            handle.update(cx, AccountStore::toggle_panel);
        })
        .into_any_element()
}

/// Collapsed-rail avatar entry placed right above `rail_settings`.
pub(crate) fn rail_account_entry(cx: &App) -> AnyElement {
    let Some(store) = AccountStore::try_global(cx) else {
        return div().into_any_element();
    };
    let read = store.read(cx);
    let open = read.panel_open;
    let dot = status_dot_color(&read.status);
    let avatar = avatar_circle(
        read.avatar_path.as_ref(),
        theme::scaled_px(22.),
        theme::icon_sm(),
    );
    let handle = store.clone();

    div()
        .id("rail-account")
        .debug_selector(|| "rail-account".to_owned())
        .a11y(gpui::Role::Button, t!("account.title"))
        .relative()
        .flex_none()
        .size(theme::scaled_px(36.))
        .flex()
        .items_center()
        .justify_center()
        .rounded(theme::r_8())
        .cursor_pointer()
        .when(open, |d| d.bg(theme::wash_strong()))
        .when(!open, |d| d.hover(|s| s.bg(theme::wash())))
        .child(avatar)
        .children(dot.map(|color| {
            div()
                .absolute()
                .top(theme::s_4())
                .right(theme::s_4())
                .size(theme::scaled_px(7.))
                .rounded(theme::R_FULL)
                .bg(color)
                .border_1()
                .border_color(theme::overlay())
        }))
        .on_click(move |_: &ClickEvent, _, cx| {
            handle.update(cx, AccountStore::toggle_panel);
        })
        .into_any_element()
}

/// Floating account center panel view owned lazily by `Workspace`.
pub(crate) struct AccountPanel {
    token_input: Entity<TextInput>,
    nickname_input: Entity<TextInput>,
    manual_token: bool,
    focus: FocusHandle,
    _subs: Vec<Subscription>,
}

impl Focusable for AccountPanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl AccountPanel {
    pub(crate) fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        let initial_nick = AccountStore::try_global(cx)
            .map_or_default(|s| s.read(cx).meta.custom_nickname.clone());
        let token_input = cx.new(|cx| {
            let mut input =
                TextInput::new(t!("account.token_placeholder").to_string(), cx).key_stop();
            input.set_masked(true, cx);
            input
        });
        let nickname_input = cx.new(|cx| {
            let mut input =
                TextInput::new(t!("account.nickname_placeholder").to_string(), cx).key_stop();
            input.set_text(initial_nick, cx);
            input
        });
        let mut subs = Vec::new();
        if let Some(store) = AccountStore::try_global(cx) {
            subs.push(cx.observe(&store, |this, store, cx| {
                let nick = store.read(cx).meta.custom_nickname.clone();
                if this.nickname_input.read(cx).text().trim() != nick.trim() && !nick.is_empty() {
                    this.nickname_input.update(cx, |i, cx| i.set_text(nick, cx));
                }
                cx.notify();
            }));
        }
        subs.push(cx.subscribe_in(&token_input, window, Self::on_token_event));
        subs.push(cx.subscribe_in(&nickname_input, window, Self::on_nickname_event));
        Self {
            token_input,
            nickname_input,
            manual_token: false,
            focus,
            _subs: subs,
        }
    }

    fn on_token_event(
        &mut self,
        _: &Entity<TextInput>,
        event: &InputEvent,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            InputEvent::Confirm => self.submit_connect(cx),
            InputEvent::Cancel => {
                if let Some(store) = AccountStore::try_global(cx) {
                    store.update(cx, AccountStore::close_panel);
                }
            }
            InputEvent::Changed => {}
        }
    }

    fn on_nickname_event(
        &mut self,
        _: &Entity<TextInput>,
        event: &InputEvent,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            InputEvent::Confirm => self.save_nickname(cx),
            InputEvent::Cancel => {
                if let Some(store) = AccountStore::try_global(cx) {
                    store.update(cx, AccountStore::close_panel);
                }
            }
            InputEvent::Changed => {}
        }
    }

    fn submit_connect(&mut self, cx: &mut Context<Self>) {
        let token = self.token_input.read(cx).committed_text();
        if token.trim().is_empty() {
            return;
        }
        if let Some(store) = AccountStore::try_global(cx) {
            store.update(cx, |s, cx| s.connect(token, cx));
        }
        self.token_input.update(cx, |i, cx| i.set_text("", cx));
    }

    fn save_nickname(&mut self, cx: &mut Context<Self>) {
        let nick = self.nickname_input.read(cx).committed_text();
        if let Some(store) = AccountStore::try_global(cx) {
            store.update(cx, |s, cx| s.set_nickname(nick, cx));
        }
    }

    #[expect(
        clippy::too_many_lines,
        reason = "lays out OAuth login button, error banner, and collapsible manual token input"
    )]
    fn render_unlinked(
        &self,
        busy: bool,
        status: &SyncStatus,
        device: Option<&crate::custom::account::DeviceLogin>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let error_text = match status {
            SyncStatus::Error(err) => Some(format_error(err)),
            _ => None,
        };
        if let Some(login) = device {
            let user_code = login.user_code.clone();
            let code_for_copy = user_code.clone();
            let uri_for_open = login.verification_uri.clone();
            return div()
                .flex()
                .flex_col()
                .gap(theme::s_12())
                .child(
                    div()
                        .text_size(theme::fs_12())
                        .text_color(theme::text_muted())
                        .child(t!("account.device_waiting").into_owned()),
                )
                .child(
                    div()
                        .py(theme::s_12())
                        .px(theme::s_16())
                        .rounded(theme::r_8())
                        .bg(theme::surface())
                        .border_1()
                        .border_color(theme::signal())
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_size(theme::fs_20())
                        .text_color(theme::text())
                        .child(user_code),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(theme::s_8())
                        .child(
                            Button::new("account-copy-code", t!("account.copy_code"))
                                .variant(ButtonVariant::Primary)
                                .size(ButtonSize::Small)
                                .on_click(move |_, _, cx| {
                                    cx.write_to_clipboard(gpui::ClipboardItem::new_string(
                                        code_for_copy.clone(),
                                    ));
                                }),
                        )
                        .child(
                            Button::new("account-open-verify", t!("account.open_browser"))
                                .size(ButtonSize::Small)
                                .on_click(move |_, _, cx| {
                                    crate::workspace::update_page::open_url(&uri_for_open, cx);
                                }),
                        )
                        .child(
                            Button::new("account-cancel-login", t!("account.cancel_login"))
                                .variant(ButtonVariant::Subtle)
                                .size(ButtonSize::Small)
                                .on_click(|_, _, cx| {
                                    if let Some(store) = AccountStore::try_global(cx) {
                                        store.update(cx, AccountStore::cancel_device_login);
                                    }
                                }),
                        ),
                )
                .child(
                    div()
                        .text_size(theme::fs_11())
                        .text_color(theme::text_subtle())
                        .child(t!("account.token_storage_note").into_owned()),
                )
                .into_any_element();
        }
        let manual = self.manual_token;
        let sign_in_label = if busy {
            t!("account.status_syncing")
        } else {
            t!("account.sign_in_github")
        };
        let toggle_label = if manual {
            t!("account.hide_manual_token")
        } else {
            t!("account.use_manual_token")
        };
        div()
            .flex()
            .flex_col()
            .gap(theme::s_12())
            .child(
                div()
                    .text_size(theme::fs_12())
                    .text_color(theme::text_muted())
                    .child(t!("account.oauth_hint").into_owned()),
            )
            .child(
                Button::new("account-oauth-login", sign_in_label)
                    .variant(ButtonVariant::Primary)
                    .size(ButtonSize::Regular)
                    .disabled(busy)
                    .on_click(|_, _, cx| {
                        if let Some(store) = AccountStore::try_global(cx) {
                            store.update(cx, AccountStore::start_device_login);
                        }
                    }),
            )
            .children(error_text.map(|msg| {
                div()
                    .p(theme::s_8())
                    .rounded(theme::r_8())
                    .bg(theme::danger_wash(false))
                    .border_1()
                    .border_color(theme::danger_line())
                    .text_size(theme::fs_12())
                    .text_color(theme::danger())
                    .child(msg)
            }))
            .child(
                div().flex().items_center().justify_between().child(
                    Button::new("account-toggle-manual", toggle_label)
                        .variant(ButtonVariant::Subtle)
                        .size(ButtonSize::Small)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.manual_token = !this.manual_token;
                            cx.notify();
                        })),
                ),
            )
            .when(manual, |d| {
                d.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(theme::s_6())
                        .child(
                            div()
                                .text_size(theme::fs_12())
                                .text_color(theme::text_muted())
                                .child(t!("account.token_label").into_owned()),
                        )
                        .child(
                            div()
                                .h(theme::h_ctl())
                                .px(theme::s_8())
                                .flex()
                                .items_center()
                                .rounded(theme::r_8())
                                .bg(theme::surface())
                                .border_1()
                                .border_color(theme::line())
                                .child(self.token_input.clone()),
                        )
                        .child(
                            Button::new("account-connect", t!("account.connect"))
                                .variant(ButtonVariant::Standard)
                                .size(ButtonSize::Small)
                                .disabled(busy)
                                .on_click(cx.listener(|this, _, _, cx| this.submit_connect(cx))),
                        ),
                )
            })
            .child(
                div()
                    .text_size(theme::fs_11())
                    .text_color(theme::text_subtle())
                    .child(t!("account.token_storage_note").into_owned()),
            )
            .into_any_element()
    }

    #[expect(
        clippy::too_many_lines,
        reason = "lays out profile, status, conflict card, nickname, switch, and actions"
    )]
    fn render_connected(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(store) = AccountStore::try_global(cx) else {
            return div().into_any_element();
        };
        let read = store.read(cx);
        let busy = read.busy;
        let auto_sync = read.meta.auto_sync;
        let login = read.meta.github_login.clone();
        let display_name = read
            .meta
            .display_name()
            .map_or_else(|| login.clone(), ToOwned::to_owned);
        let avatar_path = read.avatar_path.clone();
        let status = read.status.clone();
        let synced_text = format_timestamp(read.meta.last_synced_at);

        let (status_label, status_color) = match &status {
            SyncStatus::Unlinked => (
                t!("account.not_signed_in").into_owned(),
                theme::text_muted(),
            ),
            SyncStatus::Syncing => (t!("account.status_syncing").into_owned(), theme::signal()),
            SyncStatus::Synced => (
                t!("account.status_synced").into_owned(),
                theme::vcs_normal(),
            ),
            SyncStatus::Conflict(_) => (
                t!("account.status_conflict").into_owned(),
                theme::vcs_conflict(),
            ),
            SyncStatus::Error(_) => (t!("account.status_error").into_owned(), theme::danger()),
        };

        let conflict_card = if let SyncStatus::Conflict(conflict) = &status {
            let device = conflict.device.clone();
            let store_remote = store.clone();
            let store_local = store.clone();
            Some(
                div()
                    .p(theme::s_8())
                    .rounded(theme::r_8())
                    .bg(theme::wash())
                    .border_1()
                    .border_color(theme::vcs_conflict())
                    .flex()
                    .flex_col()
                    .gap(theme::s_8())
                    .child(
                        div()
                            .text_size(theme::fs_12())
                            .text_color(theme::text())
                            .child(t!("account.conflict_desc", device = device).into_owned()),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(theme::s_8())
                            .child(
                                Button::new("account-use-remote", t!("account.use_remote"))
                                    .variant(ButtonVariant::Primary)
                                    .size(ButtonSize::Small)
                                    .on_click(move |_, _, cx| {
                                        store_remote.update(cx, AccountStore::resolve_use_remote);
                                    }),
                            )
                            .child(
                                Button::new("account-use-local", t!("account.use_local"))
                                    .variant(ButtonVariant::Standard)
                                    .size(ButtonSize::Small)
                                    .on_click(move |_, _, cx| {
                                        store_local.update(cx, AccountStore::resolve_use_local);
                                    }),
                            ),
                    ),
            )
        } else {
            None
        };

        let error_card = if let SyncStatus::Error(err) = &status {
            Some(
                div()
                    .p(theme::s_8())
                    .rounded(theme::r_8())
                    .bg(theme::danger_wash(false))
                    .border_1()
                    .border_color(theme::danger_line())
                    .text_size(theme::fs_12())
                    .text_color(theme::danger())
                    .child(format_error(err)),
            )
        } else {
            None
        };

        let store_auto = store.clone();
        let store_sync = store.clone();
        let store_pull = store.clone();
        let store_push = store.clone();
        let store_out = store.clone();

        div()
            .flex()
            .flex_col()
            .gap(theme::s_12())
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(theme::s_12())
                    .child(avatar_circle(
                        avatar_path.as_ref(),
                        theme::scaled_px(40.),
                        theme::scaled_px(20.),
                    ))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(theme::s_2())
                            .child(
                                div()
                                    .truncate()
                                    .text_size(theme::fs_14())
                                    .text_color(theme::text())
                                    .child(display_name),
                            )
                            .child(
                                div()
                                    .truncate()
                                    .text_size(theme::fs_12())
                                    .text_color(theme::text_muted())
                                    .child(format!("@{login}")),
                            ),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(theme::s_8())
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(theme::s_6())
                            .child(
                                div()
                                    .size(theme::scaled_px(8.))
                                    .rounded(theme::R_FULL)
                                    .bg(status_color),
                            )
                            .child(
                                div()
                                    .text_size(theme::fs_12())
                                    .text_color(theme::text())
                                    .child(status_label),
                            ),
                    )
                    .child(
                        div()
                            .text_size(theme::fs_11())
                            .text_color(theme::text_subtle())
                            .child(synced_text),
                    ),
            )
            .children(conflict_card)
            .children(error_card)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(theme::s_6())
                    .child(
                        div()
                            .text_size(theme::fs_12())
                            .text_color(theme::text_muted())
                            .child(t!("account.nickname_label").into_owned()),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(theme::s_8())
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .h(theme::h_ctl_sm())
                                    .px(theme::s_8())
                                    .flex()
                                    .items_center()
                                    .rounded(theme::r_8())
                                    .bg(theme::surface())
                                    .border_1()
                                    .border_color(theme::line())
                                    .child(self.nickname_input.clone()),
                            )
                            .child(
                                Button::new("account-save-nick", t!("account.save"))
                                    .size(ButtonSize::Small)
                                    .on_click(cx.listener(|this, _, _, cx| this.save_nickname(cx))),
                            ),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(theme::s_8())
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(theme::fs_12())
                            .text_color(theme::text())
                            .child(t!("account.auto_sync").into_owned()),
                    )
                    .child(
                        Switch::new("account-auto-sync", auto_sync)
                            .label(t!("account.auto_sync"))
                            .on_toggle(move |on, _, cx| {
                                store_auto.update(cx, |s, cx| s.set_auto_sync(on, cx));
                            }),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(theme::s_8())
                    .child(
                        Button::new("account-sync-now", t!("account.sync_now"))
                            .variant(ButtonVariant::Primary)
                            .size(ButtonSize::Small)
                            .icon(Icon::Refresh)
                            .disabled(busy)
                            .on_click(move |_, _, cx| {
                                store_sync.update(cx, AccountStore::sync_now);
                            }),
                    )
                    .child(
                        Button::new("account-pull", t!("account.pull_cloud"))
                            .size(ButtonSize::Small)
                            .disabled(busy)
                            .on_click(move |_, _, cx| {
                                store_pull.update(cx, AccountStore::pull_force);
                            }),
                    )
                    .child(
                        Button::new("account-push", t!("account.push_local"))
                            .size(ButtonSize::Small)
                            .disabled(busy)
                            .on_click(move |_, _, cx| {
                                store_push.update(cx, AccountStore::push_force);
                            }),
                    ),
            )
            .child(
                div()
                    .pt(theme::s_8())
                    .border_t_1()
                    .border_color(theme::line())
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(theme::s_8())
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(theme::fs_11())
                            .text_color(theme::text_subtle())
                            .child(t!("account.scope_note").into_owned()),
                    )
                    .child(
                        Button::new("account-disconnect", t!("account.disconnect"))
                            .variant(ButtonVariant::DangerOutline)
                            .size(ButtonSize::Small)
                            .on_click(move |_, _, cx| {
                                store_out.update(cx, AccountStore::disconnect);
                            }),
                    ),
            )
            .into_any_element()
    }
}

impl Render for AccountPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(store) = AccountStore::try_global(cx) else {
            return div().into_any_element();
        };
        let (connected, busy, status, device_login) = {
            let read = store.read(cx);
            (
                read.connected,
                read.busy,
                read.status.clone(),
                read.device_login.clone(),
            )
        };
        let close_store = store;

        div()
            .id("account-panel")
            .track_focus(&self.focus)
            .occlude()
            .w(theme::scaled_px(328.))
            .p(theme::s_16())
            .rounded(theme::r_12())
            .bg(theme::overlay())
            .border_1()
            .border_color(theme::line())
            .shadow(theme::elev_float())
            .ui_font()
            .flex()
            .flex_col()
            .gap(theme::s_12())
            .on_mouse_down(MouseButton::Left, |_, _, cx| {
                cx.stop_propagation();
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(theme::fs_15())
                            .text_color(theme::text())
                            .child(t!("account.title").into_owned()),
                    )
                    .child(
                        Button::new("account-close", "×")
                            .variant(ButtonVariant::Subtle)
                            .size(ButtonSize::Small)
                            .on_click(move |_, _, cx| {
                                close_store.update(cx, AccountStore::close_panel);
                            }),
                    ),
            )
            .child(if connected {
                self.render_connected(cx)
            } else {
                self.render_unlinked(busy, &status, device_login.as_ref(), cx)
            })
            .into_any_element()
    }
}

/// Overlay rendered at the root of `Workspace` when the account panel is open.
pub(crate) fn render_overlay(panel: Option<&Entity<AccountPanel>>, cx: &App) -> Option<AnyElement> {
    let store = AccountStore::try_global(cx)?;
    if !store.read(cx).panel_open {
        return None;
    }
    let panel = panel?;
    let left_offset = theme::sidebar_width() + theme::s_8();
    Some(
        div()
            .id("account-veil")
            .absolute()
            .inset_0()
            .occlude()
            .on_mouse_down(MouseButton::Left, move |_: &MouseDownEvent, _, cx| {
                store.update(cx, AccountStore::close_panel);
            })
            .child(
                div()
                    .absolute()
                    .left(left_offset)
                    .bottom(theme::s_12())
                    .child(panel.clone()),
            )
            .into_any_element(),
    )
}
