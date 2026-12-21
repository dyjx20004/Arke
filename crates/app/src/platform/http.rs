//! HTTPS GETs for update checks and downloads, through the system's own HTTP stack so its
//! certificate store and proxy settings apply (Windows: WinHTTP, `platform/src/windows/http.rs`).
//! Call from a background thread.

pub(crate) use arke_platform::http::HttpError;

/// What Arke's requests call themselves (the User-Agent): `Arke/<version>`.
pub(super) fn user_agent() -> String {
    format!("Arke/{}", crate::build_info::VERSION)
}

// Where Arke isn't ported: every request fails.
#[cfg(not(windows))]
pub(crate) use super::port::http::{
    get_bytes, get_resumed_via, get_text, get_text_via, request_text,
};

/// GETs `url` and returns the body as text.
#[cfg(windows)]
pub(crate) fn get_text(url: &str, headers: &[&str]) -> Result<String, HttpError> {
    super::windows::http::get_text(&user_agent(), url, headers)
}

/// [`get_text`] through the HTTP proxy `proxy` (`host:port`) when given.
#[cfg(windows)]
pub(crate) fn get_text_via(
    url: &str,
    headers: &[&str],
    proxy: Option<&str>,
) -> Result<String, HttpError> {
    super::windows::http::get_text_via(&user_agent(), url, headers, proxy)
}

/// GETs `url` into `file`, continuing after what the file already holds (a download stopped
/// earlier). `progress(done, total)` counts the whole file and returns `false` to stop
/// ([`HttpError::Stopped`]). Through the HTTP proxy `proxy` (`host:port`) when given.
#[cfg(windows)]
pub(crate) fn get_resumed_via(
    url: &str,
    file: &mut std::fs::File,
    progress: &mut dyn FnMut(u64, Option<u64>) -> bool,
    proxy: Option<&str>,
) -> Result<(), HttpError> {
    super::windows::http::get_resumed_via(&user_agent(), url, file, progress, proxy)
}

/// GETs `url` and returns the body as bytes, refusing bodies larger than `max_bytes`.
#[cfg(windows)]
pub(crate) fn get_bytes(
    url: &str,
    headers: &[&str],
    max_bytes: usize,
) -> Result<Vec<u8>, HttpError> {
    super::windows::http::get_bytes(&user_agent(), url, headers, max_bytes)
}

/// Sends an HTTPS `method` request with an optional body and returns `(status, body_text)`.
#[cfg(windows)]
pub(crate) fn request_text(
    method: &str,
    url: &str,
    headers: &[&str],
    body: Option<&[u8]>,
) -> Result<(u32, String), HttpError> {
    super::windows::http::request_text(&user_agent(), method, url, headers, body)
}
