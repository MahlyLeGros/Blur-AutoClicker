//! Small Windows helpers used by the recorder and the player.

use super::model::{MacroEventKind, MouseButton};
use super::playback::normalize_to_virtual_desk;
use crate::engine::AUTOCLICKER_EXTRA_INFO;
use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE, POINT, RECT};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    MapVirtualKeyW, SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, INPUT_MOUSE, KEYBDINPUT,
    KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP, KEYEVENTF_SCANCODE, MAPVK_VK_TO_VSC_EX,
    MOUSEEVENTF_ABSOLUTE, MOUSEEVENTF_HWHEEL, MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP,
    MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP, MOUSEEVENTF_MOVE, MOUSEEVENTF_RIGHTDOWN,
    MOUSEEVENTF_RIGHTUP, MOUSEEVENTF_VIRTUALDESK, MOUSEEVENTF_WHEEL, MOUSEEVENTF_XDOWN,
    MOUSEEVENTF_XUP, MOUSEINPUT, VK_LBUTTON, VK_MBUTTON, VK_RBUTTON, VK_XBUTTON1, VK_XBUTTON2,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GetClipCursor, GetCursorInfo, GetCursorPos, GetSystemMetrics, CURSORINFO, CURSOR_SHOWING,
    SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN,
};

/// Scan code and extended flag for a virtual key, for keys picked in the
/// editor. Games read scan codes, so replay uses them when known.
pub fn scan_for_vk(vk: u16) -> (u16, bool) {
    let code = unsafe { MapVirtualKeyW(u32::from(vk), MAPVK_VK_TO_VSC_EX) };
    let extended = matches!(code >> 8, 0xE0 | 0xE1);
    ((code & 0xFF) as u16, extended)
}

const XBUTTON1_DATA: u32 = 0x0001;
const XBUTTON2_DATA: u32 = 0x0002;

/// Lower-case executable names of every running process.
pub fn running_process_names() -> Vec<String> {
    let mut names = Vec::new();
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snapshot == INVALID_HANDLE_VALUE {
            return names;
        }
        let mut entry: PROCESSENTRY32W = std::mem::zeroed();
        entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
        if Process32FirstW(snapshot, &mut entry) != 0 {
            loop {
                let len = entry
                    .szExeFile
                    .iter()
                    .position(|c| *c == 0)
                    .unwrap_or(entry.szExeFile.len());
                let name = String::from_utf16_lossy(&entry.szExeFile[..len]).to_lowercase();
                if !name.is_empty() {
                    names.push(name);
                }
                if Process32NextW(snapshot, &mut entry) == 0 {
                    break;
                }
            }
        }
        CloseHandle(snapshot);
    }
    names
}

#[derive(Clone, Copy, Debug)]
pub struct VirtualDesk {
    pub left: i32,
    pub top: i32,
    pub width: i32,
    pub height: i32,
}

pub fn virtual_desk() -> Option<VirtualDesk> {
    let d = unsafe {
        VirtualDesk {
            left: GetSystemMetrics(SM_XVIRTUALSCREEN),
            top: GetSystemMetrics(SM_YVIRTUALSCREEN),
            width: GetSystemMetrics(SM_CXVIRTUALSCREEN),
            height: GetSystemMetrics(SM_CYVIRTUALSCREEN),
        }
    };
    (d.width > 0 && d.height > 0).then_some(d)
}

pub fn current_cursor_position() -> Option<(i32, i32)> {
    let mut pt = POINT { x: 0, y: 0 };
    (unsafe { GetCursorPos(&mut pt) } != 0).then_some((pt.x, pt.y))
}

/// True when a game has taken the mouse: the cursor is hidden, or clipped to
/// an area smaller than the whole desktop.
pub fn mouse_captured(desk: Option<VirtualDesk>) -> bool {
    unsafe {
        let mut info: CURSORINFO = std::mem::zeroed();
        info.cbSize = std::mem::size_of::<CURSORINFO>() as u32;
        if GetCursorInfo(&mut info) != 0 && (info.flags & CURSOR_SHOWING) == 0 {
            return true;
        }
        let mut clip: RECT = std::mem::zeroed();
        if let Some(d) = desk {
            if GetClipCursor(&mut clip) != 0 {
                let w = clip.right - clip.left;
                let h = clip.bottom - clip.top;
                return w < d.width || h < d.height;
            }
        }
    }
    false
}

fn mouse_input(dx: i32, dy: i32, data: u32, flags: u32) -> INPUT {
    INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                dx,
                dy,
                mouseData: data,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: AUTOCLICKER_EXTRA_INFO,
            },
        },
    }
}

fn key_input(vk: u16, scan: u16, extended: bool, down: bool) -> INPUT {
    let mut flags = 0;
    let (vk, scan) = if scan != 0 {
        flags |= KEYEVENTF_SCANCODE;
        (0, scan)
    } else {
        (vk, 0)
    };
    if extended {
        flags |= KEYEVENTF_EXTENDEDKEY;
    }
    if !down {
        flags |= KEYEVENTF_KEYUP;
    }
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: vk,
                wScan: scan,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: AUTOCLICKER_EXTRA_INFO,
            },
        },
    }
}

fn button_flags(b: MouseButton, down: bool) -> (u32, u32, i32) {
    match (b, down) {
        (MouseButton::Left, true) => (MOUSEEVENTF_LEFTDOWN, 0, VK_LBUTTON as i32),
        (MouseButton::Left, false) => (MOUSEEVENTF_LEFTUP, 0, VK_LBUTTON as i32),
        (MouseButton::Right, true) => (MOUSEEVENTF_RIGHTDOWN, 0, VK_RBUTTON as i32),
        (MouseButton::Right, false) => (MOUSEEVENTF_RIGHTUP, 0, VK_RBUTTON as i32),
        (MouseButton::Middle, true) => (MOUSEEVENTF_MIDDLEDOWN, 0, VK_MBUTTON as i32),
        (MouseButton::Middle, false) => (MOUSEEVENTF_MIDDLEUP, 0, VK_MBUTTON as i32),
        (MouseButton::X1, true) => (MOUSEEVENTF_XDOWN, XBUTTON1_DATA, VK_XBUTTON1 as i32),
        (MouseButton::X1, false) => (MOUSEEVENTF_XUP, XBUTTON1_DATA, VK_XBUTTON1 as i32),
        (MouseButton::X2, true) => (MOUSEEVENTF_XDOWN, XBUTTON2_DATA, VK_XBUTTON2 as i32),
        (MouseButton::X2, false) => (MOUSEEVENTF_XUP, XBUTTON2_DATA, VK_XBUTTON2 as i32),
    }
}

/// Sends one recorded event. Injected input carries AUTOCLICKER_EXTRA_INFO so
/// the hotkey hooks and the recorder ignore it.
pub fn send_event(kind: &MacroEventKind, desk: Option<VirtualDesk>) -> bool {
    let (input, released_vk) = match *kind {
        MacroEventKind::MoveAbs { x, y } => {
            let Some(d) = desk else { return false };
            let nx = normalize_to_virtual_desk(x, d.left, d.width);
            let ny = normalize_to_virtual_desk(y, d.top, d.height);
            (
                mouse_input(
                    nx,
                    ny,
                    0,
                    MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK,
                ),
                None,
            )
        }
        MacroEventKind::MoveRel { dx, dy } => (mouse_input(dx, dy, 0, MOUSEEVENTF_MOVE), None),
        MacroEventKind::Button { b, down } => {
            let (flags, data, vk) = button_flags(b, down);
            (mouse_input(0, 0, data, flags), (!down).then_some(vk))
        }
        MacroEventKind::Wheel { delta, horizontal } => {
            let flags = if horizontal {
                MOUSEEVENTF_HWHEEL
            } else {
                MOUSEEVENTF_WHEEL
            };
            (mouse_input(0, 0, delta as u32, flags), None)
        }
        MacroEventKind::Key {
            vk,
            scan,
            extended,
            down,
        } => (
            key_input(vk, scan, extended, down),
            (!down).then_some(vk as i32),
        ),
    };
    let sent = unsafe { SendInput(1, &input, std::mem::size_of::<INPUT>() as i32) } == 1;
    if sent {
        if let Some(vk) = released_vk {
            crate::hotkeys::note_injected_key(vk);
        }
    }
    sent
}
