//! Globale Tasten über Raw Input: liest passiv mit, hält keine Taste vom Spiel fern,
//! simuliert nichts und verbraucht ohne Tastendruck keine Rechenzeit.
use crate::config::Key;

pub fn label(k: &Key) -> String {
    let mut s = String::new();
    if k.ctrl { s.push_str("Strg + ") }
    if k.alt { s.push_str("Alt + ") }
    if k.shift { s.push_str("Umschalt + ") }
    s + &name(k.vk)
}
fn name(vk: u16) -> String {
    match vk {
        0x30..=0x39 | 0x41..=0x5A => (vk as u8 as char).to_string(),
        0x60..=0x69 => format!("Num {}", vk - 0x60),
        0x70..=0x87 => format!("F{}", vk - 0x6F),
        0x08 => "Rücktaste".into(), 0x09 => "Tab".into(), 0x0D => "Eingabe".into(), 0x13 => "Pause".into(), 0x14 => "Feststell".into(),
        0x1B => "Esc".into(), 0x20 => "Leertaste".into(), 0x21 => "Bild auf".into(), 0x22 => "Bild ab".into(), 0x23 => "Ende".into(), 0x24 => "Pos1".into(),
        0x25 => "Links".into(), 0x26 => "Hoch".into(), 0x27 => "Rechts".into(), 0x28 => "Runter".into(), 0x2C => "Druck".into(), 0x2D => "Einfg".into(), 0x2E => "Entf".into(),
        0x6A => "Num *".into(), 0x6B => "Num +".into(), 0x6D => "Num -".into(), 0x6E => "Num ,".into(), 0x6F => "Num /".into(),
        0x90 => "Num".into(), 0x91 => "Rollen".into(),
        0xB0 => "Nächster Titel".into(), 0xB1 => "Voriger Titel".into(), 0xB2 => "Medien Stopp".into(), 0xB3 => "Medien Play".into(),
        0xBA => "Ü".into(), 0xBB => "+".into(), 0xBC => ",".into(), 0xBD => "-".into(), 0xBE => ".".into(), 0xBF => "#".into(), 0xC0 => "Ö".into(),
        0xDB => "ß".into(), 0xDC => "^".into(), 0xDD => "´".into(), 0xDE => "Ä".into(), 0xE2 => "<".into(),
        _ => format!("Taste {vk:#04x}"),
    }
}

/// Verfolgt Zusatztasten und meldet jeden Tastendruck genau einmal (ohne Wiederholung).
#[cfg_attr(not(windows), allow(dead_code))]
#[derive(Default)]
pub struct Tracker { down: std::collections::HashSet<u16>, ctrl: bool, alt: bool, shift: bool }
#[cfg_attr(not(windows), allow(dead_code))]
impl Tracker {
    pub fn event(&mut self, vk: u16, down: bool) -> Option<Key> {
        match vk {
            0x11 | 0xA2 | 0xA3 => { self.ctrl = down; return None }
            0x12 | 0xA4 | 0xA5 => { self.alt = down; return None }
            0x10 | 0xA0 | 0xA1 => { self.shift = down; return None }
            0 | 0xFF | 0x5B | 0x5C => return None,
            _ => {}
        }
        if !down { self.down.remove(&vk); return None }
        if !self.down.insert(vk) { return None }
        Some(Key { vk, ctrl: self.ctrl, alt: self.alt, shift: self.shift })
    }
}

#[cfg(windows)]
pub fn listen(on: impl FnMut(Key) + Send + 'static) {
    std::thread::Builder::new().name("hotkeys".into()).stack_size(256 * 1024).spawn(move || unsafe { win::run(on) }).expect("Thread");
}
#[cfg(not(windows))]
pub fn listen(_on: impl FnMut(Key) + Send + 'static) {}
pub const AVAILABLE: bool = cfg!(windows);

#[cfg(windows)]
mod win {
    use super::*;
    use std::{cell::RefCell, mem::{size_of, zeroed}, ptr::{null, null_mut}};
    use windows_sys::Win32::{Foundation::*, System::LibraryLoader::GetModuleHandleW, UI::{Input::*, WindowsAndMessaging::*}};
    type Cb = Box<dyn FnMut(Key)>;
    thread_local! { static STATE: RefCell<Option<(Tracker, Cb)>> = const { RefCell::new(None) }; }

    unsafe extern "system" fn wnd(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
        unsafe {
            if m == WM_INPUT {
                // Tastaturmeldungen passen immer in RAWINPUT
                let mut ri: RAWINPUT = zeroed();
                let mut sz = size_of::<RAWINPUT>() as u32;
                let n = GetRawInputData(l as HRAWINPUT, RID_INPUT, &mut ri as *mut _ as *mut _, &mut sz, size_of::<RAWINPUTHEADER>() as u32);
                if n != u32::MAX && n > 0 && ri.header.dwType == RIM_TYPEKEYBOARD {
                    let k = ri.data.keyboard;
                    let down = k.Flags as u32 & RI_KEY_BREAK == 0;
                    STATE.with(|s| if let Ok(mut s) = s.try_borrow_mut() { if let Some((t, cb)) = s.as_mut() { if let Some(key) = t.event(k.VKey, down) { cb(key) } } });
                }
            }
            DefWindowProcW(h, m, w, l)
        }
    }
    pub unsafe fn run(on: impl FnMut(Key) + 'static) {
        unsafe {
            STATE.with(|s| *s.borrow_mut() = Some((Tracker::default(), Box::new(on))));
            let class: Vec<u16> = "SoundboardHotkeys\0".encode_utf16().collect();
            let inst = GetModuleHandleW(null());
            let mut wc: WNDCLASSW = zeroed();
            wc.lpfnWndProc = Some(wnd);
            wc.hInstance = inst;
            wc.lpszClassName = class.as_ptr();
            RegisterClassW(&wc);
            let h = CreateWindowExW(0, class.as_ptr(), class.as_ptr(), 0, 0, 0, 0, 0, HWND_MESSAGE, null_mut(), inst, null());
            if h.is_null() { return }
            let rid = RAWINPUTDEVICE { usUsagePage: 1, usUsage: 6, dwFlags: RIDEV_INPUTSINK, hwndTarget: h };
            RegisterRawInputDevices(&rid, 1, size_of::<RAWINPUTDEVICE>() as u32);
            let mut msg: MSG = zeroed();
            while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 { DispatchMessageW(&msg); }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn tasten() {
        let mut t = Tracker::default();
        assert_eq!(t.event(0x11, true), None);
        let k = t.event(0x70, true).unwrap();
        assert_eq!(label(&k), "Strg + F1");
        assert_eq!(t.event(0x70, true), None, "Wiederholung beim Halten");
        t.event(0x70, false);
        t.event(0x11, false);
        assert_eq!(label(&t.event(0x70, true).unwrap()), "F1");
        assert_eq!(label(&Key { vk: 0x65, ..Default::default() }), "Num 5");
    }
    /// Echte Tastenmeldung über Windows. Läuft nur auf dem Bau-Rechner.
    #[cfg(windows)]
    #[test]
    #[ignore]
    fn taste_im_hintergrund() {
        use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;
        let (tx, rx) = std::sync::mpsc::channel();
        listen(move |k| { let _ = tx.send(k); });
        std::thread::sleep(std::time::Duration::from_millis(500));
        for flags in [0, KEYEVENTF_KEYUP] {
            let i = INPUT { r#type: INPUT_KEYBOARD, Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: VK_F13, wScan: 0, dwFlags: flags, time: 0, dwExtraInfo: 0 } } };
            unsafe { assert_eq!(SendInput(1, &i, std::mem::size_of::<INPUT>() as i32), 1) }
        }
        let k = rx.recv_timeout(std::time::Duration::from_secs(3)).expect("Taste nicht empfangen");
        assert_eq!(label(&k), "F13");
    }
}
