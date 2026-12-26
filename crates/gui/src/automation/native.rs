//! Discoverable window text for Win32 tools. No user values or commands
//! cross this boundary. The parent still owns input, focus and rendering.
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::{cell::RefCell, collections::HashMap, ptr::null_mut};
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, WPARAM, POINT, RECT},
    Graphics::Gdi::{ClientToScreen, ValidateRect},
    System::Threading::GetCurrentThreadId,
    System::LibraryLoader::GetModuleHandleW,
    UI::WindowsAndMessaging::*,
};

const CLASS: *const u16 = windows_sys::w!("ShibaAnchor");

unsafe extern "system" fn window(hwnd: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    match message {
        WM_NCHITTEST => HTTRANSPARENT as LRESULT,
        WM_ERASEBKGND => 1,
        WM_PAINT => {
            // SAFETY: this is our own live child window, no drawing region required.
            unsafe { ValidateRect(hwnd, std::ptr::null()) };
            0
        }
        // SAFETY: forward the original message without modifying either parameter.
        _ => unsafe { DefWindowProcW(hwnd, message, w, l) },
    }
}

#[derive(Default)]
struct Registry {
    parent: HWND,
    pending: HashMap<String, Option<(egui::Rect, egui::LayerId)>>,
    children: HashMap<String, (HWND, [i32; 4])>,
}

thread_local! {
    static WINDOWS: RefCell<HashMap<egui::ViewportId, Registry>> = RefCell::default();
}

pub(crate) fn begin(ctx: &egui::Context) {
    let id = ctx.viewport_id();
    WINDOWS.with_borrow_mut(|windows| {
        if id == egui::ViewportId::ROOT {
            // SAFETY: IsWindow accepts a possibly stale handle.
            windows.retain(|_, r| !r.parent.is_null() && unsafe { IsWindow(r.parent) } != 0);
        }
        windows.entry(id).or_default().pending.clear();
    });
}

pub(super) fn record(response: &egui::Response, path: &str) {
    if !response.enabled() {
        return;
    }
    put(&response.ctx, response.interact_rect, response.layer_id, path);
}

pub(super) fn record_area(ui: &egui::Ui, rect: egui::Rect, path: &str) {
    if ui.is_enabled() { put(ui.ctx(), rect, ui.layer_id(), path); }
}

fn put(ctx: &egui::Context, rect: egui::Rect, layer: egui::LayerId, path: &str) {
    let id = ctx.viewport_id();
    WINDOWS.with_borrow_mut(|windows| {
        let Some(r) = windows.get_mut(&id) else { return };
        r.pending.entry(format!("shiba.{path}"))
            .and_modify(|slot| *slot = None)
            .or_insert(Some((rect, layer)));
    });
}

pub(crate) fn publish(ctx: &egui::Context, frame: &eframe::Frame) {
    let Ok(handle) = frame.window_handle() else { return };
    let RawWindowHandle::Win32(win) = handle.as_raw() else { return };
    publish_to(ctx, win.hwnd.get() as HWND);
}

// Immediate eframe viewports have no Frame. Match only top-level windows
// on this UI thread, requiring both the actual title and exact client area.
struct Search {
    title: Vec<u16>,
    rect: [i32; 4],
    found: HWND,
    ambiguous: bool,
}

unsafe extern "system" fn candidate(hwnd: HWND, data: LPARAM) -> i32 {
    // SAFETY: EnumThreadWindows is synchronous and the caller owns Search.
    unsafe {
        let search = &mut *(data as *mut Search);
        let mut origin = POINT::default();
        let mut size = RECT::default();
        if GetClientRect(hwnd, &mut size) == 0 || ClientToScreen(hwnd, &mut origin) == 0 ||
            [origin.x,origin.y,size.right,size.bottom] != search.rect { return 1; }
        let mut text = vec![0u16; search.title.len()+2];
        let len = GetWindowTextW(hwnd, text.as_mut_ptr(), text.len() as i32);
        if len <= 0 || text[..len as usize] != search.title { return 1; }
        search.ambiguous = !search.found.is_null();
        search.found = hwnd;
        1
    }
}

pub(crate) fn publish_detached(ctx: &egui::Context) {
    let info = ctx.input(|i| i.viewport().clone());
    let (Some(rect), Some(title)) = (info.inner_rect, info.title) else { return };
    let px = ctx.pixels_per_point();
    let mut search = Search {
        title: title.encode_utf16().collect(),
        rect: [rect.left(),rect.top(),rect.width(),rect.height()].map(|v| (v*px).round() as i32),
        found: null_mut(), ambiguous: false,
    };
    // SAFETY: the callback borrows search only until enumeration returns.
    unsafe {
        EnumThreadWindows(GetCurrentThreadId(), Some(candidate), (&mut search as *mut Search) as LPARAM);
    }
    if !search.ambiguous && !search.found.is_null() {
        publish_to(ctx, search.found);
    } else {
        let id = ctx.viewport_id();
        WINDOWS.with_borrow_mut(|windows| {
            if let Some(r) = windows.get_mut(&id) { r.clear(); }
        });
    }
}

impl Registry {
    fn clear(&mut self) {
        for (_, (child, _)) in self.children.drain() {
            // SAFETY: never act on handles recycled under a different parent.
            unsafe {
                if !self.parent.is_null() && GetParent(child) == self.parent { DestroyWindow(child); }
            }
        }
    }
}

// winit sets the small window icon. eframe's taskbar update targets the active
// window, which can be a different viewport or absent during background startup.
// Set both sizes on each actual top-level HWND, including detached sessions.
fn set_window_icons(hwnd: HWND) {
    // SAFETY: publish_to receives a live window on this GUI thread. Resource 1
    // is the mug in windows/brossh.rc. LR_SHARED keeps the handles valid for
    // the lifetime of the executable. Do not free them or winit's old handles.
    unsafe {
        let module = GetModuleHandleW(std::ptr::null());
        if module.is_null() {
            return;
        }
        for (kind, width, height) in [
            (ICON_SMALL, SM_CXSMICON, SM_CYSMICON),
            (ICON_BIG, SM_CXICON, SM_CYICON),
        ] {
            let icon = LoadImageW(
                module, 1usize as *const u16, IMAGE_ICON,
                GetSystemMetrics(width), GetSystemMetrics(height), LR_SHARED,
            );
            if !icon.is_null() {
                SendMessageW(hwnd, WM_SETICON, kind as WPARAM, icon as LPARAM);
            }
        }
    }
}

fn publish_to(ctx: &egui::Context, parent: HWND) {
    let px = ctx.pixels_per_point();
    let viewport = ctx.viewport_rect();
    let id = ctx.viewport_id();
    WINDOWS.with_borrow_mut(|windows| {
        let Some(r) = windows.get_mut(&id) else { return };
        // SAFETY: the parent is a live HWND on this thread. Child windows
        // are owned by that parent and automatically destroyed with it.
        unsafe {
            let instance = GetModuleHandleW(std::ptr::null());
            if parent != r.parent {
                r.clear();
                r.parent = parent;
                set_window_icons(parent);
                let class = WNDCLASSW {
                    lpfnWndProc: Some(window),
                    hInstance: instance,
                    lpszClassName: CLASS,
                    ..Default::default()
                };
                RegisterClassW(&class);
            }
            let mut old = std::mem::take(&mut r.children);
            for (name, entry) in r.pending.drain() {
                let Some((rect, layer)) = entry else { continue };
                let rect = rect.intersect(viewport);
                if !rect.is_positive() || ctx.layer_id_at(rect.center()) != Some(layer) {
                    continue;
                }
                let bounds = [rect.left(), rect.top(), rect.width(), rect.height()]
                    .map(|v| (v * px).round() as i32);
                let [x, y, width, height] = bounds;
                let hwnd = if let Some((child, previous)) = old.remove(&name).filter(|(h,_)| GetParent(*h) == parent) {
                    if previous != bounds {
                        SetWindowPos(child, null_mut(), x, y, width, height,
                            SWP_NOACTIVATE | SWP_NOZORDER | SWP_NOREDRAW);
                    }
                    child
                } else {
                    let text: Vec<u16> = name.encode_utf16().chain([0]).collect();
                    CreateWindowExW(WS_EX_TRANSPARENT | WS_EX_NOACTIVATE, CLASS,
                        text.as_ptr(), WS_CHILD | WS_VISIBLE, x, y, width, height,
                        parent, null_mut(), instance, std::ptr::null())
                };
                if !hwnd.is_null() {
                    r.children.insert(name, (hwnd, bounds));
                }
            }
            for (child, _) in old.into_values() {
                if GetParent(child) == parent { DestroyWindow(child); }
            }
        }
    });
}
