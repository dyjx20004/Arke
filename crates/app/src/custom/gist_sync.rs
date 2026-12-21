//! GitHub private Gist transport and Windows Credential Manager token storage.
//!
//! All functions performing I/O or network calls must run on background threads only.

use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::platform::http;

/// Fixed description on the private Gist so a second PC auto-discovers it.
pub(crate) const GIST_DESCRIPTION: &str = "Arke Settings Sync";
/// Fixed file name inside the private Gist.
pub(crate) const GIST_FILENAME: &str = "arke-settings-sync.json";
/// Public OAuth App client ID (Device Flow enabled, no client secret needed).
pub(crate) const OAUTH_CLIENT_ID: &str = "Ov23linKLXYRKLw4iFNL";
/// Synthetic location key stored in Windows Credential Manager (`Arke:davs://github-sync@api.github.com:443`).
const TOKEN_LOCATION: &str = "davs://github-sync@api.github.com:443";
/// Max avatar image download size (2 MiB).
const MAX_AVATAR_BYTES: usize = 2 * 1024 * 1024;
/// Envelope schema version.
pub(crate) const ENVELOPE_SCHEMA: u32 = 1;

/// Response from `POST https://github.com/login/device/code`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct DeviceCode {
    pub(crate) code: String,
    pub(crate) user_code: String,
    pub(crate) verification_uri: String,
    pub(crate) expires_in: u64,
    pub(crate) interval: u64,
}

/// Outcome of one Device Flow token poll request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum PollResult {
    Pending,
    SlowDown(u64),
    Authorized(String),
    Denied,
    Expired,
    Error(SyncError),
}

/// GitHub account profile returned by `GET /user`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct GitHubProfile {
    pub(crate) login: String,
    pub(crate) name: Option<String>,
    pub(crate) avatar_url: Option<String>,
}

/// Synced JSON envelope stored inside `arke-settings-sync.json`.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct SyncEnvelope {
    pub(crate) schema: u32,
    pub(crate) app_version: String,
    pub(crate) updated_at: u64,
    pub(crate) device: String,
    pub(crate) hash: String,
    pub(crate) settings: Value,
}

/// Remote Gist lookup result.
#[derive(Clone, Debug)]
pub(crate) struct RemoteGist {
    pub(crate) id: String,
    pub(crate) envelope: SyncEnvelope,
}

/// Action to take after comparing local, base, and remote hashes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SyncDecision {
    NoOp,
    PullRemote,
    PushLocal,
    Conflict,
}

/// Error returned by GitHub API / Gist operations.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum SyncError {
    Unauthorized,
    Forbidden,
    NotFound,
    Network(String),
    BadResponse(String),
}

/// Compares local, last-synced base, and remote hashes to decide sync direction safely.
pub(crate) fn decide_sync(
    local_hash: &str,
    base_hash: Option<&str>,
    remote_hash: &str,
) -> SyncDecision {
    if local_hash == remote_hash {
        return SyncDecision::NoOp;
    }
    let Some(base) = base_hash else {
        return SyncDecision::Conflict;
    };
    if local_hash == base {
        SyncDecision::PullRemote
    } else if remote_hash == base {
        SyncDecision::PushLocal
    } else {
        SyncDecision::Conflict
    }
}

/// Current Unix timestamp in seconds.
pub(crate) fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// Builds a fresh `SyncEnvelope` from canonical extracted settings.
pub(crate) fn build_envelope(settings: Value, hash: String, device: String) -> SyncEnvelope {
    SyncEnvelope {
        schema: ENVELOPE_SCHEMA,
        app_version: crate::build_info::VERSION.to_owned(),
        updated_at: unix_now(),
        device,
        hash,
        settings,
    }
}

fn token_url() -> Option<arke_core::remote::RemoteUrl> {
    arke_core::remote::RemoteUrl::parse_input(TOKEN_LOCATION)
}

#[cfg(windows)]
fn secret_store() -> impl arke_remote::creds::SecretStore {
    arke_remote::creds::CredentialManager
}

#[cfg(not(windows))]
fn secret_store() -> impl arke_remote::creds::SecretStore {
    arke_remote::creds::NoSecrets
}

/// Loads the GitHub PAT from Windows Credential Manager (background thread).
pub(crate) fn load_token() -> Option<String> {
    use arke_remote::creds::SecretStore as _;
    let url = token_url()?;
    secret_store().load(&url).filter(|t| !t.trim().is_empty())
}

/// Saves the GitHub PAT into Windows Credential Manager (background thread).
pub(crate) fn save_token(token: &str) {
    use arke_remote::creds::SecretStore as _;
    if let Some(url) = token_url() {
        secret_store().save(&url, token.trim());
    }
}

/// Deletes the GitHub PAT from Windows Credential Manager (background thread).
pub(crate) fn delete_token() {
    use arke_remote::creds::SecretStore as _;
    if let Some(url) = token_url() {
        secret_store().forget(&url);
    }
}

fn api_headers(token: &str, with_json_body: bool) -> Vec<String> {
    let mut headers = vec![
        format!("Authorization: Bearer {}", token.trim()),
        "Accept: application/vnd.github+json".to_owned(),
        "X-GitHub-Api-Version: 2022-11-28".to_owned(),
    ];
    if with_json_body {
        headers.push("Content-Type: application/json".to_owned());
    }
    headers
}

fn map_status(status: u32, body: &str) -> SyncError {
    match status {
        401 => SyncError::Unauthorized,
        403 => SyncError::Forbidden,
        404 => SyncError::NotFound,
        _ => {
            let brief = body.chars().take(120).collect::<String>();
            SyncError::BadResponse(format!("HTTP {status}: {brief}"))
        }
    }
}

fn request_json(
    method: &str,
    url: &str,
    token: &str,
    payload: Option<&Value>,
) -> Result<(u32, Value), SyncError> {
    let header_owned = api_headers(token, payload.is_some());
    let headers: Vec<&str> = header_owned.iter().map(String::as_str).collect();
    let body_bytes = payload
        .map(serde_json::to_vec)
        .transpose()
        .map_err(|e| SyncError::BadResponse(e.to_string()))?;
    let (status, text) = http::request_text(method, url, &headers, body_bytes.as_deref())
        .map_err(|e| SyncError::Network(e.to_string()))?;
    if !(200..300).contains(&status) {
        return Err(map_status(status, &text));
    }
    let parsed: Value =
        serde_json::from_str(&text).map_err(|e| SyncError::BadResponse(e.to_string()))?;
    Ok((status, parsed))
}

fn form_post_json(url: &str, body: &str) -> Result<Value, SyncError> {
    let headers = [
        "Accept: application/json",
        "Content-Type: application/x-www-form-urlencoded",
    ];
    let (status, text) = http::request_text("POST", url, &headers, Some(body.as_bytes()))
        .map_err(|e| SyncError::Network(e.to_string()))?;
    if !(200..300).contains(&status) {
        return Err(map_status(status, &text));
    }
    serde_json::from_str(&text).map_err(|e| SyncError::BadResponse(e.to_string()))
}

fn parse_device_code(value: &Value) -> Result<DeviceCode, SyncError> {
    let code = value
        .get("device_code")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| SyncError::BadResponse("missing device_code".to_owned()))?
        .to_owned();
    let user_code = value
        .get("user_code")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| SyncError::BadResponse("missing user_code".to_owned()))?
        .to_owned();
    let verification_uri = value
        .get("verification_uri")
        .and_then(Value::as_str)
        .filter(|s| s.starts_with("https://"))
        .unwrap_or("https://github.com/login/device")
        .to_owned();
    let expires_in = value
        .get("expires_in")
        .and_then(Value::as_u64)
        .unwrap_or(900);
    let interval = value
        .get("interval")
        .and_then(Value::as_u64)
        .unwrap_or(5)
        .max(1);
    Ok(DeviceCode {
        code,
        user_code,
        verification_uri,
        expires_in,
        interval,
    })
}

fn parse_poll_response(value: &Value) -> PollResult {
    if let Some(token) = value
        .get("access_token")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
    {
        return PollResult::Authorized(token.to_owned());
    }
    match value.get("error").and_then(Value::as_str) {
        Some("authorization_pending") => PollResult::Pending,
        Some("slow_down") => {
            let interval = value.get("interval").and_then(Value::as_u64).unwrap_or(10);
            PollResult::SlowDown(interval.max(5))
        }
        Some("access_denied") => PollResult::Denied,
        Some("expired_token") => PollResult::Expired,
        Some(other) => {
            let desc = value
                .get("error_description")
                .and_then(Value::as_str)
                .unwrap_or(other);
            PollResult::Error(SyncError::BadResponse(desc.to_owned()))
        }
        None => PollResult::Error(SyncError::BadResponse("empty oauth response".to_owned())),
    }
}

/// Starts GitHub OAuth Device Flow requesting only the `gist` scope.
pub(crate) fn request_device_code() -> Result<DeviceCode, SyncError> {
    let body = format!("client_id={OAUTH_CLIENT_ID}&scope=gist");
    let value = form_post_json("https://github.com/login/device/code", &body)?;
    parse_device_code(&value)
}

/// Polls GitHub once to check whether the user finished authorizing `device_code`.
pub(crate) fn poll_device_token(device_code: &str) -> PollResult {
    let body = format!(
        "client_id={OAUTH_CLIENT_ID}&device_code={device_code}&grant_type=urn:ietf:params:oauth:grant-type:device_code"
    );
    match form_post_json("https://github.com/login/oauth/access_token", &body) {
        Ok(value) => parse_poll_response(&value),
        Err(err) => PollResult::Error(err),
    }
}

/// Fetches the authenticated GitHub user's profile.
pub(crate) fn fetch_user(token: &str) -> Result<GitHubProfile, SyncError> {
    let (_, value) = request_json("GET", "https://api.github.com/user", token, None)?;
    let login = value
        .get("login")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| SyncError::BadResponse("missing login field".to_owned()))?
        .to_owned();
    let name = value
        .get("name")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);
    let avatar_url = value
        .get("avatar_url")
        .and_then(Value::as_str)
        .filter(|s| s.starts_with("https://"))
        .map(ToOwned::to_owned);
    Ok(GitHubProfile {
        login,
        name,
        avatar_url,
    })
}

/// Downloads the user's avatar to `dest` (atomic write, HTTPS only, <= 2 MiB).
pub(crate) fn download_avatar(url: &str, dest: &Path) -> Result<(), SyncError> {
    if !url.starts_with("https://") {
        return Err(SyncError::BadResponse(
            "avatar url must be https".to_owned(),
        ));
    }
    let bytes = http::get_bytes(url, &[], MAX_AVATAR_BYTES)
        .map_err(|e| SyncError::Network(e.to_string()))?;
    if bytes.is_empty() {
        return Err(SyncError::BadResponse("empty avatar body".to_owned()));
    }
    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent).map_err(|e| SyncError::Network(e.to_string()))?;
    }
    let tmp = dest.with_extension("img.tmp");
    arke_core::fs::replace_file(dest, &tmp, bytes)
        .map_err(|e| SyncError::Network(e.to_string()))?;
    Ok(())
}

fn parse_gist_object(value: &Value) -> Option<RemoteGist> {
    let id = value.get("id")?.as_str()?.to_owned();
    let file = value.get("files")?.get(GIST_FILENAME)?;
    let content = file.get("content")?.as_str()?;
    let envelope: SyncEnvelope = serde_json::from_str(content).ok()?;
    Some(RemoteGist { id, envelope })
}

/// Looks up the existing private sync Gist (preferring `known_id`, then scanning `/gists`).
pub(crate) fn find_sync_gist(
    token: &str,
    known_id: Option<&str>,
) -> Result<Option<RemoteGist>, SyncError> {
    if let Some(id) = known_id.filter(|s| !s.is_empty()) {
        let url = format!("https://api.github.com/gists/{id}");
        match request_json("GET", &url, token, None) {
            Ok((_, val)) => {
                if let Some(gist) = parse_gist_object(&val) {
                    return Ok(Some(gist));
                }
            }
            Err(SyncError::NotFound) => {}
            Err(err) => return Err(err),
        }
    }
    let (_, list) = request_json(
        "GET",
        "https://api.github.com/gists?per_page=100",
        token,
        None,
    )?;
    let Some(items) = list.as_array() else {
        return Ok(None);
    };
    let found_id = items.iter().find_map(|item| {
        let is_private = item.get("public").and_then(Value::as_bool) == Some(false);
        let has_file = item
            .get("files")
            .and_then(|f| f.get(GIST_FILENAME))
            .is_some();
        (is_private && has_file)
            .then(|| {
                item.get("id")
                    .and_then(Value::as_str)
                    .map(ToOwned::to_owned)
            })
            .flatten()
    });
    let Some(id) = found_id else {
        return Ok(None);
    };
    // Listing endpoint may omit file content, so fetch the full gist once.
    let url = format!("https://api.github.com/gists/{id}");
    let (_, detail) = request_json("GET", &url, token, None)?;
    Ok(parse_gist_object(&detail))
}

/// Creates a new private Gist holding `envelope`, returning its Gist ID.
pub(crate) fn create_sync_gist(token: &str, envelope: &SyncEnvelope) -> Result<String, SyncError> {
    let content = serde_json::to_string_pretty(envelope)
        .map_err(|e| SyncError::BadResponse(e.to_string()))?;
    let payload = json!({
        "description": GIST_DESCRIPTION,
        "public": false,
        "files": {
            GIST_FILENAME: { "content": content }
        }
    });
    let (_, created) = request_json(
        "POST",
        "https://api.github.com/gists",
        token,
        Some(&payload),
    )?;
    created
        .get("id")
        .and_then(Value::as_str)
        .map(ToOwned::to_owned)
        .ok_or_else(|| SyncError::BadResponse("created gist missing id".to_owned()))
}

/// Updates an existing private Gist with `envelope`.
pub(crate) fn update_sync_gist(
    token: &str,
    gist_id: &str,
    envelope: &SyncEnvelope,
) -> Result<(), SyncError> {
    let content = serde_json::to_string_pretty(envelope)
        .map_err(|e| SyncError::BadResponse(e.to_string()))?;
    let payload = json!({
        "description": GIST_DESCRIPTION,
        "files": {
            GIST_FILENAME: { "content": content }
        }
    });
    let url = format!("https://api.github.com/gists/{gist_id}");
    let _ = request_json("PATCH", &url, token, Some(&payload))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sync_decision_matrix() {
        assert_eq!(decide_sync("aaa", None, "aaa"), SyncDecision::NoOp);
        assert_eq!(decide_sync("aaa", Some("aaa"), "aaa"), SyncDecision::NoOp);
        assert_eq!(decide_sync("aaa", None, "bbb"), SyncDecision::Conflict);
        assert_eq!(
            decide_sync("base", Some("base"), "remote"),
            SyncDecision::PullRemote
        );
        assert_eq!(
            decide_sync("local", Some("base"), "base"),
            SyncDecision::PushLocal
        );
        assert_eq!(
            decide_sync("local", Some("base"), "remote"),
            SyncDecision::Conflict
        );
    }

    #[test]
    fn envelope_round_trips_and_parses_from_gist() {
        let env = build_envelope(
            json!({ "theme": "dark" }),
            "abc123".to_owned(),
            "PC-1".to_owned(),
        );
        let content = serde_json::to_string(&env).unwrap();
        let gist = json!({
            "id": "gist42",
            "public": false,
            "files": {
                GIST_FILENAME: { "content": content }
            }
        });
        let parsed = parse_gist_object(&gist).unwrap();
        assert_eq!(parsed.id, "gist42");
        assert_eq!(parsed.envelope.hash, "abc123");
        assert_eq!(parsed.envelope.device, "PC-1");
        assert_eq!(parsed.envelope.settings["theme"], "dark");
    }

    #[test]
    fn device_code_and_poll_responses_parse() {
        let code = parse_device_code(&json!({
            "device_code": "dc_1",
            "user_code": "ABCD-1234",
            "verification_uri": "https://github.com/login/device",
            "expires_in": 900,
            "interval": 5
        }))
        .unwrap();
        assert_eq!(code.user_code, "ABCD-1234");
        assert_eq!(code.interval, 5);

        assert_eq!(
            parse_poll_response(&json!({ "error": "authorization_pending" })),
            PollResult::Pending
        );
        assert_eq!(
            parse_poll_response(&json!({ "error": "slow_down", "interval": 12 })),
            PollResult::SlowDown(12)
        );
        assert_eq!(
            parse_poll_response(&json!({ "error": "access_denied" })),
            PollResult::Denied
        );
        assert_eq!(
            parse_poll_response(&json!({ "error": "expired_token" })),
            PollResult::Expired
        );
        assert_eq!(
            parse_poll_response(&json!({ "access_token": "gho_abc" })),
            PollResult::Authorized("gho_abc".to_owned())
        );
    }
}
