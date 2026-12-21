//! Isolated helper process (`arke.exe --vcs-host`) that loads TortoiseOverlays COM handlers.

/// Entry point of `arke.exe --vcs-host`.
///
/// Serves JSON batch queries over stdin/stdout until stdin closes or the host stays idle.
#[cfg(windows)]
pub fn run_host() {
    windows_host::run();
}

/// Non-Windows stub: TortoiseOverlays exists only on Windows.
#[cfg(not(windows))]
pub fn run_host() {}

#[cfg(windows)]
mod windows_host {
    use std::io::{BufRead, Write};
    use std::time::Duration;

    use arke_core::wide;
    use windows::Win32::Foundation::S_OK;
    use windows::Win32::Storage::FileSystem::{FILE_ATTRIBUTE_ARCHIVE, FILE_ATTRIBUTE_DIRECTORY};
    use windows::Win32::System::Com::{
        CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoCreateInstance,
        CoInitializeEx, CoUninitialize,
    };
    use windows::Win32::UI::Shell::IShellIconOverlayIdentifier;
    use windows_core::{GUID, Interface, PCWSTR};

    use crate::{Reply, Request, VcsStatus};

    /// Exit after staying idle for this long; the parent respawns on demand.
    const IDLE: Duration = Duration::from_secs(60);

    /// TortoiseOverlays COM CLSIDs ordered by everyday hit frequency.
    const HANDLERS: &[(VcsStatus, u128)] = &[
        (
            VcsStatus::Modified,
            0xC599_4561_53D9_4125_87C9_F193_FC68_9CB2,
        ),
        (VcsStatus::Normal, 0xC599_4560_53D9_4125_87C9_F193_FC68_9CB2),
        (
            VcsStatus::Unversioned,
            0xC599_4568_53D9_4125_87C9_F193_FC68_9CB2,
        ),
        (
            VcsStatus::Conflict,
            0xC599_4562_53D9_4125_87C9_F193_FC68_9CB2,
        ),
        (VcsStatus::Added, 0xC599_4566_53D9_4125_87C9_F193_FC68_9CB2),
        (
            VcsStatus::Deleted,
            0xC599_4565_53D9_4125_87C9_F193_FC68_9CB2,
        ),
        (VcsStatus::Locked, 0xC599_4563_53D9_4125_87C9_F193_FC68_9CB2),
        (
            VcsStatus::Ignored,
            0xC599_4567_53D9_4125_87C9_F193_FC68_9CB2,
        ),
        (
            VcsStatus::ReadOnly,
            0xC599_4564_53D9_4125_87C9_F193_FC68_9CB2,
        ),
    ];

    struct ComGuard;

    impl Drop for ComGuard {
        fn drop(&mut self) {
            // SAFETY: balances the matching successful CoInitializeEx on this thread.
            unsafe {
                CoUninitialize();
            }
        }
    }

    pub(super) fn run() {
        arke_platform::windows::process::keep_stdio_private();

        // SAFETY: initializes single-threaded COM on this dedicated host thread.
        let init =
            unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) };
        let _com = init.is_ok().then_some(ComGuard);

        let handlers = load_handlers();
        let available = !handlers.is_empty();

        let (tx, rx) = flume::unbounded::<Request>();
        let _ = std::thread::Builder::new()
            .name("vcs-host-in".into())
            .spawn(move || {
                for line in std::io::stdin().lock().lines() {
                    let Ok(line) = line else { break };
                    if let Ok(req) = serde_json::from_str::<Request>(&line)
                        && tx.send(req).is_err()
                    {
                        break;
                    }
                }
            });

        let mut out = std::io::stdout().lock();
        while let Ok(req) = rx.recv_timeout(IDLE) {
            let mut statuses = Vec::new();
            if available {
                for item in &req.items {
                    let full_path = req.dir.join(&item.name);
                    let path_wide = wide(&full_path);
                    let attrib = if item.is_dir {
                        FILE_ATTRIBUTE_DIRECTORY.0
                    } else {
                        FILE_ATTRIBUTE_ARCHIVE.0
                    };
                    if let Some(status) = probe_item(&handlers, &path_wide, attrib) {
                        statuses.push((item.name.clone(), status));
                    }
                }
            }
            let reply = Reply {
                id: req.id,
                available,
                statuses,
            };
            let Ok(line) = serde_json::to_string(&reply) else {
                continue;
            };
            if writeln!(out, "{line}").and_then(|()| out.flush()).is_err() {
                break;
            }
        }
    }

    fn load_handlers() -> Vec<(VcsStatus, IShellIconOverlayIdentifier)> {
        let mut loaded = Vec::with_capacity(HANDLERS.len());
        for &(status, raw_guid) in HANDLERS {
            let clsid = GUID::from_u128(raw_guid);
            // SAFETY: COM is initialized on this thread; TortoiseOverlays exposes
            // IShellIconOverlayIdentifier as an in-process COM server.
            let instance = unsafe {
                CoCreateInstance::<_, IShellIconOverlayIdentifier>(
                    &raw const clsid,
                    None,
                    CLSCTX_INPROC_SERVER,
                )
            };
            if let Ok(handler) = instance {
                // TortoiseOverlays lazily initializes its SVN/Git child handlers in
                // GetOverlayInfo; without this call IsMemberOf always returns S_FALSE.
                let mut icon_buf = [0u16; 260];
                let mut index = 0i32;
                let mut flags = 0u32;
                // SAFETY: `handler` is live and `icon_buf` holds 260 UTF-16 code units for the
                // duration of the call; out pointers point to valid stack locals.
                let _ = unsafe {
                    handler.GetOverlayInfo(&mut icon_buf, &raw mut index, &raw mut flags)
                };
                let mut priority = i32::MAX;
                // SAFETY: `handler` is live and `priority` is a valid stack local.
                let _ = unsafe {
                    (Interface::vtable(&handler).GetPriority)(handler.as_raw(), &raw mut priority)
                };
                loaded.push((priority, status, handler));
            }
        }
        loaded.sort_by_key(|(priority, _, _)| *priority);
        loaded
            .into_iter()
            .map(|(_, status, handler)| (status, handler))
            .collect()
    }

    fn probe_item(
        handlers: &[(VcsStatus, IShellIconOverlayIdentifier)],
        path_wide: &[u16],
        attrib: u32,
    ) -> Option<VcsStatus> {
        let path_ptr = PCWSTR(path_wide.as_ptr());
        for &(status, ref handler) in handlers {
            // SAFETY: `handler` is a live COM interface on this apartment thread and `path_wide`
            // is a valid NUL-terminated UTF-16 buffer for the duration of the call. Calling the
            // raw vtable slot guarantees we distinguish S_OK (0) from S_FALSE (1).
            let hr = unsafe {
                (Interface::vtable(handler).IsMemberOf)(handler.as_raw(), path_ptr, attrib)
            };
            if hr == S_OK {
                return Some(status);
            }
        }
        None
    }
}
