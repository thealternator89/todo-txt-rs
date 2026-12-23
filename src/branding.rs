use std::borrow::Cow;

use gpui_kit::assets::AllAssets;
use gpui_kit::{AssetSource, Result, SharedString};

pub const APP_ICON_ASSET_PATH: &str = "app/icon.png";
pub const APP_ICON_PNG: &[u8] = include_bytes!("../assets/icon.png");

/// Application asset source serving the embedded app icon and delegating
/// Lucide / GPUI Kit icons to `AllAssets`.
#[derive(Clone, Copy, Debug, Default)]
pub struct AppAssets;

impl AssetSource for AppAssets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        if path == APP_ICON_ASSET_PATH {
            return Ok(Some(Cow::Borrowed(APP_ICON_PNG)));
        }
        AllAssets.load(path)
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        let mut items = AllAssets.list(path)?;
        if path.is_empty() || path == "app" || path == "app/" {
            items.push(SharedString::from(APP_ICON_ASSET_PATH));
        }
        Ok(items)
    }
}

/// Sets the platform application icon (e.g. macOS Dock / App Switcher icon) on the main thread.
pub fn install_platform_app_icon() {
    #[cfg(target_os = "macos")]
    {
        use objc2::AnyThread;
        use objc2_app_kit::{NSApplication, NSImage};
        use objc2_foundation::{MainThreadMarker, NSData};

        let Some(mtm) = MainThreadMarker::new() else {
            return;
        };
        let data = NSData::with_bytes(APP_ICON_PNG);
        if let Some(image) = NSImage::initWithData(NSImage::alloc(), &data) {
            let app = NSApplication::sharedApplication(mtm);
            unsafe {
                app.setApplicationIconImage(Some(&image));
            }
        }
    }
}

#[cfg(any(target_os = "windows", test))]
const WINDOWS_APP_ICON_RESOURCE_ID: u16 = 1;

/// Applies the DPI-appropriate application icon (`ICON_BIG` and `ICON_SMALL`) to a window.
pub fn apply_window_icon(window: &gpui_kit::Window) {
    #[cfg(target_os = "windows")]
    apply_windows_window_icon(window);
    #[cfg(not(target_os = "windows"))]
    let _ = window;
}

#[cfg(target_os = "windows")]
fn apply_windows_window_icon(window: &gpui_kit::Window) {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows_sys::Win32::Foundation::{HMODULE, HWND};
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::UI::HiDpi::{GetDpiForWindow, GetSystemMetricsForDpi};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetSystemMetrics, HICON, ICON_BIG, ICON_SMALL, IMAGE_ICON, LR_DEFAULTSIZE, LR_SHARED,
        LoadImageW, SM_CXICON, SM_CXSMICON, SM_CYICON, SM_CYSMICON, SendMessageW, WM_SETICON,
    };

    let Ok(handle) = HasWindowHandle::window_handle(window) else {
        return;
    };
    let RawWindowHandle::Win32(win32) = handle.as_raw() else {
        return;
    };
    let hwnd = win32.hwnd.get() as HWND;
    if hwnd.is_null() {
        return;
    }

    let hmodule: HMODULE = unsafe { GetModuleHandleW(std::ptr::null()) };
    if hmodule.is_null() {
        return;
    }

    let dpi = unsafe { GetDpiForWindow(hwnd) };
    let (big_w, big_h, small_w, small_h) = if dpi > 0 {
        unsafe {
            (
                GetSystemMetricsForDpi(SM_CXICON, dpi),
                GetSystemMetricsForDpi(SM_CYICON, dpi),
                GetSystemMetricsForDpi(SM_CXSMICON, dpi),
                GetSystemMetricsForDpi(SM_CYSMICON, dpi),
            )
        }
    } else {
        unsafe {
            (
                GetSystemMetrics(SM_CXICON),
                GetSystemMetrics(SM_CYICON),
                GetSystemMetrics(SM_CXSMICON),
                GetSystemMetrics(SM_CYSMICON),
            )
        }
    };

    let icon_res_id = WINDOWS_APP_ICON_RESOURCE_ID as usize as *const u16;
    let load_icon = |w: i32, h: i32| -> HICON {
        let mut icon = if w > 0 && h > 0 {
            unsafe { LoadImageW(hmodule, icon_res_id, IMAGE_ICON, w, h, LR_SHARED) }
        } else {
            std::ptr::null_mut()
        };
        if icon.is_null() {
            icon = unsafe {
                LoadImageW(
                    hmodule,
                    icon_res_id,
                    IMAGE_ICON,
                    0,
                    0,
                    LR_DEFAULTSIZE | LR_SHARED,
                )
            };
        }
        icon as HICON
    };

    // LR_SHARED handles are owned by Windows for the module lifetime; never call DestroyIcon.
    let big_icon = load_icon(big_w, big_h);
    if !big_icon.is_null() {
        unsafe {
            SendMessageW(hwnd, WM_SETICON, ICON_BIG as usize, big_icon as isize);
        }
    }

    let small_icon = load_icon(small_w, small_h);
    if !small_icon.is_null() {
        unsafe {
            SendMessageW(hwnd, WM_SETICON, ICON_SMALL as usize, small_icon as isize);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn app_assets_serves_embedded_icon_png() {
        let loaded = AppAssets
            .load(APP_ICON_ASSET_PATH)
            .expect("load should succeed")
            .expect("embedded icon should exist");
        assert!(loaded.starts_with(b"\x89PNG\r\n\x1a\n"));
        let width = u32::from_be_bytes([loaded[16], loaded[17], loaded[18], loaded[19]]);
        let height = u32::from_be_bytes([loaded[20], loaded[21], loaded[22], loaded[23]]);
        assert_eq!((width, height), (256, 256));

        let listed = AppAssets.list("app").expect("list should succeed");
        assert!(listed.iter().any(|item| item.as_ref() == APP_ICON_ASSET_PATH));
    }

    #[test]
    fn windows_rc_and_ico_define_expected_resource_and_sizes() {
        let rc = include_str!("../assets/todo-txt.rc");
        let expected_line = format!("{WINDOWS_APP_ICON_RESOURCE_ID} ICON \"icon.ico\"");
        assert!(
            rc.lines().any(|line| line.trim() == expected_line),
            "expected '{expected_line}' in assets/todo-txt.rc"
        );

        let ico = include_bytes!("../assets/icon.ico");
        assert!(ico.len() >= 6);
        let reserved = u16::from_le_bytes([ico[0], ico[1]]);
        let icon_type = u16::from_le_bytes([ico[2], ico[3]]);
        let count = u16::from_le_bytes([ico[4], ico[5]]) as usize;
        assert_eq!(reserved, 0);
        assert_eq!(icon_type, 1);
        assert!(count >= 2);
        assert!(ico.len() >= 6 + count * 16);

        let mut sizes = Vec::with_capacity(count);
        for i in 0..count {
            let entry = &ico[6 + i * 16..6 + (i + 1) * 16];
            let w = if entry[0] == 0 { 256 } else { u16::from(entry[0]) };
            let h = if entry[1] == 0 { 256 } else { u16::from(entry[1]) };
            sizes.push((w, h));
        }
        assert!(sizes.contains(&(16, 16)), "icon.ico missing 16x16 entry: {sizes:?}");
        assert!(sizes.contains(&(32, 32)), "icon.ico missing 32x32 entry: {sizes:?}");
        assert!(sizes.contains(&(256, 256)), "icon.ico missing 256x256 entry: {sizes:?}");
    }
}
