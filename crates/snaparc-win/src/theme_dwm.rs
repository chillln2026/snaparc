//! Windows 10 system dark/light theme detection and Acrylic DWM backdrop helpers.

#[cfg(windows)]
mod imp {
    use std::ffi::c_void;
    use std::sync::OnceLock;
    use windows::Win32::Foundation::HWND;
    use windows::Win32::Graphics::Dwm::{DWMWA_USE_IMMERSIVE_DARK_MODE, DwmSetWindowAttribute};
    use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
    use windows::Win32::System::Registry::{
        HKEY_CURRENT_USER, KEY_READ, REG_VALUE_TYPE, RegCloseKey, RegOpenKeyExW, RegQueryValueExW,
    };
    use windows::core::{BOOL, PCWSTR, s, w};

    #[repr(C)]
    struct RtlOsVersionInfoW {
        dw_os_version_info_size: u32,
        dw_major_version: u32,
        dw_minor_version: u32,
        dw_build_number: u32,
        dw_platform_id: u32,
        sz_csd_version: [u16; 128],
    }

    type RtlGetVersionFn = unsafe extern "system" fn(*mut RtlOsVersionInfoW) -> i32;

    /// Query the true Windows build number via `ntdll!RtlGetVersion` (unaffected by manifest shims).
    pub fn windows_build_number() -> u32 {
        static BUILD: OnceLock<u32> = OnceLock::new();
        *BUILD.get_or_init(|| unsafe {
            let Ok(ntdll) = GetModuleHandleW(PCWSTR(w!("ntdll.dll").as_ptr())) else {
                return 0;
            };
            let Some(proc_addr) = GetProcAddress(ntdll, s!("RtlGetVersion")) else {
                return 0;
            };
            let rtl_get_version: RtlGetVersionFn = std::mem::transmute(proc_addr);
            let mut info: RtlOsVersionInfoW = std::mem::zeroed();
            info.dw_os_version_info_size = std::mem::size_of::<RtlOsVersionInfoW>() as u32;
            if rtl_get_version(&mut info) == 0 {
                info.dw_build_number
            } else {
                0
            }
        })
    }

    /// Returns `true` on Windows 11 22H2+ (Build >= 22621), where DWM supports hardware
    /// `DWMWA_SYSTEMBACKDROP_TYPE` without Windows 10's `ACCENT_ENABLE_ACRYLICBLURBEHIND`
    /// window-drag stutter or 7px invisible-resize-border bleed artifact.
    pub fn supports_hardware_backdrop() -> bool {
        windows_build_number() >= 22621
    }

    #[repr(C)]
    struct AccentPolicy {
        accent_state: u32,
        accent_flags: u32,
        gradient_color: u32,
        animation_id: u32,
    }

    #[repr(C)]
    struct WindowCompositionAttribData {
        attrib: u32,
        pv_data: *mut c_void,
        cb_data: usize,
    }

    const WCA_ACCENT_POLICY: u32 = 19;
    const ACCENT_DISABLED: u32 = 0;
    const ACCENT_ENABLE_ACRYLICBLURBEHIND: u32 = 4;

    type SetWindowCompositionAttributeFn =
        unsafe extern "system" fn(HWND, *mut WindowCompositionAttribData) -> BOOL;

    /// Query Windows 10 `AppsUseLightTheme` registry key (`true` = Dark Mode).
    pub fn is_system_dark_mode() -> bool {
        unsafe {
            let mut hkey = windows::Win32::System::Registry::HKEY::default();
            let subkey = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize");
            if RegOpenKeyExW(HKEY_CURRENT_USER, subkey, Some(0), KEY_READ, &mut hkey).is_err() {
                return false;
            }
            let mut val: u32 = 1;
            let mut size = std::mem::size_of::<u32>() as u32;
            let mut ty = REG_VALUE_TYPE::default();
            let ok = RegQueryValueExW(
                hkey,
                w!("AppsUseLightTheme"),
                None,
                Some(&mut ty),
                Some(&mut val as *mut u32 as *mut u8),
                Some(&mut size),
            )
            .is_ok();
            let _ = RegCloseKey(hkey);
            ok && val == 0
        }
    }

    /// Apply Win10 immersive dark frame attribute (handles both Build 18362 attr 19 & Build 19041+ attr 20).
    pub fn apply_dark_mode_attribute(hwnd_raw: isize, dark: bool) {
        let hwnd = HWND(hwnd_raw as *mut c_void);
        let value: BOOL = if dark { BOOL(1) } else { BOOL(0) };
        unsafe {
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_USE_IMMERSIVE_DARK_MODE,
                &value as *const _ as *const c_void,
                std::mem::size_of::<BOOL>() as u32,
            );
            // Fallback for Windows 10 1903/1909 (undocumented attribute ID 19)
            let _ = DwmSetWindowAttribute(
                hwnd,
                windows::Win32::Graphics::Dwm::DWMWINDOWATTRIBUTE(19),
                &value as *const _ as *const c_void,
                std::mem::size_of::<BOOL>() as u32,
            );
        }
    }

    /// Enable or disable Windows Acrylic blur behind an HWND via `SetWindowCompositionAttribute`.
    /// On Windows 10 (Build < 22621), `ACCENT_ENABLE_ACRYLICBLURBEHIND` causes severe DWM drag lag
    /// and exposes the non-client resize border, so blur is disabled there.
    pub fn apply_win10_acrylic(hwnd_raw: isize, dark: bool, enable: bool) {
        apply_dark_mode_attribute(hwnd_raw, dark);
        let enable = enable && supports_hardware_backdrop();
        let hwnd = HWND(hwnd_raw as *mut c_void);

        unsafe {
            let Ok(hmod) = GetModuleHandleW(PCWSTR(w!("user32.dll").as_ptr())) else {
                return;
            };
            let Some(proc_addr) = GetProcAddress(hmod, s!("SetWindowCompositionAttribute")) else {
                return;
            };
            let set_wca: SetWindowCompositionAttributeFn = std::mem::transmute(proc_addr);

            // ABGR format: 0xAA_BB_GG_RR
            let gradient_color = if dark { 0xCC24_201D } else { 0xD8FA_F8F6 };
            let mut policy = AccentPolicy {
                accent_state: if enable {
                    ACCENT_ENABLE_ACRYLICBLURBEHIND
                } else {
                    ACCENT_DISABLED
                },
                accent_flags: 2,
                gradient_color,
                animation_id: 0,
            };
            let mut data = WindowCompositionAttribData {
                attrib: WCA_ACCENT_POLICY,
                pv_data: &mut policy as *mut _ as *mut c_void,
                cb_data: std::mem::size_of::<AccentPolicy>(),
            };
            let _ = set_wca(hwnd, &mut data);
        }
    }
}

#[cfg(not(windows))]
mod imp {
    pub fn windows_build_number() -> u32 {
        0
    }

    pub fn supports_hardware_backdrop() -> bool {
        false
    }

    pub fn is_system_dark_mode() -> bool {
        false
    }

    pub fn apply_dark_mode_attribute(_hwnd_raw: isize, _dark: bool) {}

    pub fn apply_win10_acrylic(_hwnd_raw: isize, _dark: bool, _enable: bool) {}
}

pub use imp::{
    apply_dark_mode_attribute, apply_win10_acrylic, is_system_dark_mode,
    supports_hardware_backdrop, windows_build_number,
};
