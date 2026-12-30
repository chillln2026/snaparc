//! Lightweight Windows Named Pipe coordinator that coalesces multi-selection Explorer
//! right-click invocations into a single ordered extraction HUD instead of spawning N
//! overlapping windows and thrashing NTFS simultaneously.

use crossbeam_channel::{Receiver, unbounded};
use std::path::PathBuf;

pub enum BatchRole {
    /// Successfully forwarded paths to an already-running quick-extract leader instance.
    Forwarded,
    /// This process is the leader; drain additional arriving paths from `extra_rx`.
    Leader {
        initial: Vec<PathBuf>,
        extra_rx: Receiver<PathBuf>,
    },
}

#[cfg(windows)]
mod imp {
    use super::{BatchRole, unbounded};
    use crossbeam_channel::Sender;
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use std::path::PathBuf;
    use std::time::Duration;
    use windows::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows::Win32::Storage::FileSystem::{
        CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_GENERIC_WRITE,
        FILE_SHARE_NONE, OPEN_EXISTING, PIPE_ACCESS_INBOUND, ReadFile, WriteFile,
    };
    use windows::Win32::System::Pipes::{
        ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, PIPE_READMODE_BYTE,
        PIPE_TYPE_BYTE, PIPE_WAIT, WaitNamedPipeW,
    };
    use windows::core::PCWSTR;

    const PIPE_NAME: &str = r"\\.\pipe\SnapArc.QuickExtract.v1";

    fn to_wide(s: &str) -> Vec<u16> {
        OsStr::new(s).encode_wide().chain(Some(0)).collect()
    }

    fn try_send_to_existing(paths: &[PathBuf]) -> bool {
        let pipe_w = to_wide(PIPE_NAME);
        unsafe {
            // Brief wait if leader is just cycling ConnectNamedPipe
            let _ = WaitNamedPipeW(PCWSTR(pipe_w.as_ptr()), 80);
            let Ok(handle) = CreateFileW(
                PCWSTR(pipe_w.as_ptr()),
                FILE_GENERIC_WRITE.0,
                FILE_SHARE_NONE,
                None,
                OPEN_EXISTING,
                FILE_ATTRIBUTE_NORMAL,
                None,
            ) else {
                return false;
            };
            if handle == INVALID_HANDLE_VALUE {
                return false;
            }
            let payload: String = paths
                .iter()
                .map(|p| format!("{}\n", p.to_string_lossy()))
                .collect();
            let mut written = 0u32;
            let ok = WriteFile(handle, Some(payload.as_bytes()), Some(&mut written), None).is_ok();
            let _ = CloseHandle(handle);
            ok
        }
    }

    fn spawn_pipe_listener(tx: Sender<PathBuf>) -> bool {
        let pipe_w = to_wide(PIPE_NAME);
        let first_handle = unsafe {
            CreateNamedPipeW(
                PCWSTR(pipe_w.as_ptr()),
                PIPE_ACCESS_INBOUND | FILE_FLAG_FIRST_PIPE_INSTANCE,
                PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT,
                1,
                0,
                8192,
                0,
                None,
            )
        };
        if first_handle == INVALID_HANDLE_VALUE {
            return false;
        }
        let handle_raw = first_handle.0 as usize;

        std::thread::Builder::new()
            .name("snaparc-ipc".to_string())
            .spawn(move || {
                let handle = windows::Win32::Foundation::HANDLE(handle_raw as *mut _);
                let mut buf = [0u8; 4096];
                loop {
                    let connected = unsafe { ConnectNamedPipe(handle, None) }.is_ok();
                    if !connected {
                        // Client may have connected right between CreateNamedPipe and ConnectNamedPipe
                        let err = windows::core::Error::from_thread();
                        // ERROR_PIPE_CONNECTED (535) is success
                        if err.code().0 as u32 != 0x8007_0217 {
                            break;
                        }
                    }

                    let mut acc = Vec::new();
                    loop {
                        let mut read = 0u32;
                        let ok =
                            unsafe { ReadFile(handle, Some(&mut buf), Some(&mut read), None) }
                                .is_ok();
                        if !ok || read == 0 {
                            break;
                        }
                        acc.extend_from_slice(&buf[..read as usize]);
                    }
                    unsafe {
                        let _ = DisconnectNamedPipe(handle);
                    }

                    if let Ok(text) = String::from_utf8(acc) {
                        for line in text.lines() {
                            let trimmed = line.trim();
                            if !trimmed.is_empty() && tx.send(PathBuf::from(trimmed)).is_err() {
                                unsafe {
                                    let _ = CloseHandle(handle);
                                }
                                return;
                            }
                        }
                    }
                }
                unsafe {
                    let _ = CloseHandle(handle);
                }
            })
            .is_ok()
    }

    /// Coordinate concurrent Explorer multi-selection launches via Named Pipe.
    pub fn coordinate_quick_batch(paths: Vec<PathBuf>) -> BatchRole {
        if paths.is_empty() {
            let (_tx, rx) = unbounded();
            return BatchRole::Leader {
                initial: paths,
                extra_rx: rx,
            };
        }

        if try_send_to_existing(&paths) {
            return BatchRole::Forwarded;
        }

        let (tx, rx) = unbounded();
        if !spawn_pipe_listener(tx) {
            // Race condition: another process became leader microseconds ago; forward to it
            if try_send_to_existing(&paths) {
                return BatchRole::Forwarded;
            }
        } else {
            // Brief 45ms coalescing window so sibling Explorer invocations attach cleanly
            std::thread::sleep(Duration::from_millis(45));
        }

        let mut initial = paths;
        while let Ok(extra) = rx.try_recv() {
            if !initial.contains(&extra) {
                initial.push(extra);
            }
        }

        BatchRole::Leader {
            initial,
            extra_rx: rx,
        }
    }
}

#[cfg(not(windows))]
mod imp {
    use super::{BatchRole, unbounded};
    use std::path::PathBuf;

    pub fn coordinate_quick_batch(paths: Vec<PathBuf>) -> BatchRole {
        let (_tx, rx) = unbounded();
        BatchRole::Leader {
            initial: paths,
            extra_rx: rx,
        }
    }
}

pub use imp::coordinate_quick_batch;
