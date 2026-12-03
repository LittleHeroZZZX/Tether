use crate::adapters::hub::AdapterHub;
use crate::adapters::types::AppWindowControlling;
use crate::domain::{AgentSession, AgentType, TestActivationGuard, WorkspaceTarget};
use crate::handoff::dispatcher::SessionFocuser;
use async_trait::async_trait;
#[cfg(target_os = "macos")]
use std::collections::VecDeque;
#[cfg(target_os = "macos")]
use std::ffi::{c_char, c_void, CStr, CString};
use std::sync::Arc;
#[cfg(target_os = "macos")]
use std::time::Duration;

// MARK: - CoreFoundation & ApplicationServices FFI (macOS)

#[cfg(target_os = "macos")]
mod macos_ffi {
    use super::*;

    pub type CFTypeRef = *const c_void;
    pub type CFStringRef = *const c_void;
    pub type CFArrayRef = *const c_void;
    pub type CFDictionaryRef = *const c_void;
    pub type CFURLRef = *const c_void;
    pub type CFBooleanRef = *const c_void;
    pub type CFAllocatorRef = *const c_void;
    pub type CFIndex = isize;
    pub type AXUIElementRef = *const c_void;
    pub type AXError = i32;

    pub const K_AX_ERROR_SUCCESS: AXError = 0;
    pub const K_CF_STRING_ENCODING_UTF8: u32 = 0x0800_0100;

    #[link(name = "CoreFoundation", kind = "framework")]
    extern "C" {
        pub static kCFBooleanTrue: CFBooleanRef;
        pub fn CFRelease(cf: CFTypeRef);
        pub fn CFRetain(cf: CFTypeRef) -> CFTypeRef;
        pub fn CFGetTypeID(cf: CFTypeRef) -> usize;
        pub fn CFStringGetTypeID() -> usize;
        pub fn CFURLGetTypeID() -> usize;
        pub fn CFArrayGetTypeID() -> usize;
        pub fn CFStringCreateWithCString(
            alloc: CFAllocatorRef,
            c_str: *const c_char,
            encoding: u32,
        ) -> CFStringRef;
        pub fn CFStringGetCString(
            the_string: CFStringRef,
            buffer: *mut c_char,
            buffer_size: CFIndex,
            encoding: u32,
        ) -> bool;
        pub fn CFStringGetLength(the_string: CFStringRef) -> CFIndex;
        pub fn CFStringGetMaximumSizeForEncoding(length: CFIndex, encoding: u32) -> CFIndex;
        pub fn CFURLGetString(an_url: CFURLRef) -> CFStringRef;
        pub fn CFArrayGetCount(the_array: CFArrayRef) -> CFIndex;
        pub fn CFArrayGetValueAtIndex(the_array: CFArrayRef, idx: CFIndex) -> CFTypeRef;
        pub fn CFDictionaryCreate(
            allocator: CFAllocatorRef,
            keys: *const *const c_void,
            values: *const *const c_void,
            num_values: CFIndex,
            key_callbacks: *const c_void,
            value_callbacks: *const c_void,
        ) -> CFDictionaryRef;
        pub static kCFTypeDictionaryKeyCallBacks: c_void;
        pub static kCFTypeDictionaryValueCallBacks: c_void;
    }

    #[link(name = "ApplicationServices", kind = "framework")]
    extern "C" {
        pub fn AXIsProcessTrusted() -> bool;
        pub fn AXIsProcessTrustedWithOptions(options: CFDictionaryRef) -> bool;
        pub fn AXUIElementCreateApplication(pid: libc::pid_t) -> AXUIElementRef;
        pub fn AXUIElementCopyAttributeValue(
            element: AXUIElementRef,
            attribute: CFStringRef,
            value: *mut CFTypeRef,
        ) -> AXError;
        pub fn AXUIElementSetAttributeValue(
            element: AXUIElementRef,
            attribute: CFStringRef,
            value: CFTypeRef,
        ) -> AXError;
        pub fn AXUIElementPerformAction(element: AXUIElementRef, action: CFStringRef) -> AXError;
    }

    #[link(name = "objc")]
    #[link(name = "AppKit", kind = "framework")]
    extern "C" {
        pub fn objc_getClass(name: *const c_char) -> *mut c_void;
        pub fn sel_registerName(name: *const c_char) -> *mut c_void;
        pub fn objc_msgSend();
        pub fn objc_autoreleasePoolPush() -> *mut c_void;
        pub fn objc_autoreleasePoolPop(pool: *mut c_void);
    }

    pub struct OwnedCF(pub CFTypeRef);

    impl OwnedCF {
        pub unsafe fn from_create(ptr: CFTypeRef) -> Option<Self> {
            if ptr.is_null() {
                None
            } else {
                Some(Self(ptr))
            }
        }

        pub unsafe fn retain(ptr: CFTypeRef) -> Option<Self> {
            if ptr.is_null() {
                None
            } else {
                CFRetain(ptr);
                Some(Self(ptr))
            }
        }
    }

    impl Drop for OwnedCF {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe { CFRelease(self.0) };
            }
        }
    }

    pub fn cf_string(s: &str) -> Option<OwnedCF> {
        let cstr = CString::new(s).ok()?;
        unsafe {
            OwnedCF::from_create(CFStringCreateWithCString(
                std::ptr::null(),
                cstr.as_ptr(),
                K_CF_STRING_ENCODING_UTF8,
            ))
        }
    }

    pub unsafe fn cf_string_to_rust(cf: CFStringRef) -> Option<String> {
        if cf.is_null() || CFGetTypeID(cf) != CFStringGetTypeID() {
            return None;
        }
        let len = CFStringGetLength(cf);
        let max_size = CFStringGetMaximumSizeForEncoding(len, K_CF_STRING_ENCODING_UTF8) + 1;
        let mut buf = vec![0u8; max_size.max(1) as usize];
        if CFStringGetCString(
            cf,
            buf.as_mut_ptr() as *mut c_char,
            buf.len() as CFIndex,
            K_CF_STRING_ENCODING_UTF8,
        ) {
            let cstr = CStr::from_ptr(buf.as_ptr() as *const c_char);
            Some(cstr.to_string_lossy().into_owned())
        } else {
            None
        }
    }

    pub unsafe fn cf_url_or_string_to_rust(cf: CFTypeRef) -> Option<String> {
        if cf.is_null() {
            return None;
        }
        let tid = CFGetTypeID(cf);
        if tid == CFStringGetTypeID() {
            return cf_string_to_rust(cf);
        }
        if tid == CFURLGetTypeID() {
            let sref = CFURLGetString(cf);
            return cf_string_to_rust(sref);
        }
        None
    }

    pub unsafe fn ax_copy_attr(elem: AXUIElementRef, attr: &str) -> Option<OwnedCF> {
        let attr_cf = cf_string(attr)?;
        let mut val: CFTypeRef = std::ptr::null();
        let err = AXUIElementCopyAttributeValue(elem, attr_cf.0, &mut val);
        if err == K_AX_ERROR_SUCCESS && !val.is_null() {
            OwnedCF::from_create(val)
        } else {
            None
        }
    }

    pub unsafe fn ax_set_bool_true(elem: AXUIElementRef, attr: &str) -> bool {
        let Some(attr_cf) = cf_string(attr) else {
            return false;
        };
        AXUIElementSetAttributeValue(elem, attr_cf.0, kCFBooleanTrue) == K_AX_ERROR_SUCCESS
    }

    pub unsafe fn ax_perform_action(elem: AXUIElementRef, action: &str) -> bool {
        let Some(act_cf) = cf_string(action) else {
            return false;
        };
        AXUIElementPerformAction(elem, act_cf.0) == K_AX_ERROR_SUCCESS
    }

    pub unsafe fn ax_copy_children_array(elem: AXUIElementRef, attr: &str) -> Vec<OwnedCF> {
        let Some(arr) = ax_copy_attr(elem, attr) else {
            return Vec::new();
        };
        if CFGetTypeID(arr.0) != CFArrayGetTypeID() {
            return Vec::new();
        }
        let count = CFArrayGetCount(arr.0);
        let mut out = Vec::with_capacity(count.max(0) as usize);
        for i in 0..count {
            let item = CFArrayGetValueAtIndex(arr.0, i);
            if let Some(retained) = OwnedCF::retain(item) {
                out.push(retained);
            }
        }
        out
    }

    pub fn prompt_ax_trust_if_needed() {
        unsafe {
            if let Some(key) = cf_string("AXTrustedCheckOptionPrompt") {
                let keys = [key.0];
                let vals = [kCFBooleanTrue];
                let dict = CFDictionaryCreate(
                    std::ptr::null(),
                    keys.as_ptr(),
                    vals.as_ptr(),
                    1,
                    &kCFTypeDictionaryKeyCallBacks as *const c_void,
                    &kCFTypeDictionaryValueCallBacks as *const c_void,
                );
                if !dict.is_null() {
                    let _ = AXIsProcessTrustedWithOptions(dict);
                    CFRelease(dict);
                }
            }
        }
    }

    // Objective-C helpers for NSWorkspace / NSRunningApplication
    unsafe fn sel(name: &str) -> *mut c_void {
        let c = CString::new(name).unwrap();
        sel_registerName(c.as_ptr())
    }

    unsafe fn cls(name: &str) -> *mut c_void {
        let c = CString::new(name).unwrap();
        objc_getClass(c.as_ptr())
    }

    unsafe fn msg0_ptr(obj: *mut c_void, s: *mut c_void) -> *mut c_void {
        let f: extern "C" fn(*mut c_void, *mut c_void) -> *mut c_void =
            std::mem::transmute(objc_msgSend as *const ());
        f(obj, s)
    }

    unsafe fn msg0_i32(obj: *mut c_void, s: *mut c_void) -> i32 {
        let f: extern "C" fn(*mut c_void, *mut c_void) -> i32 =
            std::mem::transmute(objc_msgSend as *const ());
        f(obj, s)
    }

    unsafe fn msg0_bool(obj: *mut c_void, s: *mut c_void) -> bool {
        let f: extern "C" fn(*mut c_void, *mut c_void) -> i8 =
            std::mem::transmute(objc_msgSend as *const ());
        f(obj, s) != 0
    }

    unsafe fn msg0_usize(obj: *mut c_void, s: *mut c_void) -> usize {
        let f: extern "C" fn(*mut c_void, *mut c_void) -> usize =
            std::mem::transmute(objc_msgSend as *const ());
        f(obj, s)
    }

    unsafe fn msg1_usize_ptr(obj: *mut c_void, s: *mut c_void, idx: usize) -> *mut c_void {
        let f: extern "C" fn(*mut c_void, *mut c_void, usize) -> *mut c_void =
            std::mem::transmute(objc_msgSend as *const ());
        f(obj, s, idx)
    }

    unsafe fn msg1_usize_bool(obj: *mut c_void, s: *mut c_void, arg: usize) -> bool {
        let f: extern "C" fn(*mut c_void, *mut c_void, usize) -> i8 =
            std::mem::transmute(objc_msgSend as *const ());
        f(obj, s, arg) != 0
    }

    unsafe fn nsstring_to_rust(ns_str: *mut c_void) -> Option<String> {
        if ns_str.is_null() {
            return None;
        }
        let utf8_sel = sel("UTF8String");
        let f: extern "C" fn(*mut c_void, *mut c_void) -> *const c_char =
            std::mem::transmute(objc_msgSend as *const ());
        let ptr = f(ns_str, utf8_sel);
        if ptr.is_null() {
            None
        } else {
            Some(CStr::from_ptr(ptr).to_string_lossy().into_owned())
        }
    }

    #[derive(Debug, Clone)]
    pub struct RunningAppInfo {
        pub pid: libc::pid_t,
        pub bundle_id: String,
        pub localized_name: String,
        pub bundle_url_name: String,
    }

    pub fn list_running_apps() -> Vec<RunningAppInfo> {
        unsafe {
            let pool = objc_autoreleasePoolPush();
            let mut result = Vec::new();
            let ws_cls = cls("NSWorkspace");
            if !ws_cls.is_null() {
                let ws = msg0_ptr(ws_cls, sel("sharedWorkspace"));
                if !ws.is_null() {
                    let apps = msg0_ptr(ws, sel("runningApplications"));
                    if !apps.is_null() {
                        let count = msg0_usize(apps, sel("count"));
                        let obj_at_idx = sel("objectAtIndex:");
                        let is_term_sel = sel("isTerminated");
                        let pid_sel = sel("processIdentifier");
                        let bid_sel = sel("bundleIdentifier");
                        let name_sel = sel("localizedName");
                        let url_sel = sel("bundleURL");
                        let last_path_sel = sel("lastPathComponent");

                        for i in 0..count {
                            let app = msg1_usize_ptr(apps, obj_at_idx, i);
                            if app.is_null() || msg0_bool(app, is_term_sel) {
                                continue;
                            }
                            let pid = msg0_i32(app, pid_sel);
                            let bundle_id =
                                nsstring_to_rust(msg0_ptr(app, bid_sel)).unwrap_or_default();
                            let localized_name =
                                nsstring_to_rust(msg0_ptr(app, name_sel)).unwrap_or_default();
                            let url = msg0_ptr(app, url_sel);
                            let bundle_url_name = if !url.is_null() {
                                let last = nsstring_to_rust(msg0_ptr(url, last_path_sel))
                                    .unwrap_or_default();
                                last.strip_suffix(".app").unwrap_or(&last).to_string()
                            } else {
                                String::new()
                            };
                            result.push(RunningAppInfo {
                                pid,
                                bundle_id,
                                localized_name,
                                bundle_url_name,
                            });
                        }
                    }
                }
            }
            objc_autoreleasePoolPop(pool);
            result
        }
    }

    pub fn frontmost_app_info() -> Option<(String, String)> {
        unsafe {
            let pool = objc_autoreleasePoolPush();
            let ws_cls = cls("NSWorkspace");
            let out = if !ws_cls.is_null() {
                let ws = msg0_ptr(ws_cls, sel("sharedWorkspace"));
                if !ws.is_null() {
                    let front = msg0_ptr(ws, sel("frontmostApplication"));
                    if !front.is_null() {
                        let bid =
                            nsstring_to_rust(msg0_ptr(front, sel("bundleIdentifier"))).unwrap_or_default();
                        let name =
                            nsstring_to_rust(msg0_ptr(front, sel("localizedName"))).unwrap_or_default();
                        Some((bid, name))
                    } else {
                        None
                    }
                } else {
                    None
                }
            } else {
                None
            };
            objc_autoreleasePoolPop(pool);
            out
        }
    }

    pub fn activate_app_by_pid(pid: libc::pid_t) -> bool {
        unsafe {
            let pool = objc_autoreleasePoolPush();
            let app_cls = cls("NSRunningApplication");
            let activated = if !app_cls.is_null() {
                let f: extern "C" fn(*mut c_void, *mut c_void, i32) -> *mut c_void =
                    std::mem::transmute(objc_msgSend as *const ());
                let app = f(app_cls, sel("runningApplicationWithProcessIdentifier:"), pid);
                if !app.is_null() {
                    // NSApplicationActivateAllWindows = 1 << 0 (1), NSApplicationActivateIgnoringOtherApps = 1 << 1 (2)
                    msg1_usize_bool(app, sel("activateWithOptions:"), 1)
                } else {
                    false
                }
            } else {
                false
            };
            objc_autoreleasePoolPop(pool);
            activated
        }
    }

    pub fn find_running_app(
        bundle_identifier: Option<&str>,
        name_hints: &[String],
    ) -> Option<RunningAppInfo> {
        let apps = list_running_apps();
        if let Some(bid) = bundle_identifier.filter(|s| !s.is_empty()) {
            if let Some(found) = apps.iter().find(|a| a.bundle_id == bid) {
                return Some(found.clone());
            }
        }
        let lower_hints: Vec<String> = name_hints
            .iter()
            .map(|h| h.trim().to_ascii_lowercase())
            .filter(|h| !h.is_empty())
            .collect();
        if lower_hints.is_empty() {
            return None;
        }
        for app in apps {
            let b = app.bundle_id.to_ascii_lowercase();
            let l = app.localized_name.to_ascii_lowercase();
            let u = app.bundle_url_name.to_ascii_lowercase();
            if lower_hints
                .iter()
                .any(|h| b.contains(h) || l.contains(h) || u.contains(h))
            {
                return Some(app);
            }
        }
        None
    }

    pub fn raise_ax_window(pid: libc::pid_t, candidates: &[String]) -> bool {
        unsafe {
            let Some(app_elem) = OwnedCF::from_create(AXUIElementCreateApplication(pid)) else {
                return false;
            };
            let windows = ax_copy_children_array(app_elem.0, "AXWindows");
            if windows.is_empty() {
                return false;
            }
            if candidates.is_empty() {
                let first = &windows[0];
                let _ = ax_set_bool_true(first.0, "AXMain");
                return ax_perform_action(first.0, "AXRaise");
            }
            for win in &windows {
                let Some(title_cf) = ax_copy_attr(win.0, "AXTitle") else {
                    continue;
                };
                let Some(title) = cf_string_to_rust(title_cf.0) else {
                    continue;
                };
                if title.is_empty() {
                    continue;
                }
                let lower_title = title.to_ascii_lowercase();
                if candidates
                    .iter()
                    .any(|c| lower_title.contains(&c.to_ascii_lowercase()))
                {
                    let _ = ax_set_bool_true(win.0, "AXMain");
                    return ax_perform_action(win.0, "AXRaise");
                }
            }
            false
        }
    }

    pub fn find_ax_conversation_link(
        app_elem: AXUIElementRef,
        url_path_suffixes: &[String],
        title_candidates: &[String],
        allow_sidebar_toggle: bool,
        allow_title_fallback: bool,
    ) -> Option<(OwnedCF, OwnedCF)> {
        unsafe {
            let windows = ax_copy_children_array(app_elem, "AXWindows");
            if windows.is_empty() {
                return None;
            }
            let mut title_match_fallback: Option<(OwnedCF, OwnedCF)> = None;
            let mut saw_any_conv_link = false;
            let mut sidebar_toggle_btn: Option<OwnedCF> = None;

            for win in windows {
                let mut visited = 0usize;
                let mut queue: VecDeque<(OwnedCF, usize)> = VecDeque::new();
                if let Some(w_clone) = OwnedCF::retain(win.0) {
                    queue.push_back((w_clone, 0));
                }

                while let Some((node, depth)) = queue.pop_front() {
                    if visited >= 16_000 {
                        break;
                    }
                    visited += 1;

                    let role = ax_copy_attr(node.0, "AXRole")
                        .and_then(|r| cf_string_to_rust(r.0))
                        .unwrap_or_default();

                    if role == "AXLink" {
                        let url_str = ax_copy_attr(node.0, "AXURL")
                            .and_then(|u| cf_url_or_string_to_rust(u.0))
                            .unwrap_or_default()
                            .to_ascii_lowercase();

                        if url_str.contains("/c/") {
                            saw_any_conv_link = true;
                        }

                        // Priority 1: exact conversation ID in URL path (/c/<id>)
                        if !url_str.is_empty()
                            && url_path_suffixes.iter().any(|suffix| {
                                url_str.ends_with(suffix)
                                    || url_str.contains(&format!("{suffix}?"))
                                    || url_str.contains(&format!("{suffix}#"))
                            })
                        {
                            if let (Some(w_ret), Some(n_ret)) =
                                (OwnedCF::retain(win.0), OwnedCF::retain(node.0))
                            {
                                return Some((w_ret, n_ret));
                            }
                        }

                        // Priority 2: exact title match ONLY when allowed (never hijack an
                        // explicit `/c/<id>` lookup onto a different parent/sibling conversation).
                        if allow_title_fallback
                            && title_match_fallback.is_none()
                            && url_str.contains("/c/")
                            && !title_candidates.is_empty()
                        {
                            let desc = ax_copy_attr(node.0, "AXDescription")
                                .and_then(|v| cf_string_to_rust(v.0));
                            let title = ax_copy_attr(node.0, "AXTitle")
                                .and_then(|v| cf_string_to_rust(v.0));
                            let label = [desc, title]
                                .into_iter()
                                .flatten()
                                .map(|s| s.trim().to_string())
                                .find(|s| !s.is_empty())
                                .unwrap_or_default();
                            if !label.is_empty() {
                                let lower_lbl = label.to_ascii_lowercase();
                                if title_candidates.iter().any(|c| {
                                    let lc = c.to_ascii_lowercase();
                                    lower_lbl == lc
                                }) {
                                    if let (Some(w_ret), Some(n_ret)) =
                                        (OwnedCF::retain(win.0), OwnedCF::retain(node.0))
                                    {
                                        title_match_fallback = Some((w_ret, n_ret));
                                    }
                                }
                            }
                        }
                    } else if role == "AXButton" && sidebar_toggle_btn.is_none() {
                        let desc = ax_copy_attr(node.0, "AXDescription")
                            .and_then(|v| cf_string_to_rust(v.0));
                        let title = ax_copy_attr(node.0, "AXTitle")
                            .and_then(|v| cf_string_to_rust(v.0));
                        let label = [desc, title]
                            .into_iter()
                            .flatten()
                            .map(|s| s.trim().to_string())
                            .find(|s| !s.is_empty())
                            .unwrap_or_default();
                        if label == "切换侧边栏" || label.eq_ignore_ascii_case("Toggle Sidebar") {
                            sidebar_toggle_btn = OwnedCF::retain(node.0);
                        }
                    }

                    if depth < 32 {
                        let kids = ax_copy_children_array(node.0, "AXChildren");
                        for kid in kids {
                            queue.push_back((kid, depth + 1));
                        }
                    }
                }
            }

            if allow_title_fallback && title_match_fallback.is_some() {
                return title_match_fallback;
            }
            if allow_sidebar_toggle && !saw_any_conv_link {
                if let Some(toggle) = sidebar_toggle_btn {
                    let _ = ax_perform_action(toggle.0, "AXPress");
                }
            }
            None
        }
    }
}

#[cfg(windows)]
mod windows_ffi {
    use std::path::Path;
    use windows_sys::Win32::Foundation::{CloseHandle, HWND, LPARAM};
    use windows_sys::Win32::System::Threading::{
        AttachThreadInput, GetCurrentThreadId, OpenProcess, QueryFullProcessImageNameW,
        PROCESS_QUERY_LIMITED_INFORMATION,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        AllowSetForegroundWindow, BringWindowToTop, EnumWindows, GetForegroundWindow,
        GetWindowTextLengthW, GetWindowTextW, GetWindowThreadProcessId, IsIconic,
        IsWindowVisible, SetForegroundWindow, ShowWindow, ASFW_ANY, SW_RESTORE,
    };

    fn process_exe_basename(pid: u32) -> Option<String> {
        if pid == 0 {
            return None;
        }
        unsafe {
            let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if handle.is_null() {
                return None;
            }
            let mut buf = [0u16; 1024];
            let mut size = buf.len() as u32;
            let ok = QueryFullProcessImageNameW(handle, 0, buf.as_mut_ptr(), &mut size);
            CloseHandle(handle);
            if ok == 0 || size == 0 {
                return None;
            }
            let full = String::from_utf16_lossy(&buf[..size as usize]);
            Path::new(&full)
                .file_name()
                .and_then(|n| n.to_str())
                .map(|s| s.to_ascii_lowercase())
        }
    }

    fn window_title(hwnd: HWND) -> String {
        unsafe {
            let len = GetWindowTextLengthW(hwnd);
            if len <= 0 {
                return String::new();
            }
            let mut buf = vec![0u16; (len as usize) + 1];
            let copied = GetWindowTextW(hwnd, buf.as_mut_ptr(), buf.len() as i32);
            if copied <= 0 {
                return String::new();
            }
            String::from_utf16_lossy(&buf[..copied as usize])
        }
    }

    pub fn frontmost_process_name() -> Option<String> {
        unsafe {
            let hwnd = GetForegroundWindow();
            if hwnd.is_null() {
                return None;
            }
            let mut pid: u32 = 0;
            GetWindowThreadProcessId(hwnd, &mut pid);
            process_exe_basename(pid)
        }
    }

    struct EnumCollector {
        lower_hints: Vec<String>,
        matches: Vec<(HWND, String)>,
    }

    unsafe extern "system" fn enum_windows_proc(hwnd: HWND, lparam: LPARAM) -> i32 {
        if IsWindowVisible(hwnd) == 0 {
            return 1;
        }
        let collector = &mut *(lparam as *mut EnumCollector);
        let title = window_title(hwnd);
        if title.trim().is_empty() {
            return 1;
        }
        let mut pid: u32 = 0;
        GetWindowThreadProcessId(hwnd, &mut pid);
        let exe_name = process_exe_basename(pid).unwrap_or_default();
        let exe_stem = exe_name.strip_suffix(".exe").unwrap_or(&exe_name);
        let lower_title = title.to_ascii_lowercase();

        let matched = collector.lower_hints.iter().any(|h| {
            (!exe_stem.is_empty() && exe_stem.contains(h))
                || (!exe_name.is_empty() && exe_name.contains(h))
                || lower_title.contains(h)
        });
        if matched {
            collector.matches.push((hwnd, title));
        }
        1
    }

    fn find_matching_windows(name_hints: &[String]) -> Vec<(HWND, String)> {
        let lower_hints: Vec<String> = name_hints
            .iter()
            .map(|h| h.trim().to_ascii_lowercase())
            .filter(|h| !h.is_empty())
            .collect();
        if lower_hints.is_empty() {
            return Vec::new();
        }
        let mut collector = EnumCollector {
            lower_hints,
            matches: Vec::new(),
        };
        unsafe {
            EnumWindows(
                Some(enum_windows_proc),
                &mut collector as *mut EnumCollector as LPARAM,
            );
        }
        collector.matches
    }

    fn focus_hwnd(hwnd: HWND) -> bool {
        unsafe {
            if IsIconic(hwnd) != 0 {
                ShowWindow(hwnd, SW_RESTORE);
            }
            let _ = AllowSetForegroundWindow(ASFW_ANY);
            let fg_hwnd = GetForegroundWindow();
            let cur_tid = GetCurrentThreadId();
            let fg_tid = if !fg_hwnd.is_null() {
                GetWindowThreadProcessId(fg_hwnd, std::ptr::null_mut())
            } else {
                0
            };
            let target_tid = GetWindowThreadProcessId(hwnd, std::ptr::null_mut());

            let attached_fg = fg_tid != 0 && fg_tid != cur_tid && AttachThreadInput(cur_tid, fg_tid, 1) != 0;
            let attached_target =
                target_tid != 0 && target_tid != cur_tid && AttachThreadInput(cur_tid, target_tid, 1) != 0;

            let _ = BringWindowToTop(hwnd);
            let focused = SetForegroundWindow(hwnd) != 0;

            if attached_target {
                let _ = AttachThreadInput(cur_tid, target_tid, 0);
            }
            if attached_fg {
                let _ = AttachThreadInput(cur_tid, fg_tid, 0);
            }
            focused
        }
    }

    pub fn activate_by_hints(name_hints: &[String]) -> bool {
        let windows = find_matching_windows(name_hints);
        let Some((hwnd, _)) = windows.first() else {
            return false;
        };
        focus_hwnd(*hwnd)
    }

    pub fn raise_by_title(name_hints: &[String], title_candidates: &[String]) -> bool {
        let windows = find_matching_windows(name_hints);
        if windows.is_empty() {
            return false;
        }
        if !title_candidates.is_empty() {
            let lower_cands: Vec<String> = title_candidates
                .iter()
                .map(|c| c.trim().to_ascii_lowercase())
                .filter(|c| !c.is_empty())
                .collect();
            for (hwnd, title) in &windows {
                let lt = title.to_ascii_lowercase();
                if lower_cands.iter().any(|c| lt.contains(c)) {
                    return focus_hwnd(*hwnd);
                }
            }
        }
        focus_hwnd(windows[0].0)
    }
}

pub fn is_agent_app_frontmost(agent_type: AgentType) -> bool {
    #[cfg(target_os = "macos")]
    {
        if let Some((bid, name)) = macos_ffi::frontmost_app_info() {
            let b = bid.to_ascii_lowercase();
            let n = name.to_ascii_lowercase();
            return match agent_type {
                AgentType::Codex => b.contains("codex") || n.contains("codex"),
                AgentType::Antigravity => b.contains("antigravity") || n.contains("antigravity"),
            };
        }
        false
    }
    #[cfg(windows)]
    {
        if let Some(exe) = windows_ffi::frontmost_process_name() {
            return match agent_type {
                AgentType::Codex => exe.contains("codex"),
                AgentType::Antigravity => exe.contains("antigravity"),
            };
        }
        false
    }
    #[cfg(all(not(target_os = "macos"), not(windows)))]
    {
        let _ = agent_type;
        false
    }
}

pub struct MacOsAppWindowController {
    enable_applescript_fallback: bool,
    is_activation_suppressed: Arc<dyn Fn() -> bool + Send + Sync>,
}

impl Default for MacOsAppWindowController {
    fn default() -> Self {
        Self::new(true)
    }
}

impl MacOsAppWindowController {
    pub fn new(enable_applescript_fallback: bool) -> Self {
        Self {
            enable_applescript_fallback,
            is_activation_suppressed: Arc::new(TestActivationGuard::is_suppressed),
        }
    }

    pub fn with_suppression<F>(enable_applescript_fallback: bool, suppressed: F) -> Self
    where
        F: Fn() -> bool + Send + Sync + 'static,
    {
        Self {
            enable_applescript_fallback,
            is_activation_suppressed: Arc::new(suppressed),
        }
    }

    #[cfg(target_os = "macos")]
    async fn raise_window_via_applescript(process_name: &str, candidates: &[String]) -> bool {
        let esc = |s: &str| {
            s.replace('\\', "\\\\")
                .replace('"', "\\\"")
                .replace(['\n', '\r'], " ")
        };
        let escaped_proc = esc(process_name);
        let checks: Vec<String> = candidates
            .iter()
            .map(|c| format!("winTitle contains \"{}\"", esc(c)))
            .collect();
        if checks.is_empty() {
            return false;
        }
        let check_expr = checks.join(" or ");
        let script = format!(
            "tell application \"System Events\"\n\
             if exists process \"{escaped_proc}\" then\n\
                 tell process \"{escaped_proc}\"\n\
                     repeat with w in windows\n\
                         set winTitle to name of w as text\n\
                         if {check_expr} then\n\
                             perform action \"AXRaise\" of w\n\
                             set frontmost to true\n\
                             return true\n\
                         end if\n\
                     end repeat\n\
                 end tell\n\
             end if\n\
             end tell\n\
             return false"
        );
        let output = tokio::process::Command::new("/usr/bin/osascript")
            .arg("-e")
            .arg(&script)
            .stdin(std::process::Stdio::null())
            .output()
            .await;
        match output {
            Ok(out) if out.status.success() => {
                String::from_utf8_lossy(&out.stdout).trim() == "true"
            }
            _ => false,
        }
    }
}

#[async_trait]
impl AppWindowControlling for MacOsAppWindowController {
    async fn activate_application(
        &self,
        bundle_identifier: Option<&str>,
        name_hints: &[String],
    ) -> bool {
        if (self.is_activation_suppressed)() {
            return true;
        }
        #[cfg(target_os = "macos")]
        {
            let Some(app) = macos_ffi::find_running_app(bundle_identifier, name_hints) else {
                return false;
            };
            macos_ffi::activate_app_by_pid(app.pid)
        }
        #[cfg(windows)]
        {
            let _ = bundle_identifier;
            let hints = name_hints.to_vec();
            tokio::task::spawn_blocking(move || windows_ffi::activate_by_hints(&hints))
                .await
                .unwrap_or(false)
        }
        #[cfg(all(not(target_os = "macos"), not(windows)))]
        {
            let _ = (bundle_identifier, name_hints);
            false
        }
    }

    async fn raise_window(
        &self,
        bundle_identifier: Option<&str>,
        name_hints: &[String],
        title_matching_any: &[String],
    ) -> bool {
        let normalized: Vec<String> = title_matching_any
            .iter()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();

        if (self.is_activation_suppressed)() {
            return true;
        }

        #[cfg(target_os = "macos")]
        {
            let Some(app) = macos_ffi::find_running_app(bundle_identifier, name_hints) else {
                return false;
            };
            let activated = macos_ffi::activate_app_by_pid(app.pid);
            if unsafe { macos_ffi::AXIsProcessTrusted() }
                && macos_ffi::raise_ax_window(app.pid, &normalized)
            {
                return true;
            }
            if self.enable_applescript_fallback && !normalized.is_empty() {
                let proc_name = if !app.localized_name.is_empty() {
                    app.localized_name.as_str()
                } else {
                    name_hints.first().map(String::as_str).unwrap_or("")
                };
                if !proc_name.is_empty()
                    && Self::raise_window_via_applescript(proc_name, &normalized).await
                {
                    return true;
                }
            }
            activated
        }
        #[cfg(windows)]
        {
            let _ = (bundle_identifier, self.enable_applescript_fallback);
            let hints = name_hints.to_vec();
            tokio::task::spawn_blocking(move || windows_ffi::raise_by_title(&hints, &normalized))
                .await
                .unwrap_or(false)
        }
        #[cfg(all(not(target_os = "macos"), not(windows)))]
        {
            let _ = (bundle_identifier, name_hints, normalized);
            false
        }
    }

    async fn focus_conversation_link(
        &self,
        bundle_identifier: Option<&str>,
        name_hints: &[String],
        url_path_suffixes: &[String],
        title_candidates: &[String],
    ) -> bool {
        let norm_suffixes: Vec<String> = url_path_suffixes
            .iter()
            .map(|s| s.trim().to_ascii_lowercase())
            .filter(|s| !s.is_empty())
            .collect();
        let norm_titles: Vec<String> = title_candidates
            .iter()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();
        if norm_suffixes.is_empty() && norm_titles.is_empty() {
            return false;
        }
        if (self.is_activation_suppressed)() {
            return false;
        }

        #[cfg(target_os = "macos")]
        {
            if !unsafe { macos_ffi::AXIsProcessTrusted() } {
                macos_ffi::prompt_ax_trust_if_needed();
                return false;
            }
            let Some(app) = macos_ffi::find_running_app(bundle_identifier, name_hints) else {
                return false;
            };
            let pid = app.pid;
            // Enable Chromium/Electron accessibility tree so sidebar conversation AXLinks are exposed.
            unsafe {
                if let Some(app_elem) =
                    macos_ffi::OwnedCF::from_create(macos_ffi::AXUIElementCreateApplication(pid))
                {
                    let _ = macos_ffi::ax_set_bool_true(app_elem.0, "AXManualAccessibility");
                }
            }

            for attempt in 0..4 {
                let found_and_pressed = {
                    let app_elem = unsafe {
                        macos_ffi::OwnedCF::from_create(macos_ffi::AXUIElementCreateApplication(pid))
                    };
                    if let Some(app_elem) = app_elem {
                        let allow_title_fallback = norm_suffixes.is_empty();
                        if let Some((win, link)) = macos_ffi::find_ax_conversation_link(
                            app_elem.0,
                            &norm_suffixes,
                            &norm_titles,
                            attempt == 1,
                            allow_title_fallback,
                        ) {
                            let activated = macos_ffi::activate_app_by_pid(pid);
                            let press_ok = unsafe {
                                let _ = macos_ffi::ax_set_bool_true(win.0, "AXMain");
                                let _ = macos_ffi::ax_perform_action(win.0, "AXRaise");
                                macos_ffi::ax_perform_action(link.0, "AXPress")
                            };
                            press_ok || activated
                        } else {
                            false
                        }
                    } else {
                        false
                    }
                };
                if found_and_pressed {
                    return true;
                }
                if attempt < 3 {
                    tokio::time::sleep(Duration::from_millis(220)).await;
                }
            }
            false
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = (bundle_identifier, name_hints);
            false
        }
    }
}

pub struct WindowFocuser {
    adapter_hub: Arc<AdapterHub>,
}

impl WindowFocuser {
    pub fn new(adapter_hub: Arc<AdapterHub>) -> Self {
        Self { adapter_hub }
    }
}

#[async_trait]
impl SessionFocuser for WindowFocuser {
    async fn focus(&self, session: &AgentSession, target: Option<&WorkspaceTarget>) -> bool {
        self.adapter_hub.focus_session(session, target).await
    }
}
