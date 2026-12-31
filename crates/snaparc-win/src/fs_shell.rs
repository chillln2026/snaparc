//! Windows 10 Shell file operations: reveal in Explorer, Recycle Bin (`IFileOperation`),
//! and native modern file/folder pickers (`IFileOpenDialog` / `IFileSaveDialog`).

#[cfg(windows)]
mod imp {
    use snaparc_core::{SnapError, SnapResult};
    use std::ffi::{OsStr, c_void};
    use std::os::windows::ffi::OsStrExt;
    use std::path::{Path, PathBuf};
    use windows::Win32::Foundation::HWND;
    use windows::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
    use windows::Win32::System::Com::{
        CLSCTX_ALL, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoCreateInstance,
        CoInitializeEx, CoTaskMemFree, CoUninitialize,
    };
    use windows::Win32::UI::Input::KeyboardAndMouse::GetActiveWindow;
    use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
    use windows::Win32::UI::Shell::{
        FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_NOERRORUI, FOF_SILENT, FOS_FORCEFILESYSTEM,
        FOS_OVERWRITEPROMPT, FOS_PICKFOLDERS, FileOpenDialog, FileOperation, FileSaveDialog,
        IFileOpenDialog, IFileOperation, IFileSaveDialog, ILCreateFromPathW, IShellItem,
        SHCreateItemFromParsingName, SHOpenFolderAndSelectItems, SIGDN_FILESYSPATH, ShellExecuteW,
    };
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    use windows::core::{PCWSTR, w};

    fn to_wide(s: &OsStr) -> Vec<u16> {
        s.encode_wide().chain(Some(0)).collect()
    }

    /// Return the current thread's active Win32 `HWND` as raw `isize`, if any.
    pub fn current_active_hwnd() -> Option<isize> {
        let hwnd = unsafe { GetActiveWindow() };
        if hwnd.0.is_null() {
            None
        } else {
            Some(hwnd.0 as isize)
        }
    }

    fn owner_hwnd_opt(owner: Option<isize>) -> Option<HWND> {
        owner
            .filter(|&raw| raw != 0)
            .map(|raw| HWND(raw as *mut c_void))
    }

    struct ComGuard(bool);
    impl ComGuard {
        fn init() -> Self {
            let ok =
                unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) }
                    .is_ok();
            Self(ok)
        }
    }
    impl Drop for ComGuard {
        fn drop(&mut self) {
            if self.0 {
                unsafe { CoUninitialize() };
            }
        }
    }

    /// Open a file with its registered Windows default application (used for double-click preview).
    pub fn open_file_with_default_app(target: &Path) -> SnapResult<()> {
        let _com = ComGuard::init();
        let wide = to_wide(target.as_os_str());
        unsafe {
            let res = ShellExecuteW(
                None,
                w!("open"),
                PCWSTR(wide.as_ptr()),
                PCWSTR::null(),
                PCWSTR::null(),
                SW_SHOWNORMAL,
            );
            if (res.0 as usize) <= 32 {
                return Err(SnapError::Backend(format!(
                    "系统无法直接打开文件：{}",
                    target.display()
                )));
            }
        }
        Ok(())
    }

    /// Open Windows Explorer and select/highlight `target` (or open it directly if it's a directory).
    pub fn open_and_highlight_in_explorer(target: &Path) -> SnapResult<()> {
        let _com = ComGuard::init();
        let wide = to_wide(target.as_os_str());
        unsafe {
            if target.is_dir() {
                ShellExecuteW(
                    None,
                    w!("open"),
                    PCWSTR(wide.as_ptr()),
                    PCWSTR::null(),
                    PCWSTR::null(),
                    SW_SHOWNORMAL,
                );
                return Ok(());
            }

            let pidl = ILCreateFromPathW(PCWSTR(wide.as_ptr()));
            if !pidl.is_null() {
                let res = SHOpenFolderAndSelectItems(pidl, None, 0);
                CoTaskMemFree(Some(pidl as *const _));
                if res.is_ok() {
                    return Ok(());
                }
            }

            if let Some(parent) = target.parent() {
                let pw = to_wide(parent.as_os_str());
                ShellExecuteW(
                    None,
                    w!("open"),
                    PCWSTR(pw.as_ptr()),
                    PCWSTR::null(),
                    PCWSTR::null(),
                    SW_SHOWNORMAL,
                );
            }
        }
        Ok(())
    }

    /// Move one or more files (e.g., an archive and all of its split volumes) to the Windows Recycle Bin
    /// silently using modern COM `IFileOperation`.
    pub fn move_to_recycle_bin(paths: &[PathBuf]) -> SnapResult<()> {
        if paths.is_empty() {
            return Ok(());
        }
        let _com = ComGuard::init();
        unsafe {
            let op: IFileOperation = CoCreateInstance(&FileOperation, None, CLSCTX_ALL)
                .map_err(|e| SnapError::Backend(format!("IFileOperation init failed: {e}")))?;

            let flags = FOF_ALLOWUNDO | FOF_SILENT | FOF_NOCONFIRMATION | FOF_NOERRORUI;
            op.SetOperationFlags(flags)
                .map_err(|e| SnapError::Backend(e.to_string()))?;

            let mut queued = 0usize;
            for path in paths {
                if !path.exists() {
                    continue;
                }
                let wide = to_wide(path.as_os_str());
                let item: IShellItem = SHCreateItemFromParsingName(PCWSTR(wide.as_ptr()), None)
                    .map_err(|e| SnapError::Backend(e.to_string()))?;
                op.DeleteItem(&item, None)
                    .map_err(|e| SnapError::Backend(e.to_string()))?;
                queued += 1;
            }

            if queued > 0 {
                op.PerformOperations()
                    .map_err(|e| SnapError::Backend(format!("Recycle Bin move failed: {e}")))?;
            }
        }
        Ok(())
    }

    /// Show native Windows 10 folder picker dialog.
    pub fn pick_folder_dialog(title: &str) -> Option<PathBuf> {
        pick_folder_dialog_with_owner(title, None)
    }

    /// Show native Windows 10 folder picker dialog with an optional modal owner `HWND`.
    /// Can be called from a dedicated STA thread so the main UI loop stays responsive.
    pub fn pick_folder_dialog_with_owner(
        title: &str,
        owner_hwnd: Option<isize>,
    ) -> Option<PathBuf> {
        let _com = ComGuard::init();
        unsafe {
            let dialog: IFileOpenDialog =
                CoCreateInstance(&FileOpenDialog, None, CLSCTX_ALL).ok()?;
            let opts = dialog.GetOptions().ok()?;
            dialog
                .SetOptions(opts | FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM)
                .ok()?;
            let title_w = to_wide(OsStr::new(title));
            let _ = dialog.SetTitle(PCWSTR(title_w.as_ptr()));
            dialog.Show(owner_hwnd_opt(owner_hwnd)).ok()?;
            let item = dialog.GetResult().ok()?;
            let raw = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
            let path_str = raw.to_string().ok()?;
            CoTaskMemFree(Some(raw.0 as *const _));
            Some(PathBuf::from(path_str))
        }
    }

    /// Show native Windows 10 open archive file dialog.
    pub fn pick_archive_file_dialog(title: &str) -> Option<PathBuf> {
        pick_archive_file_dialog_with_owner(title, None)
    }

    /// Show native Windows 10 open archive file dialog with an optional modal owner `HWND`.
    /// Can be called from a dedicated STA thread so the main UI loop stays responsive.
    pub fn pick_archive_file_dialog_with_owner(
        title: &str,
        owner_hwnd: Option<isize>,
    ) -> Option<PathBuf> {
        let _com = ComGuard::init();
        unsafe {
            let dialog: IFileOpenDialog =
                CoCreateInstance(&FileOpenDialog, None, CLSCTX_ALL).ok()?;
            let opts = dialog.GetOptions().ok()?;
            dialog.SetOptions(opts | FOS_FORCEFILESYSTEM).ok()?;
            let title_w = to_wide(OsStr::new(title));
            let _ = dialog.SetTitle(PCWSTR(title_w.as_ptr()));

            let filters = [
                COMDLG_FILTERSPEC {
                    pszName: w!("所有支持的压缩包"),
                    pszSpec: w!("*.zip;*.7z;*.rar;*.tar;*.gz;*.tgz;*.zst;*.zstd;*.tzst"),
                },
                COMDLG_FILTERSPEC {
                    pszName: w!("所有文件 (*.*)"),
                    pszSpec: w!("*.*"),
                },
            ];
            let _ = dialog.SetFileTypes(&filters);
            dialog.Show(owner_hwnd_opt(owner_hwnd)).ok()?;
            let item = dialog.GetResult().ok()?;
            let raw = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
            let path_str = raw.to_string().ok()?;
            CoTaskMemFree(Some(raw.0 as *const _));
            Some(PathBuf::from(path_str))
        }
    }

    /// Show native Windows 10 save archive dialog.
    pub fn pick_save_archive_dialog(title: &str, default_name: &str) -> Option<PathBuf> {
        pick_save_archive_dialog_with_owner(title, default_name, None)
    }

    /// Show native Windows 10 save archive dialog with an optional modal owner `HWND`.
    /// Can be called from a dedicated STA thread so the main UI loop stays responsive.
    pub fn pick_save_archive_dialog_with_owner(
        title: &str,
        default_name: &str,
        owner_hwnd: Option<isize>,
    ) -> Option<PathBuf> {
        let _com = ComGuard::init();
        unsafe {
            let dialog: IFileSaveDialog =
                CoCreateInstance(&FileSaveDialog, None, CLSCTX_ALL).ok()?;
            let opts = dialog.GetOptions().ok()?;
            dialog
                .SetOptions(opts | FOS_FORCEFILESYSTEM | FOS_OVERWRITEPROMPT)
                .ok()?;
            let title_w = to_wide(OsStr::new(title));
            let _ = dialog.SetTitle(PCWSTR(title_w.as_ptr()));
            let name_w = to_wide(OsStr::new(default_name));
            let _ = dialog.SetFileName(PCWSTR(name_w.as_ptr()));

            let filters = [
                COMDLG_FILTERSPEC {
                    pszName: w!("ZIP 归档 (*.zip)"),
                    pszSpec: w!("*.zip"),
                },
                COMDLG_FILTERSPEC {
                    pszName: w!("7-Zip 归档 (*.7z)"),
                    pszSpec: w!("*.7z"),
                },
                COMDLG_FILTERSPEC {
                    pszName: w!("TAR.ZST 归档 (*.tar.zst)"),
                    pszSpec: w!("*.tar.zst"),
                },
                COMDLG_FILTERSPEC {
                    pszName: w!("TAR.GZ 归档 (*.tar.gz)"),
                    pszSpec: w!("*.tar.gz"),
                },
                COMDLG_FILTERSPEC {
                    pszName: w!("TAR 归档 (*.tar)"),
                    pszSpec: w!("*.tar"),
                },
            ];
            let _ = dialog.SetFileTypes(&filters);
            dialog.Show(owner_hwnd_opt(owner_hwnd)).ok()?;
            let item = dialog.GetResult().ok()?;
            let raw = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
            let path_str = raw.to_string().ok()?;
            CoTaskMemFree(Some(raw.0 as *const _));
            Some(PathBuf::from(path_str))
        }
    }

    /// Show native Windows 10 multi-file picker for adding files to a new archive.
    pub fn pick_files_for_compress(title: &str) -> Vec<PathBuf> {
        pick_files_for_compress_with_owner(title, None)
    }

    /// Show native Windows 10 multi-file picker with an optional modal owner `HWND`.
    /// Can be called from a dedicated STA thread so the main UI loop stays responsive.
    pub fn pick_files_for_compress_with_owner(
        title: &str,
        owner_hwnd: Option<isize>,
    ) -> Vec<PathBuf> {
        let _com = ComGuard::init();
        unsafe {
            let Ok(dialog) =
                CoCreateInstance::<_, IFileOpenDialog>(&FileOpenDialog, None, CLSCTX_ALL)
            else {
                return Vec::new();
            };
            let Ok(opts) = dialog.GetOptions() else {
                return Vec::new();
            };
            let _ = dialog.SetOptions(
                opts | FOS_FORCEFILESYSTEM | windows::Win32::UI::Shell::FOS_ALLOWMULTISELECT,
            );
            let title_w = to_wide(OsStr::new(title));
            let _ = dialog.SetTitle(PCWSTR(title_w.as_ptr()));
            if dialog.Show(owner_hwnd_opt(owner_hwnd)).is_err() {
                return Vec::new();
            }
            let Ok(results) = dialog.GetResults() else {
                return Vec::new();
            };
            let count = results.GetCount().unwrap_or(0);
            let mut out = Vec::with_capacity(count as usize);
            for i in 0..count {
                if let Ok(item) = results.GetItemAt(i)
                    && let Ok(raw) = item.GetDisplayName(SIGDN_FILESYSPATH)
                {
                    if let Ok(s) = raw.to_string() {
                        out.push(PathBuf::from(s));
                    }
                    CoTaskMemFree(Some(raw.0 as *const _));
                }
            }
            out
        }
    }

    /// Query available free disk space (in bytes) for `path` (walking up to the deepest existing
    /// ancestor or drive root so not-yet-created destination directories still report accurate space).
    pub fn free_disk_space_bytes(path: &Path) -> Option<u64> {
        let mut probe = path.to_path_buf();
        while !probe.exists() {
            let Some(parent) = probe.parent() else {
                break;
            };
            if parent.as_os_str().is_empty() || parent == probe {
                break;
            }
            probe = parent.to_path_buf();
        }
        // Fallback to drive root (e.g. `C:\`) if path prefix exists
        if !probe.exists() {
            let s = path.to_string_lossy();
            let bytes = s.as_bytes();
            if bytes.len() >= 2 && bytes[1] == b':' {
                probe = PathBuf::from(format!("{}:\\", bytes[0] as char));
            }
        }
        let wide = to_wide(probe.as_os_str());
        let mut avail: u64 = 0;
        unsafe {
            GetDiskFreeSpaceExW(PCWSTR(wide.as_ptr()), Some(&mut avail), None, None)
                .ok()
                .map(|_| avail)
        }
    }
}

#[cfg(not(windows))]
mod imp {
    use snaparc_core::SnapResult;
    use std::path::{Path, PathBuf};

    pub fn current_active_hwnd() -> Option<isize> {
        None
    }

    pub fn open_file_with_default_app(_target: &Path) -> SnapResult<()> {
        Ok(())
    }

    pub fn open_and_highlight_in_explorer(_target: &Path) -> SnapResult<()> {
        Ok(())
    }

    pub fn move_to_recycle_bin(_paths: &[PathBuf]) -> SnapResult<()> {
        Ok(())
    }

    pub fn pick_folder_dialog(_title: &str) -> Option<PathBuf> {
        None
    }

    pub fn pick_folder_dialog_with_owner(
        _title: &str,
        _owner_hwnd: Option<isize>,
    ) -> Option<PathBuf> {
        None
    }

    pub fn pick_archive_file_dialog(_title: &str) -> Option<PathBuf> {
        None
    }

    pub fn pick_archive_file_dialog_with_owner(
        _title: &str,
        _owner_hwnd: Option<isize>,
    ) -> Option<PathBuf> {
        None
    }

    pub fn pick_save_archive_dialog(_title: &str, _default_name: &str) -> Option<PathBuf> {
        None
    }

    pub fn pick_save_archive_dialog_with_owner(
        _title: &str,
        _default_name: &str,
        _owner_hwnd: Option<isize>,
    ) -> Option<PathBuf> {
        None
    }

    pub fn pick_files_for_compress(_title: &str) -> Vec<PathBuf> {
        Vec::new()
    }

    pub fn pick_files_for_compress_with_owner(
        _title: &str,
        _owner_hwnd: Option<isize>,
    ) -> Vec<PathBuf> {
        Vec::new()
    }

    pub fn free_disk_space_bytes(_path: &Path) -> Option<u64> {
        None
    }
}

pub use imp::*;
