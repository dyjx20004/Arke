//! HTTPS GETs for update checks and downloads on Linux: `arke_platform::linux::http` (ureq, the
//! distribution's certificates, the environment's proxy) with Arke's User-Agent. Call from a
//! background thread.

use crate::platform::http::{HttpError, user_agent};

/// GETs `url` and returns the body as text.
pub(crate) fn get_text(url: &str, headers: &[&str]) -> Result<String, HttpError> {
    arke_platform::linux::http::get_text(&user_agent(), url, headers)
}

/// [`get_text`] through the HTTP proxy `proxy` (`host:port`) when given.
pub(crate) fn get_text_via(
    url: &str,
    headers: &[&str],
    proxy: Option<&str>,
) -> Result<String, HttpError> {
    arke_platform::linux::http::get_text_via(&user_agent(), url, headers, proxy)
}

/// GETs `url` into `file`, continuing after what the file already holds (a download stopped
/// earlier). `progress(done, total)` counts the whole file and returns `false` to stop
/// ([`HttpError::Stopped`]). Through the HTTP proxy `proxy` (`host:port`) when given.
pub(crate) fn get_resumed_via(
    url: &str,
    file: &mut std::fs::File,
    progress: &mut dyn FnMut(u64, Option<u64>) -> bool,
    proxy: Option<&str>,
) -> Result<(), HttpError> {
    arke_platform::linux::http::get_resumed_via(&user_agent(), url, file, progress, proxy)
}

/// GETs `url` and returns the body as bytes (not yet wired on Linux).
pub(crate) fn get_bytes(
    _url: &str,
    _headers: &[&str],
    _max_bytes: usize,
) -> Result<Vec<u8>, HttpError> {
    Err(HttpError::System(
        "binary HTTP download is not implemented on Linux yet".to_owned(),
    ))
}

/// Sends an HTTPS request with an optional body (not yet wired on Linux).
pub(crate) fn request_text(
    _method: &str,
    _url: &str,
    _headers: &[&str],
    _body: Option<&[u8]>,
) -> Result<(u32, String), HttpError> {
    Err(HttpError::System(
        "custom HTTP methods are not implemented on Linux yet".to_owned(),
    ))
}
