//! キーを、Windowsのキー入力として前面のアプリに送る。

use osakarukan_ipc::{STAND_IN, STAND_IN_CODE};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};

/// テストのときだけ指定する環境変数。このプロセスが前面にあるときだけ送る。
const TEST_TARGET: &str = "OSAKARUKAN_TEST_TARGET";

/// `name`のキーを押して離す。
pub fn press(name: &str) {
    let mut chars = name.chars();
    let inputs = match (chars.next(), chars.next()) {
        (Some(c), None) => character(c),
        _ => special(name).map_or(Vec::new(), |key| stroke(key, false)),
    };
    if !inputs.is_empty() && may_send() {
        unsafe { SendInput(&inputs, size_of::<INPUT>() as i32) };
    }
}

fn may_send() -> bool {
    let Ok(target) = std::env::var(TEST_TARGET) else {
        return true;
    };
    let mut process = 0;
    unsafe { GetWindowThreadProcessId(GetForegroundWindow(), Some(&mut process)) };
    target.parse() == Ok(process)
}

fn special(name: &str) -> Option<VIRTUAL_KEY> {
    Some(match name {
        "Backspace" => VK_BACK,
        "Enter" => VK_RETURN,
        "Space" => VK_SPACE,
        "Left" => VK_LEFT,
        "Right" => VK_RIGHT,
        "Tab" => VK_TAB,
        "ImeOn" => VK_IME_ON,
        "ImeOff" => VK_IME_OFF,
        STAND_IN => VIRTUAL_KEY(STAND_IN_CODE),
        _ => return None,
    })
}

/// 前面のアプリの配列で`c`を打つキーと、Shiftが要るか。
pub fn key_of(c: char) -> Option<(VIRTUAL_KEY, bool)> {
    if !c.is_ascii() {
        return None;
    }
    let found = unsafe {
        let thread = GetWindowThreadProcessId(GetForegroundWindow(), None);
        VkKeyScanExW(c as u16, GetKeyboardLayout(thread))
    };
    let (key, shift) = (found as u16 & 0xFF, (found >> 8) & 0xFF);
    (found != -1 && shift <= 1).then_some((VIRTUAL_KEY(key), shift == 1))
}

/// 配列にない文字は、文字のまま送る。
fn character(c: char) -> Vec<INPUT> {
    if let Some((key, shift)) = key_of(c) {
        return stroke(key, shift);
    }
    let unit = |unit, up| input(VIRTUAL_KEY(0), unit, KEYEVENTF_UNICODE | up);
    c.encode_utf16(&mut [0; 2])
        .iter()
        .flat_map(|code| [unit(*code, NONE), unit(*code, KEYEVENTF_KEYUP)])
        .collect()
}

const NONE: KEYBD_EVENT_FLAGS = KEYBD_EVENT_FLAGS(0);

fn stroke(key: VIRTUAL_KEY, shift: bool) -> Vec<INPUT> {
    let scan = |key: VIRTUAL_KEY| unsafe { MapVirtualKeyW(key.0.into(), MAPVK_VK_TO_VSC) } as u16;
    // 矢印キーは、テンキーの矢印と区別する
    let extended = if matches!(key, VK_LEFT | VK_RIGHT) {
        KEYEVENTF_EXTENDEDKEY
    } else {
        NONE
    };
    let mut inputs = vec![
        input(key, scan(key), extended),
        input(key, scan(key), extended | KEYEVENTF_KEYUP),
    ];
    if shift {
        inputs.insert(0, input(VK_SHIFT, scan(VK_SHIFT), NONE));
        inputs.push(input(VK_SHIFT, scan(VK_SHIFT), KEYEVENTF_KEYUP));
    }
    inputs
}

fn input(key: VIRTUAL_KEY, scan: u16, flags: KEYBD_EVENT_FLAGS) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: key,
                wScan: scan,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }
}
