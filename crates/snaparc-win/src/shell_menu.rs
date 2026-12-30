//! Windows 10 native Level-1 right-click context menu and file association management.
//!
//! Uses `HKCU\Software\Classes` exclusively — works on Windows 10 without UAC admin elevation,
//! pins "一键解压" directly at the top of the Level-1 Explorer context menu (`Position = Top`),
//! and cleanly removes every key on uninstall.

use snaparc_core::{ArchiveFormat, DoubleClickAction, SnapResult};
use std::path::Path;

pub const PROG_ID: &str = "SnapArc.Archive";

#[cfg(windows)]
mod imp {
    use super::PROG_ID;
    use snaparc_core::{ArchiveFormat, DoubleClickAction, SnapError, SnapResult};
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use std::path::Path;
    use windows::Win32::System::Registry::{
        HKEY, HKEY_CURRENT_USER, KEY_READ, KEY_WRITE, REG_OPTION_NON_VOLATILE, REG_SZ, RegCloseKey,
        RegCreateKeyExW, RegDeleteTreeW, RegOpenKeyExW, RegSetValueExW,
    };
    use windows::Win32::UI::Shell::{SHCNE_ASSOCCHANGED, SHCNF_IDLIST, SHChangeNotify};
    use windows::core::PCWSTR;

    fn to_wide(s: &str) -> Vec<u16> {
        OsStr::new(s).encode_wide().chain(Some(0)).collect()
    }

    fn set_sz(subkey: &str, name: Option<&str>, value: &str) -> SnapResult<()> {
        let sub_w = to_wide(subkey);
        let val_w = to_wide(value);
        let name_w = name.map(to_wide);

        unsafe {
            let mut hkey = HKEY::default();
            let err = RegCreateKeyExW(
                HKEY_CURRENT_USER,
                PCWSTR(sub_w.as_ptr()),
                Some(0),
                PCWSTR::null(),
                REG_OPTION_NON_VOLATILE,
                KEY_WRITE,
                None,
                &mut hkey,
                None,
            );
            if err.is_err() {
                return Err(SnapError::Backend(format!(
                    "RegCreateKeyExW failed for '{subkey}': {err:?}"
                )));
            }
            let bytes = std::slice::from_raw_parts(val_w.as_ptr() as *const u8, val_w.len() * 2);
            let res = RegSetValueExW(
                hkey,
                name_w
                    .as_ref()
                    .map_or(PCWSTR::null(), |v| PCWSTR(v.as_ptr())),
                Some(0),
                REG_SZ,
                Some(bytes),
            );
            let _ = RegCloseKey(hkey);
            if res.is_err() {
                return Err(SnapError::Backend(format!(
                    "RegSetValueExW failed for '{subkey}': {res:?}"
                )));
            }
        }
        Ok(())
    }

    fn delete_tree_ignore_missing(subkey: &str) {
        let sub_w = to_wide(subkey);
        unsafe {
            let _ = RegDeleteTreeW(HKEY_CURRENT_USER, PCWSTR(sub_w.as_ptr()));
        }
    }

    fn key_exists(subkey: &str) -> bool {
        let sub_w = to_wide(subkey);
        unsafe {
            let mut hkey = HKEY::default();
            if RegOpenKeyExW(
                HKEY_CURRENT_USER,
                PCWSTR(sub_w.as_ptr()),
                Some(0),
                KEY_READ,
                &mut hkey,
            )
            .is_ok()
            {
                let _ = RegCloseKey(hkey);
                return true;
            }
        }
        false
    }

    fn notify_shell() {
        unsafe {
            SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST, None, None);
        }
    }

    /// Register Windows 10 Level-1 pinned "一键解压" menu + compact secondary menu
    /// for all supported archive formats, plus quick-compress menu on files/folders.
    pub fn register_context_menu(exe_path: &Path) -> SnapResult<()> {
        let exe = exe_path.to_string_lossy();
        let icon = format!("\"{exe}\",0");

        for ext in ArchiveFormat::shell_extensions() {
            // Level-1 pinned top item: 一键解压
            let quick_key = format!(
                "Software\\Classes\\SystemFileAssociations\\{ext}\\shell\\SnapArcQuickExtract"
            );
            set_sz(&quick_key, Some("MUIVerb"), "一键解压 (SnapArc)")?;
            set_sz(&quick_key, Some("Icon"), &icon)?;
            set_sz(&quick_key, Some("Position"), "Top")?;
            set_sz(
                &format!("{quick_key}\\command"),
                None,
                &format!("\"{exe}\" --quick-extract \"%1\""),
            )?;

            // Clean cascading secondary menu for less-frequent actions
            let more_key =
                format!("Software\\Classes\\SystemFileAssociations\\{ext}\\shell\\SnapArcMore");
            set_sz(&more_key, Some("MUIVerb"), "SnapArc")?;
            set_sz(&more_key, Some("Icon"), &icon)?;
            set_sz(&more_key, Some("SubCommands"), "")?;

            let open_key = format!("{more_key}\\shell\\01_Open");
            set_sz(&open_key, Some("MUIVerb"), "打开预览")?;
            set_sz(&open_key, Some("Icon"), &icon)?;
            set_sz(
                &format!("{open_key}\\command"),
                None,
                &format!("\"{exe}\" --open \"%1\""),
            )?;

            let ext_to_key = format!("{more_key}\\shell\\02_ExtractTo");
            set_sz(&ext_to_key, Some("MUIVerb"), "解压到指定文件夹...")?;
            set_sz(
                &format!("{ext_to_key}\\command"),
                None,
                &format!("\"{exe}\" --extract-to \"%1\""),
            )?;

            let ext_here_key = format!("{more_key}\\shell\\03_ExtractDirect");
            set_sz(&ext_here_key, Some("MUIVerb"), "直接解压到当前目录")?;
            set_sz(
                &format!("{ext_here_key}\\command"),
                None,
                &format!("\"{exe}\" --extract-direct \"%1\""),
            )?;
        }

        // Quick compress submenu for arbitrary files & folders
        for scope in ["*", "Directory"] {
            let root = format!("Software\\Classes\\{scope}\\shell\\SnapArcCompress");
            set_sz(&root, Some("MUIVerb"), "使用 SnapArc 压缩")?;
            set_sz(&root, Some("Icon"), &icon)?;
            set_sz(&root, Some("SubCommands"), "")?;

            for (id, label, flag) in [
                ("01_Zip", "压缩为 ZIP", "--quick-compress-zip"),
                ("02_7z", "压缩为 7z (高压缩率)", "--quick-compress-7z"),
                ("03_TarZst", "压缩为 TAR.ZST (极速)", "--quick-compress-zst"),
            ] {
                let item_key = format!("{root}\\shell\\{id}");
                set_sz(&item_key, Some("MUIVerb"), label)?;
                set_sz(
                    &format!("{item_key}\\command"),
                    None,
                    &format!("\"{exe}\" {flag} \"%1\""),
                )?;
            }
        }

        notify_shell();
        Ok(())
    }

    /// Cleanly remove all SnapArc Windows 10 right-click context menu keys.
    pub fn unregister_context_menu() -> SnapResult<()> {
        for ext in ArchiveFormat::shell_extensions() {
            delete_tree_ignore_missing(&format!(
                "Software\\Classes\\SystemFileAssociations\\{ext}\\shell\\SnapArcQuickExtract"
            ));
            delete_tree_ignore_missing(&format!(
                "Software\\Classes\\SystemFileAssociations\\{ext}\\shell\\SnapArcMore"
            ));
        }
        delete_tree_ignore_missing("Software\\Classes\\*\\shell\\SnapArcCompress");
        delete_tree_ignore_missing("Software\\Classes\\Directory\\shell\\SnapArcCompress");
        notify_shell();
        Ok(())
    }

    pub fn is_context_menu_registered() -> bool {
        key_exists("Software\\Classes\\SystemFileAssociations\\.zip\\shell\\SnapArcQuickExtract")
    }

    /// Register SnapArc ProgID and HKCU file associations with selectable double-click behavior
    /// (`OpenPreview` vs `QuickExtract`).
    pub fn register_file_associations(
        exe_path: &Path,
        double_click: DoubleClickAction,
        extensions: &[&str],
    ) -> SnapResult<()> {
        let exe = exe_path.to_string_lossy();
        let icon = format!("\"{exe}\",0");
        let open_flag = match double_click {
            DoubleClickAction::OpenPreview => "--open",
            DoubleClickAction::QuickExtract => "--quick-extract",
        };

        // ProgID definition
        let prog_key = format!("Software\\Classes\\{PROG_ID}");
        set_sz(&prog_key, None, "SnapArc 压缩归档文件")?;
        set_sz(&format!("{prog_key}\\DefaultIcon"), None, &icon)?;
        set_sz(
            &format!("{prog_key}\\shell\\open\\command"),
            None,
            &format!("\"{exe}\" {open_flag} \"%1\""),
        )?;

        // Application registration for Windows 10 "Open With" dialog
        let app_key = "Software\\Classes\\Applications\\snaparc.exe";
        set_sz(app_key, Some("FriendlyAppName"), "SnapArc")?;
        set_sz(
            &format!("{app_key}\\shell\\open\\command"),
            None,
            &format!("\"{exe}\" {open_flag} \"%1\""),
        )?;

        for ext in extensions {
            let ext_key = format!("Software\\Classes\\{ext}");
            set_sz(&ext_key, None, PROG_ID)?;
            set_sz(&format!("{ext_key}\\OpenWithProgids"), Some(PROG_ID), "")?;
            set_sz(&format!("{app_key}\\SupportedTypes"), Some(ext), "")?;
        }

        notify_shell();
        Ok(())
    }

    /// Update only the double-click action on the registered ProgID without changing extension bindings.
    pub fn update_double_click_action(
        exe_path: &Path,
        double_click: DoubleClickAction,
    ) -> SnapResult<()> {
        if !is_associated() {
            return Ok(());
        }
        let exe = exe_path.to_string_lossy();
        let open_flag = match double_click {
            DoubleClickAction::OpenPreview => "--open",
            DoubleClickAction::QuickExtract => "--quick-extract",
        };
        set_sz(
            &format!("Software\\Classes\\{PROG_ID}\\shell\\open\\command"),
            None,
            &format!("\"{exe}\" {open_flag} \"%1\""),
        )?;
        set_sz(
            "Software\\Classes\\Applications\\snaparc.exe\\shell\\open\\command",
            None,
            &format!("\"{exe}\" {open_flag} \"%1\""),
        )?;
        notify_shell();
        Ok(())
    }

    /// Remove all SnapArc ProgID and HKCU file association entries cleanly.
    pub fn unregister_file_associations() -> SnapResult<()> {
        delete_tree_ignore_missing(&format!("Software\\Classes\\{PROG_ID}"));
        delete_tree_ignore_missing("Software\\Classes\\Applications\\snaparc.exe");
        for ext in ArchiveFormat::shell_extensions() {
            delete_tree_ignore_missing(&format!("Software\\Classes\\{ext}\\OpenWithProgids"));
        }
        notify_shell();
        Ok(())
    }

    pub fn is_associated() -> bool {
        key_exists(&format!(
            "Software\\Classes\\{PROG_ID}\\shell\\open\\command"
        ))
    }
}

#[cfg(not(windows))]
mod imp {
    use snaparc_core::{DoubleClickAction, SnapResult};
    use std::path::Path;

    pub fn register_context_menu(_exe_path: &Path) -> SnapResult<()> {
        Ok(())
    }
    pub fn unregister_context_menu() -> SnapResult<()> {
        Ok(())
    }
    pub fn is_context_menu_registered() -> bool {
        false
    }
    pub fn register_file_associations(
        _exe_path: &Path,
        _double_click: DoubleClickAction,
        _extensions: &[&str],
    ) -> SnapResult<()> {
        Ok(())
    }
    pub fn update_double_click_action(
        _exe_path: &Path,
        _double_click: DoubleClickAction,
    ) -> SnapResult<()> {
        Ok(())
    }
    pub fn unregister_file_associations() -> SnapResult<()> {
        Ok(())
    }
    pub fn is_associated() -> bool {
        false
    }
}

pub use imp::*;

/// Convenience helper registering both Level-1 context menu and default archive associations.
pub fn install_all_shell_integrations(
    exe_path: &Path,
    double_click: DoubleClickAction,
) -> SnapResult<()> {
    register_context_menu(exe_path)?;
    register_file_associations(exe_path, double_click, ArchiveFormat::shell_extensions())?;
    Ok(())
}

/// Convenience helper removing all registry integrations on uninstall.
pub fn uninstall_all_shell_integrations() -> SnapResult<()> {
    unregister_context_menu()?;
    unregister_file_associations()?;
    Ok(())
}
