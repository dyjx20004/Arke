//! Settings scope synced via GitHub private Gist: strictly the preferences shown on the Settings
//! pages, excluding per-machine paths, window state, recent items, and runtime caches.

use std::collections::BTreeMap;

use serde_json::{Map, Value};
use sha2::{Digest, Sha256};

use crate::settings::{BACKDROP_ACRYLIC, BACKDROP_KEY, Settings};

/// Exact top-level keys of `settings.json` that belong to the Settings pages and sync across PCs.
pub(crate) const SYNC_KEYS: &[&str] = &[
    // General
    "language",
    "start_location",
    "keep_running",
    "tray_icon",
    "autostart",
    "start_menu",
    "whats_new_auto",
    // Appearance
    "theme",
    "dark_shade",
    "accent",
    "tint",
    "material",
    BACKDROP_KEY,
    "font",
    "background_opacity",
    "ui_scale",
    "density",
    "sidebar_width",
    "sidebar_split",
    "sidebar_collapsed",
    "sidebar_peek",
    // Browsing
    "show_hidden",
    "show_extensions",
    "hide_dotfiles",
    "show_protected",
    "show_thumbnails",
    "network_thumbnails",
    "sort_by",
    "sort_descending",
    "folders",
    "default_view",
    "default_icon_size",
    "remember_folder_views",
    "nav_scope",
    "swipe_nav",
    "double_click_up",
    "folder_sizes",
    "single_click",
    "point_to_select",
    "show_checkboxes",
    "status_chip",
    "group_rows",
    "group_by",
    "group_folders_own",
    "details_tree",
    "full_dates",
    "show_modified",
    "show_created",
    "show_type",
    "show_size",
    "show_extension",
    "show_attributes",
    "show_link_target",
    "show_dimensions",
    "show_length",
    "column_order",
    "column_widths",
    "column_view_widths",
    "decimal_sizes",
    "kb_sizes",
    "preview_pane",
    "preview_width",
    "preview_room",
    "preview_split",
    "preview_info_hidden",
    "look_width",
    "look_height",
    // Tabs & windows
    "tab_layout",
    "tab_strip_place",
    "one_tab_per_folder",
    "double_click_closes_tab",
    "new_tab",
    "last_tab",
    "single_window",
    // Sidebar & Home
    "recycle_pinned",
    "sidebar_follow",
    "collapsed_sections",
    "hidden_sections",
    "sidebar_order",
    "pane_bar_order",
    "pane_bar_hidden",
    "nav_hidden",
    "nav_sidebar_top",
    "nav_pane_bar",
    "home_recent_files",
    "home_hidden",
    "remember_folders",
    "remember_commands",
    // File operations
    "drag_default",
    "fast_recycle",
    "fast_copy",
    "confirm_recycle",
    "warn_extension_change",
    "queue_same_drive",
    "verify_copies",
    "external_copy",
    // Search (behavior switches and default rule overrides; excludes local paths/drives)
    "search_default",
    "global_search",
    "search_skip_build_dirs",
    "search_history",
    "search_network_auto",
    "search_defaults_added_back",
    // Context menu (excludes per-machine owner/type caches)
    "menu_hidden",
    "menu_order",
    "menu_layout",
    "menu_pinned",
    "expand_more_options",
    "copy_path_style",
    // Keyboard shortcuts
    "shortcuts",
    // Integration
    "open_folders_in_arke",
    "win_e_opens_arke",
    "external_preview",
    "external_preview_switch",
    // About & updates
    "update_channel_choice",
    "update_auto",
    "update_route",
];

/// Recursively sorts JSON object keys so equivalent values always serialize identically.
fn canonicalize(value: Value) -> Value {
    match value {
        Value::Object(map) => {
            let sorted: BTreeMap<String, Value> =
                map.into_iter().map(|(k, v)| (k, canonicalize(v))).collect();
            let mut out = Map::new();
            for (k, v) in sorted {
                out.insert(k, v);
            }
            Value::Object(out)
        }
        Value::Array(items) => Value::Array(items.into_iter().map(canonicalize).collect()),
        other => other,
    }
}

/// Extracts only the synced Settings-page fields in canonical key order.
pub(crate) fn extract(settings: &Settings) -> Result<Value, serde_json::Error> {
    let mut full = serde_json::to_value(settings)?;
    crate::settings::downgrade_material(&mut full);
    let Some(obj) = full.as_object() else {
        return Ok(Value::Object(Map::new()));
    };
    let mut picked = Map::new();
    for key in SYNC_KEYS {
        if let Some(val) = obj.get(*key) {
            picked.insert((*key).to_owned(), val.clone());
        }
    }
    Ok(canonicalize(Value::Object(picked)))
}

/// Applies synced Settings-page fields onto `local`, preserving all local-only fields and unknown keys.
pub(crate) fn apply(local: &Settings, remote: &Value) -> Result<Settings, serde_json::Error> {
    let Some(remote_obj) = remote.as_object() else {
        return Ok(local.clone());
    };
    let mut merged = serde_json::to_value(local)?;
    if let Some(local_obj) = merged.as_object_mut() {
        // Clear stale backdrop before applying synced material so Acrylic can be turned off.
        if remote_obj.contains_key("material") && !remote_obj.contains_key(BACKDROP_KEY) {
            local_obj.remove(BACKDROP_KEY);
        }
        for key in SYNC_KEYS {
            if let Some(val) = remote_obj.get(*key) {
                local_obj.insert((*key).to_owned(), val.clone());
            }
        }
        if local_obj.get(BACKDROP_KEY).and_then(Value::as_str) == Some(BACKDROP_ACRYLIC) {
            local_obj.insert("material".to_owned(), Value::String("acrylic".to_owned()));
            local_obj.remove(BACKDROP_KEY);
        }
    }
    let mut out: Settings = serde_json::from_value(merged)?;
    // Preserve local-only runtime fields and version explicitly.
    out.version = local.version;
    out.other.clone_from(&local.other);
    Ok(out)
}

/// Computes a deterministic SHA-256 hex digest of a canonicalized JSON value.
pub(crate) fn hash(value: &Value) -> String {
    let canonical = canonicalize(value.clone());
    let bytes = serde_json::to_vec(&canonical).unwrap_or_default();
    let digest = Sha256::digest(&bytes);
    let mut out = String::with_capacity(digest.len() * 2);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(out, "{byte:02x}");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::{Material, ThemeMode};

    #[test]
    fn sync_keys_exist_on_settings() {
        let mut raw = serde_json::to_value(Settings::default()).unwrap();
        crate::settings::downgrade_material(&mut raw);
        let obj = raw.as_object().unwrap();
        for key in SYNC_KEYS {
            if *key == BACKDROP_KEY {
                continue;
            }
            assert!(obj.contains_key(*key), "unknown sync key: {key}");
        }
    }

    #[test]
    fn extract_excludes_machine_local_fields() {
        let mut s = Settings::default();
        s.recent.push(std::path::PathBuf::from(r"D:\secret"));
        s.pinned.push(std::path::PathBuf::from(r"D:\work"));
        s.search_excluded.push(std::path::PathBuf::from(r"E:\tmp"));
        s.background_image = Some(std::path::PathBuf::from(r"C:\bg.png"));
        s.window = None;
        s.redirection_guard_by_policy = true;
        s.taskbar_pins_id = Some("id".into());
        let extracted = extract(&s).unwrap();
        let obj = extracted.as_object().unwrap();
        for excluded in [
            "recent",
            "pinned",
            "favorites",
            "favorite_files",
            "search_excluded",
            "search_skipped_drives",
            "search_network",
            "net_places",
            "remote_places",
            "background_image",
            "session",
            "session_windows",
            "window",
            "properties_window",
            "redirection_guard_by_policy",
            "taskbar_pins_id",
            "version",
            "other",
            "mft_list",
            "update_checked",
        ] {
            assert!(!obj.contains_key(excluded), "leaked local key: {excluded}");
        }
    }

    #[test]
    fn apply_updates_synced_and_preserves_local_fields() {
        let mut local = Settings::default();
        local.pinned.push(std::path::PathBuf::from(r"D:\work"));
        local.recent.push(std::path::PathBuf::from(r"D:\recent"));
        local.theme = ThemeMode::Dark;
        local.material = Material::Acrylic;

        let remote_source = Settings {
            theme: ThemeMode::Light,
            material: Material::Mica,
            font: "Segoe UI".into(),
            ..Settings::default()
        };
        let payload = extract(&remote_source).unwrap();

        let merged = apply(&local, &payload).unwrap();
        assert_eq!(merged.theme, ThemeMode::Light);
        assert_eq!(merged.material, Material::Mica);
        assert_eq!(merged.font, "Segoe UI");
        assert_eq!(merged.pinned, local.pinned);
        assert_eq!(merged.recent, local.recent);
    }

    #[test]
    fn acrylic_round_trips_through_sync() {
        let src = Settings {
            material: Material::Acrylic,
            ..Settings::default()
        };
        let payload = extract(&src).unwrap();
        assert_eq!(payload["backdrop"], "acrylic");
        let applied = apply(&Settings::default(), &payload).unwrap();
        assert_eq!(applied.material, Material::Acrylic);
    }

    #[test]
    fn hash_is_order_independent() {
        let a: Value = serde_json::json!({ "b": 1, "a": { "y": 2, "x": 3 } });
        let b: Value = serde_json::json!({ "a": { "x": 3, "y": 2 }, "b": 1 });
        assert_eq!(hash(&a), hash(&b));
    }
}
