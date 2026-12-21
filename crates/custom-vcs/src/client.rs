//! Parent-side client that manages the isolated `--vcs-host` helper process.

use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use parking_lot::Mutex;

use crate::{HOST_ARG, QueryItem, Reply, Request, VcsStatus};

/// Maximum time to wait for a single directory batch reply before recycling the host.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(5);
/// How long to wait before trying to spawn again after a spawn failure.
const SPAWN_COOLDOWN: Duration = Duration::from_secs(60);

struct HostProcess {
    child: Child,
    stdin: ChildStdin,
    replies: flume::Receiver<Reply>,
}

impl Drop for HostProcess {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[derive(Default)]
struct ClientState {
    host: Option<HostProcess>,
    next_id: u64,
    blocked_until: Option<Instant>,
    unavailable: bool,
}

static STATE: OnceLock<Mutex<ClientState>> = OnceLock::new();

/// Whether `dir` should be probed under the current `arke_custom.json` rules.
///
/// Must be called from a background thread (reads config metadata from disk).
pub fn should_probe_dir(dir: &Path) -> bool {
    let config = crate::config::load();
    crate::config::allows_dir(&config, dir)
}

/// Queries TortoiseOverlays statuses for `items` inside `dir` via the isolated helper host.
///
/// Returns an empty list on non-Windows platforms, when disabled, when TortoiseOverlays is not
/// installed, or if the helper fails/times out.
pub fn query_batch(dir: &Path, items: &[QueryItem]) -> Vec<(String, VcsStatus)> {
    if items.is_empty() || !cfg!(windows) || !should_probe_dir(dir) {
        return Vec::new();
    }
    let mut state = STATE.get_or_init(Mutex::default).lock();
    exchange(&mut state, dir, items)
}

fn exchange(state: &mut ClientState, dir: &Path, items: &[QueryItem]) -> Vec<(String, VcsStatus)> {
    if state.unavailable {
        return Vec::new();
    }
    for attempt in 0..2 {
        if state.host.is_none() {
            if state.blocked_until.is_some_and(|t| Instant::now() < t) {
                return Vec::new();
            }
            match spawn_host() {
                Ok(host) => {
                    state.blocked_until = None;
                    state.host = Some(host);
                }
                Err(err) => {
                    log::warn!("vcs host can't start: {err}");
                    state.blocked_until = Some(Instant::now() + SPAWN_COOLDOWN);
                    return Vec::new();
                }
            }
        }
        state.next_id += 1;
        let id = state.next_id;
        let Ok(line) = serde_json::to_string(&Request {
            id,
            dir: dir.to_path_buf(),
            items: items.to_vec(),
        }) else {
            return Vec::new();
        };
        let Some(host) = state.host.as_mut() else {
            continue;
        };
        if writeln!(host.stdin, "{line}")
            .and_then(|()| host.stdin.flush())
            .is_err()
        {
            state.host = None;
            continue;
        }
        loop {
            match host.replies.recv_timeout(REQUEST_TIMEOUT) {
                Ok(reply) if reply.id == id => {
                    if !reply.available {
                        state.unavailable = true;
                        state.host = None;
                        return Vec::new();
                    }
                    return reply.statuses;
                }
                // Late reply from an earlier timed-out batch.
                Ok(_) => {}
                Err(flume::RecvTimeoutError::Timeout) => {
                    log::warn!(
                        "vcs host timed out on {} after {} ms, ending it",
                        dir.display(),
                        REQUEST_TIMEOUT.as_millis()
                    );
                    state.host = None;
                    return Vec::new();
                }
                Err(flume::RecvTimeoutError::Disconnected) => {
                    log::info!("vcs host exited on {} (try {})", dir.display(), attempt + 1);
                    state.host = None;
                    break;
                }
            }
        }
    }
    Vec::new()
}

fn spawn_host() -> std::io::Result<HostProcess> {
    let exe = std::env::current_exe()?;
    let mut command = Command::new(exe);
    command
        .arg(HOST_ARG)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(windows)]
    arke_platform::windows::process::as_background_helper(&mut command);

    let mut child = command.spawn()?;
    #[cfg(windows)]
    arke_platform::windows::process::end_with_arke(&child);

    let stdin = child
        .stdin
        .take()
        .ok_or_else(|| std::io::Error::other("vcs host stdin missing"))?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| std::io::Error::other("vcs host stdout missing"))?;

    let (tx, rx) = flume::unbounded::<Reply>();
    std::thread::Builder::new()
        .name("vcs-host-out".into())
        .spawn(move || {
            let mut reader = BufReader::new(stdout);
            let mut line = Vec::new();
            loop {
                line.clear();
                match reader.read_until(b'\n', &mut line) {
                    Ok(0) | Err(_) => return,
                    Ok(_) => {}
                }
                if let Some(reply) = parse_reply(&line)
                    && tx.send(reply).is_err()
                {
                    return;
                }
            }
        })?;

    Ok(HostProcess {
        child,
        stdin,
        replies: rx,
    })
}

/// Extracts a JSON reply from a stdout line, ignoring any stray extension output before it.
fn parse_reply(line: &[u8]) -> Option<Reply> {
    const START: &[u8] = b"{\"id\":";
    let at = line.windows(START.len()).position(|w| w == START)?;
    serde_json::from_slice(&line[at..]).ok()
}

#[cfg(test)]
mod tests {
    use super::parse_reply;
    use crate::VcsStatus;

    #[test]
    fn parse_reply_skips_noise_prefix() {
        let raw =
            br#"extension debug noise {"id":3,"available":true,"statuses":[["a", "Modified"]]}"#;
        let parsed = parse_reply(raw);
        assert!(parsed.is_some());
        if let Some(reply) = parsed {
            assert_eq!(reply.id, 3);
            assert!(reply.available);
            assert_eq!(reply.statuses, vec![("a".into(), VcsStatus::Modified)]);
        }
    }
}
