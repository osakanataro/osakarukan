//! Windowsのキーの番号を、変換プロセスに送る名前にする。

use osakarukan_ipc::{STAND_IN, STAND_IN_CODE};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, GetKeyboardLayout, GetKeyboardState, MAPVK_VK_TO_VSC, MapVirtualKeyExW,
    ToUnicodeEx, VIRTUAL_KEY, VK_BACK, VK_CONTROL, VK_CONVERT, VK_DELETE, VK_DOWN, VK_END,
    VK_ESCAPE, VK_F1, VK_F24, VK_HOME, VK_IME_OFF, VK_IME_ON, VK_INSERT, VK_KANJI, VK_LCONTROL,
    VK_LEFT, VK_LSHIFT, VK_LWIN, VK_MENU, VK_NEXT, VK_NONCONVERT, VK_PACKET, VK_PRIOR, VK_RCONTROL,
    VK_RETURN, VK_RIGHT, VK_RSHIFT, VK_RWIN, VK_SHIFT, VK_SPACE, VK_TAB, VK_UP,
};

// 日本語キーボードのキー。winuser.hに名前がないか、別の意味の名前しかない
const EISU: u16 = 0xF0;
const KATAKANA: u16 = 0xF1;
const HIRAGANA: u16 = 0xF2;
const ZENKAKU: [u16; 2] = [0xF3, 0xF4];

fn is_down(key: VIRTUAL_KEY) -> bool {
    unsafe { GetKeyState(key.0.into()) < 0 }
}

/// 送るキーの名前。IMEが扱わないキーなら`None`。
pub fn name(key: usize) -> Option<String> {
    // 上の16ビットには、キーのない文字を送られたときに、その文字が入る
    let (key, sent) = (key as u16, (key >> 16) as u16);
    let is_zenkaku = key == VK_KANJI.0 || ZENKAKU.contains(&key);
    // Altは、英語キーボードの「Alt+`」が半角/全角として届くときだけ通す
    if is_down(VK_LWIN) || is_down(VK_RWIN) || is_down(VK_MENU) && !is_zenkaku {
        return None;
    }
    if is_zenkaku {
        return Some("Zenkaku".into());
    }
    if key == STAND_IN_CODE {
        return Some(STAND_IN.into());
    }
    if key == VK_PACKET.0 {
        let c = char::from_u32(sent.into())?;
        return (!c.is_control()).then(|| c.into());
    }
    let ctrl = is_down(VK_CONTROL);
    let shift = is_down(VK_SHIFT) || key == KATAKANA;
    let (base, shift) = match special(key) {
        Some(name) => (name, shift),
        None => {
            // Shiftは文字に含まれる。Ctrlと一緒なら、文字ではなくキーとして扱う
            let c = character(key, shift && !ctrl)?;
            (c.to_string(), shift && ctrl)
        }
    };
    let ctrl = if ctrl { "Ctrl+" } else { "" };
    let shift = if shift { "Shift+" } else { "" };
    Some(format!("{ctrl}{shift}{base}"))
}

fn special(key: u16) -> Option<String> {
    let name = match VIRTUAL_KEY(key) {
        VK_SPACE => "Space",
        VK_RETURN => "Enter",
        VK_ESCAPE => "Escape",
        VK_BACK => "Backspace",
        VK_DELETE => "Delete",
        VK_INSERT => "Insert",
        VK_TAB => "Tab",
        VK_LEFT => "Left",
        VK_RIGHT => "Right",
        VK_UP => "Up",
        VK_DOWN => "Down",
        VK_HOME => "Home",
        VK_END => "End",
        VK_PRIOR => "PageUp",
        VK_NEXT => "PageDown",
        VK_CONVERT => "Henkan",
        VK_NONCONVERT => "Muhenkan",
        VK_IME_ON => "ImeOn",
        VK_IME_OFF => "ImeOff",
        VIRTUAL_KEY(EISU) => "Eisu",
        VIRTUAL_KEY(HIRAGANA | KATAKANA) => "Hiragana",
        VIRTUAL_KEY(key) if (VK_F1.0..=VK_F24.0).contains(&key) => {
            return Some(format!("F{}", key - VK_F1.0 + 1));
        }
        _ => return None,
    };
    Some(name.into())
}

/// 今のキーボードの配列で、このキーが打つ文字。
fn character(key: u16, shift: bool) -> Option<char> {
    let mut state = [0; 256];
    unsafe { GetKeyboardState(&mut state).ok()? };
    for control in [VK_CONTROL, VK_LCONTROL, VK_RCONTROL] {
        state[usize::from(control.0)] = 0;
    }
    for side in [VK_SHIFT, VK_LSHIFT, VK_RSHIFT] {
        state[usize::from(side.0)] = if shift { 0x80 } else { 0 };
    }
    let mut buffer = [0; 8];
    let length = unsafe {
        let layout = GetKeyboardLayout(0);
        let scan = MapVirtualKeyExW(key.into(), MAPVK_VK_TO_VSC, Some(layout));
        // 4：キーボードの状態を変えない
        ToUnicodeEx(key.into(), scan, &state, &mut buffer, 4, Some(layout))
    };
    match (length, char::from_u32(buffer[0].into())) {
        (1, Some(c)) if !c.is_control() => Some(c),
        _ => None,
    }
}
