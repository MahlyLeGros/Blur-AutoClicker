//! Records mouse and keyboard input on a dedicated thread.
//!
//! Two sources run side by side:
//! - low-level hooks for clicks, wheel, keys and the cursor position;
//! - Raw Input for mouse movement, which still reports motion when a game
//!   hides or locks the cursor, and for keys, kept aside and used only when
//!   the keyboard hook saw no key at all (some setups never call it).
//!
//! Input injected by this app (AUTOCLICKER_EXTRA_INFO) is ignored, and so is
//! raw input with no physical device behind it.

use super::model::{Macro, MacroEvent, MacroEventKind, MouseButton, RecordingBuffer};
use crate::engine::AUTOCLICKER_EXTRA_INFO;
use crate::error::poisoned_inner;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Mutex};
use std::thread::JoinHandle;
use std::time::Instant;
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Threading::GetCurrentThreadId;
use windows_sys::Win32::UI::Input::{
    GetRawInputData, RegisterRawInputDevices, HRAWINPUT, RAWINPUT, RAWINPUTDEVICE, RAWINPUTHEADER,
    RIDEV_INPUTSINK, RIDEV_REMOVE, RID_INPUT, RIM_TYPEKEYBOARD, RIM_TYPEMOUSE,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW,
    PostThreadMessageW, RegisterClassW, SetWindowsHookExW, TranslateMessage, UnhookWindowsHookEx,
    HHOOK, HWND_MESSAGE, KBDLLHOOKSTRUCT, LLKHF_EXTENDED, MSG, MSLLHOOKSTRUCT, WH_KEYBOARD_LL,
    WH_MOUSE_LL, WM_INPUT, WM_KEYDOWN, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MBUTTONDOWN, WM_MBUTTONUP,
    WM_MOUSEHWHEEL, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_QUIT, WM_RBUTTONDOWN, WM_RBUTTONUP,
    WM_SYSKEYDOWN, WM_XBUTTONDOWN, WM_XBUTTONUP, WNDCLASSW,
};

/// RAWMOUSE.usFlags bit: the device reports absolute positions (tablets,
/// remote desktop). Those are left to the low-level hook.
const MOUSE_MOVE_ABSOLUTE_FLAG: u16 = 0x01;

struct Session {
    start: Instant,
    start_pos: Option<(i32, i32)>,
    buffer: RecordingBuffer,
    /// Keys from the keyboard hook.
    hook_keys: usize,
    /// Keys from Raw Input, merged in only if the hook saw none.
    raw_keys: Vec<MacroEvent>,
}

static SESSION: Mutex<Option<Session>> = Mutex::new(None);
static ACTIVE: AtomicBool = AtomicBool::new(false);

fn push(kind: MacroEventKind) {
    let mut guard = SESSION.lock().unwrap_or_else(poisoned_inner);
    if let Some(s) = guard.as_mut() {
        let t = s.start.elapsed().as_micros() as u64;
        if matches!(kind, MacroEventKind::Key { .. }) {
            s.hook_keys += 1;
        }
        s.buffer.push(MacroEvent { t, kind });
    }
}

fn push_raw_key(kind: MacroEventKind) {
    let mut guard = SESSION.lock().unwrap_or_else(poisoned_inner);
    if let Some(s) = guard.as_mut() {
        let t = s.start.elapsed().as_micros() as u64;
        if s.raw_keys.len() < super::model::MAX_EVENTS {
            s.raw_keys.push(MacroEvent { t, kind });
        }
    }
}

// RAWKEYBOARD.Flags bits.
const RI_KEY_BREAK: u16 = 0x01;
const RI_KEY_E0: u16 = 0x02;
const RI_KEY_E1: u16 = 0x04;

/// Raw Input reports Shift, Ctrl and Alt without their side; the hook (and
/// hotkey matching) use the left/right codes.
fn sided_vk(vk: u16, scan: u16, e0: bool) -> u16 {
    match vk {
        0x10 if scan == 0x36 => 0xA1,
        0x10 => 0xA0,
        0x11 if e0 => 0xA3,
        0x11 => 0xA2,
        0x12 if e0 => 0xA5,
        0x12 => 0xA4,
        _ => vk,
    }
}

pub fn event_count() -> usize {
    SESSION
        .lock()
        .unwrap_or_else(poisoned_inner)
        .as_ref()
        .map_or(0, |s| s.buffer.len())
}

unsafe extern "system" fn mouse_proc(code: i32, w: WPARAM, l: LPARAM) -> LRESULT {
    if code >= 0 {
        let m = &*(l as *const MSLLHOOKSTRUCT);
        if m.dwExtraInfo != AUTOCLICKER_EXTRA_INFO {
            let xbutton = || {
                if ((m.mouseData >> 16) & 0xFFFF) == 1 {
                    MouseButton::X1
                } else {
                    MouseButton::X2
                }
            };
            let kind = match w as u32 {
                WM_MOUSEMOVE => Some(MacroEventKind::MoveAbs {
                    x: m.pt.x,
                    y: m.pt.y,
                }),
                WM_LBUTTONDOWN => Some(btn(MouseButton::Left, true)),
                WM_LBUTTONUP => Some(btn(MouseButton::Left, false)),
                WM_RBUTTONDOWN => Some(btn(MouseButton::Right, true)),
                WM_RBUTTONUP => Some(btn(MouseButton::Right, false)),
                WM_MBUTTONDOWN => Some(btn(MouseButton::Middle, true)),
                WM_MBUTTONUP => Some(btn(MouseButton::Middle, false)),
                WM_XBUTTONDOWN => Some(btn(xbutton(), true)),
                WM_XBUTTONUP => Some(btn(xbutton(), false)),
                WM_MOUSEWHEEL | WM_MOUSEHWHEEL => Some(MacroEventKind::Wheel {
                    delta: ((m.mouseData >> 16) & 0xFFFF) as u16 as i16 as i32,
                    horizontal: w as u32 == WM_MOUSEHWHEEL,
                }),
                _ => None,
            };
            if let Some(kind) = kind {
                push(kind);
            }
        }
    }
    CallNextHookEx(std::ptr::null_mut(), code, w, l)
}

fn btn(b: MouseButton, down: bool) -> MacroEventKind {
    MacroEventKind::Button { b, down }
}

unsafe extern "system" fn keyboard_proc(code: i32, w: WPARAM, l: LPARAM) -> LRESULT {
    if code >= 0 {
        let k = &*(l as *const KBDLLHOOKSTRUCT);
        if k.dwExtraInfo != AUTOCLICKER_EXTRA_INFO {
            push(MacroEventKind::Key {
                vk: k.vkCode as u16,
                scan: k.scanCode as u16,
                extended: (k.flags & LLKHF_EXTENDED) != 0,
                down: matches!(w as u32, WM_KEYDOWN | WM_SYSKEYDOWN),
            });
        }
    }
    CallNextHookEx(std::ptr::null_mut(), code, w, l)
}

unsafe extern "system" fn raw_wnd_proc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    if msg == WM_INPUT {
        let mut raw: RAWINPUT = std::mem::zeroed();
        let mut size = std::mem::size_of::<RAWINPUT>() as u32;
        let read = GetRawInputData(
            l as HRAWINPUT,
            RID_INPUT,
            (&mut raw as *mut RAWINPUT).cast(),
            &mut size,
            std::mem::size_of::<RAWINPUTHEADER>() as u32,
        );
        if read != u32::MAX
            && raw.header.dwType == RIM_TYPEKEYBOARD
            && !raw.header.hDevice.is_null()
        {
            let kb = raw.data.keyboard;
            // 0xFF marks fake keys sent alongside some real ones.
            if kb.VKey != 0
                && kb.VKey < 0xFF
                && kb.ExtraInformation as usize != AUTOCLICKER_EXTRA_INFO
            {
                let e0 = kb.Flags & RI_KEY_E0 != 0;
                if kb.Flags & RI_KEY_E1 == 0 {
                    push_raw_key(MacroEventKind::Key {
                        vk: sided_vk(kb.VKey, kb.MakeCode, e0),
                        scan: kb.MakeCode,
                        extended: e0,
                        down: kb.Flags & RI_KEY_BREAK == 0,
                    });
                }
            }
        }
        if read != u32::MAX && raw.header.dwType == RIM_TYPEMOUSE && !raw.header.hDevice.is_null() {
            let mouse = raw.data.mouse;
            if mouse.usFlags & MOUSE_MOVE_ABSOLUTE_FLAG == 0
                && (mouse.lLastX != 0 || mouse.lLastY != 0)
            {
                push(MacroEventKind::MoveRel {
                    dx: mouse.lLastX,
                    dy: mouse.lLastY,
                });
            }
        }
    }
    DefWindowProcW(hwnd, msg, w, l)
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

pub struct RecorderHandle {
    thread_id: u32,
    join: Option<JoinHandle<()>>,
}

/// Starts recording. Fails if a recording is already running or Windows
/// refuses the hooks.
pub fn start() -> Result<RecorderHandle, String> {
    if ACTIVE.swap(true, Ordering::SeqCst) {
        return Err("A recording is already running".into());
    }
    *SESSION.lock().unwrap_or_else(poisoned_inner) = Some(Session {
        start: Instant::now(),
        start_pos: super::native::current_cursor_position(),
        buffer: RecordingBuffer::new(),
        hook_keys: 0,
        raw_keys: Vec::new(),
    });

    let (tx, rx) = mpsc::channel::<Result<u32, String>>();
    let join = std::thread::Builder::new()
        .name("macro-recorder".into())
        .spawn(move || unsafe { run_thread(tx) })
        .map_err(|e| {
            ACTIVE.store(false, Ordering::SeqCst);
            format!("recorder thread could not start: {e}")
        })?;

    match rx.recv() {
        Ok(Ok(thread_id)) => Ok(RecorderHandle {
            thread_id,
            join: Some(join),
        }),
        Ok(Err(e)) => {
            let _ = join.join();
            *SESSION.lock().unwrap_or_else(poisoned_inner) = None;
            ACTIVE.store(false, Ordering::SeqCst);
            Err(e)
        }
        Err(_) => {
            *SESSION.lock().unwrap_or_else(poisoned_inner) = None;
            ACTIVE.store(false, Ordering::SeqCst);
            Err("recorder thread stopped unexpectedly".into())
        }
    }
}

unsafe fn run_thread(ready: mpsc::Sender<Result<u32, String>>) {
    let hinstance = GetModuleHandleW(std::ptr::null());
    let class_name = wide("BlurMacroRawInput");
    let wc = WNDCLASSW {
        lpfnWndProc: Some(raw_wnd_proc),
        hInstance: hinstance,
        lpszClassName: class_name.as_ptr(),
        ..std::mem::zeroed()
    };
    // Fails harmlessly with "class already exists" on the second recording.
    RegisterClassW(&wc);
    let hwnd = CreateWindowExW(
        0,
        class_name.as_ptr(),
        std::ptr::null(),
        0,
        0,
        0,
        0,
        0,
        HWND_MESSAGE,
        std::ptr::null_mut(),
        hinstance,
        std::ptr::null(),
    );

    let mut raw_registered = false;
    if !hwnd.is_null() {
        let devs = [
            RAWINPUTDEVICE {
                usUsagePage: 0x01,
                usUsage: 0x02,
                dwFlags: RIDEV_INPUTSINK,
                hwndTarget: hwnd,
            },
            RAWINPUTDEVICE {
                usUsagePage: 0x01,
                usUsage: 0x06,
                dwFlags: RIDEV_INPUTSINK,
                hwndTarget: hwnd,
            },
        ];
        raw_registered = RegisterRawInputDevices(
            devs.as_ptr(),
            devs.len() as u32,
            std::mem::size_of::<RAWINPUTDEVICE>() as u32,
        ) != 0;
    }
    if !raw_registered {
        log::warn!("[Macro] Raw input unavailable, in-game mouse movement will not be recorded");
    }

    let mouse_hook: HHOOK =
        SetWindowsHookExW(WH_MOUSE_LL, Some(mouse_proc), std::ptr::null_mut(), 0);
    let kb_hook: HHOOK =
        SetWindowsHookExW(WH_KEYBOARD_LL, Some(keyboard_proc), std::ptr::null_mut(), 0);

    if mouse_hook.is_null() || kb_hook.is_null() {
        cleanup(mouse_hook, kb_hook, hwnd, raw_registered);
        let _ = ready.send(Err(
            "Windows refused the input hooks needed to record".into()
        ));
        return;
    }

    // Make sure the thread has a message queue before anyone posts WM_QUIT.
    let mut msg: MSG = std::mem::zeroed();
    windows_sys::Win32::UI::WindowsAndMessaging::PeekMessageW(
        &mut msg,
        std::ptr::null_mut(),
        0,
        0,
        0,
    );
    let _ = ready.send(Ok(GetCurrentThreadId()));

    loop {
        let r = GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0);
        if r <= 0 || msg.message == WM_QUIT {
            break;
        }
        TranslateMessage(&msg);
        DispatchMessageW(&msg);
    }

    cleanup(mouse_hook, kb_hook, hwnd, raw_registered);
}

unsafe fn cleanup(mouse_hook: HHOOK, kb_hook: HHOOK, hwnd: HWND, raw_registered: bool) {
    if !mouse_hook.is_null() {
        UnhookWindowsHookEx(mouse_hook);
    }
    if !kb_hook.is_null() {
        UnhookWindowsHookEx(kb_hook);
    }
    if raw_registered {
        let remove = |usage| RAWINPUTDEVICE {
            usUsagePage: 0x01,
            usUsage: usage,
            dwFlags: RIDEV_REMOVE,
            hwndTarget: std::ptr::null_mut(),
        };
        let devs = [remove(0x02), remove(0x06)];
        RegisterRawInputDevices(
            devs.as_ptr(),
            devs.len() as u32,
            std::mem::size_of::<RAWINPUTDEVICE>() as u32,
        );
    }
    if !hwnd.is_null() {
        DestroyWindow(hwnd);
    }
}

impl RecorderHandle {
    /// Stops recording and returns the macro. `hotkey_vks` are the keys of the
    /// record hotkey, trimmed from both ends of the recording.
    pub fn stop(mut self, name: &str, hotkey_vks: &[u16]) -> (Macro, bool) {
        unsafe {
            PostThreadMessageW(self.thread_id, WM_QUIT, 0, 0);
        }
        if let Some(j) = self.join.take() {
            let _ = j.join();
        }
        let session = SESSION.lock().unwrap_or_else(poisoned_inner).take();
        ACTIVE.store(false, Ordering::SeqCst);
        match session {
            Some(s) => {
                let duration = s.start.elapsed().as_micros() as u64;
                let truncated = s.buffer.truncated();
                let mut buffer = s.buffer;
                log::info!(
                    "[Macro] Keys seen: {} by the hook, {} by Raw Input",
                    s.hook_keys,
                    s.raw_keys.len()
                );
                if s.hook_keys == 0 && !s.raw_keys.is_empty() {
                    log::warn!("[Macro] Keyboard hook saw no keys, using Raw Input keys");
                    buffer.merge_events(s.raw_keys);
                }
                buffer.strip_leading_keys(hotkey_vks);
                buffer.strip_trailing_keys(hotkey_vks);
                if buffer.is_empty() {
                    log::info!("[Macro] Recording stopped with no input");
                }
                (
                    buffer.finish(name, duration).with_start_pos(s.start_pos),
                    truncated,
                )
            }
            None => (Macro::new(name, 0, Vec::new()), false),
        }
    }
}
