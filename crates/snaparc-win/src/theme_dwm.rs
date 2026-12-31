//! Windows 10 system dark/light theme detection and Acrylic DWM backdrop helpers.

#[cfg(windows)]
mod imp {
    use parking_lot::Mutex;
    use std::collections::HashMap;
    use std::ffi::c_void;
    use std::sync::OnceLock;
    use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
    use windows::Win32::Graphics::Dwm::{
        DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND,
        DwmSetWindowAttribute,
    };
    use windows::Win32::Graphics::Gdi::{
        ClientToScreen, CreateRoundRectRgn, DeleteObject, ScreenToClient, SetWindowRgn,
    };
    use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
    use windows::Win32::System::Registry::{
        HKEY_CURRENT_USER, KEY_READ, REG_VALUE_TYPE, RegCloseKey, RegOpenKeyExW, RegQueryValueExW,
    };
    use windows::Win32::System::Threading::GetCurrentThreadId;
    use windows::Win32::UI::HiDpi::GetDpiForWindow;
    use windows::Win32::UI::WindowsAndMessaging::{
        CallWindowProcW, EnumThreadWindows, GWL_STYLE, GWLP_WNDPROC, GetClientRect,
        GetWindowLongPtrW, GetWindowRect, HTBOTTOM, HTBOTTOMLEFT, HTBOTTOMRIGHT, HTLEFT, HTRIGHT,
        IsZoomed, SetWindowLongPtrW, WM_DPICHANGED, WM_NCDESTROY, WM_NCHITTEST, WM_SHOWWINDOW,
        WM_SIZE, WNDPROC, WS_CAPTION, WS_THICKFRAME,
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

    type SubclassMap = Mutex<HashMap<isize, (isize, i32)>>;

    fn win10_rounded_subclasses() -> &'static SubclassMap {
        static MAP: OnceLock<SubclassMap> = OnceLock::new();
        MAP.get_or_init(|| Mutex::new(HashMap::new()))
    }

    unsafe fn update_win10_round_rgn(hwnd: HWND, radius_dip: i32) {
        unsafe {
            if IsZoomed(hwnd).as_bool() {
                let _ = SetWindowRgn(hwnd, None, true);
                return;
            }
            let mut wr = RECT::default();
            let mut cr = RECT::default();
            if GetWindowRect(hwnd, &mut wr).is_err() || GetClientRect(hwnd, &mut cr).is_err() {
                return;
            }
            let mut tl = POINT { x: 0, y: 0 };
            let mut br = POINT {
                x: cr.right,
                y: cr.bottom,
            };
            if !ClientToScreen(hwnd, &mut tl).as_bool() || !ClientToScreen(hwnd, &mut br).as_bool()
            {
                return;
            }
            let left = tl.x - wr.left;
            let top = tl.y - wr.top;
            let right = br.x - wr.left;
            let bottom = br.y - wr.top;
            if right <= left || bottom <= top {
                return;
            }
            let dpi = GetDpiForWindow(hwnd).max(96) as f32;
            let diameter = ((radius_dip as f32 * (dpi / 96.0)).round() as i32 * 2).max(2);
            let hrgn = CreateRoundRectRgn(left, top, right + 1, bottom + 1, diameter, diameter);
            if !hrgn.is_invalid() && SetWindowRgn(hwnd, Some(hrgn), true) == 0 {
                let _ = DeleteObject(hrgn.into());
            }
        }
    }

    unsafe extern "system" fn win10_rounded_wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        let key = hwnd.0 as isize;
        let entry = win10_rounded_subclasses().lock().get(&key).copied();
        let Some((orig_raw, radius_dip)) = entry else {
            return LRESULT(0);
        };
        let orig_proc: WNDPROC = unsafe { std::mem::transmute(orig_raw) };

        if msg == WM_NCHITTEST && unsafe { !IsZoomed(hwnd).as_bool() } {
            unsafe {
                let mut cr = RECT::default();
                if GetClientRect(hwnd, &mut cr).is_ok() {
                    let mut pt = POINT {
                        x: (lparam.0 & 0xFFFF) as i16 as i32,
                        y: ((lparam.0 >> 16) & 0xFFFF) as i16 as i32,
                    };
                    if ScreenToClient(hwnd, &mut pt).as_bool() {
                        let cw = cr.right - cr.left;
                        let ch = cr.bottom - cr.top;
                        let dpi = GetDpiForWindow(hwnd).max(96) as f32;
                        let grip = (5.0 * dpi / 96.0).round() as i32;
                        let corner = (10.0 * dpi / 96.0).round() as i32;
                        let caption_h = (32.0 * dpi / 96.0).round() as i32;

                        if pt.y >= ch - grip {
                            if pt.x < corner {
                                return LRESULT(HTBOTTOMLEFT as isize);
                            }
                            if pt.x >= cw - corner {
                                return LRESULT(HTBOTTOMRIGHT as isize);
                            }
                            return LRESULT(HTBOTTOM as isize);
                        }
                        if pt.x < grip && pt.y >= grip {
                            return LRESULT(HTLEFT as isize);
                        }
                        if pt.x >= cw - grip && pt.y >= caption_h {
                            return LRESULT(HTRIGHT as isize);
                        }
                    }
                }
            }
        }

        let res = unsafe { CallWindowProcW(orig_proc, hwnd, msg, wparam, lparam) };

        if msg == WM_SIZE || msg == WM_DPICHANGED || msg == WM_SHOWWINDOW {
            unsafe { update_win10_round_rgn(hwnd, radius_dip) };
        } else if msg == WM_NCDESTROY {
            win10_rounded_subclasses().lock().remove(&key);
        }

        res
    }

    /// Apply rounded corners to a top-level window:
    /// - Windows 11 (Build >= 22000): native DWM `DWMWCP_ROUND`.
    /// - Windows 10 (Build < 22000): DPI-aware `SetWindowRgn` + inner-edge resize hit-test
    ///   (re-applied only on `WM_SIZE`/`WM_DPICHANGED`, zero overhead during window drag).
    pub fn apply_window_rounded_corners(hwnd_raw: isize, radius_dip: i32) {
        if hwnd_raw == 0 {
            return;
        }
        let hwnd = HWND(hwnd_raw as *mut c_void);
        if windows_build_number() >= 22000 {
            let pref = DWMWCP_ROUND;
            unsafe {
                let _ = DwmSetWindowAttribute(
                    hwnd,
                    DWMWA_WINDOW_CORNER_PREFERENCE,
                    &pref as *const _ as *const c_void,
                    std::mem::size_of_val(&pref) as u32,
                );
            }
            return;
        }

        let mut map = win10_rounded_subclasses().lock();
        if let Some((_, stored_radius)) = map.get_mut(&hwnd_raw) {
            *stored_radius = radius_dip;
            drop(map);
            unsafe { update_win10_round_rgn(hwnd, radius_dip) };
            return;
        }

        unsafe {
            let new_proc = win10_rounded_wnd_proc as *const () as isize;
            let orig = SetWindowLongPtrW(hwnd, GWLP_WNDPROC, new_proc);
            if orig != 0 && orig != new_proc {
                map.insert(hwnd_raw, (orig, radius_dip));
                drop(map);
                update_win10_round_rgn(hwnd, radius_dip);
            }
        }
    }

    unsafe extern "system" fn find_main_hwnd_cb(hwnd: HWND, lparam: LPARAM) -> BOOL {
        unsafe {
            let style = GetWindowLongPtrW(hwnd, GWL_STYLE) as u32;
            let main_mask = WS_CAPTION.0 | WS_THICKFRAME.0;
            if (style & main_mask) == main_mask {
                let slot = &mut *(lparam.0 as *mut isize);
                *slot = hwnd.0 as isize;
                return BOOL(0);
            }
            BOOL(1)
        }
    }

    /// Find the visible main window on the current UI thread and apply rounded corners.
    /// Returns `true` once applied.
    pub fn apply_current_thread_rounded_corners(radius_dip: i32) -> bool {
        let mut found: isize = 0;
        unsafe {
            let _ = EnumThreadWindows(
                GetCurrentThreadId(),
                Some(find_main_hwnd_cb),
                LPARAM(&mut found as *mut isize as isize),
            );
        }
        if found != 0 {
            apply_window_rounded_corners(found, radius_dip);
            true
        } else {
            false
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

    pub fn apply_window_rounded_corners(_hwnd_raw: isize, _radius_dip: i32) {}

    pub fn apply_current_thread_rounded_corners(_radius_dip: i32) -> bool {
        true
    }
}

pub use imp::{
    apply_current_thread_rounded_corners, apply_dark_mode_attribute, apply_win10_acrylic,
    apply_window_rounded_corners, is_system_dark_mode, supports_hardware_backdrop,
    windows_build_number,
};
