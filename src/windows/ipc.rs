//! Связь хука с плеером: WM_COPYDATA в окно плеера. Ни портов, ни файлов, ни службы.

use crate::message::Message;
use std::{thread::sleep, time::Duration};
use windows::{
    Win32::{
        Foundation::{CloseHandle, LPARAM, WPARAM},
        System::{
            DataExchange::COPYDATASTRUCT,
            Threading::{
                CREATE_BREAKAWAY_FROM_JOB, CREATE_NO_WINDOW, CreateProcessW, PROCESS_INFORMATION, STARTUPINFOW,
            },
        },
        UI::WindowsAndMessaging::{FindWindowW, SMTO_ABORTIFHUNG, SendMessageTimeoutW, WM_COPYDATA},
    },
    core::{HSTRING, PCWSTR, PWSTR, w},
};

pub const WINDOW_CLASS: PCWSTR = w!("BrainrotPlayer");
/// Отличает наши WM_COPYDATA от чужих.
pub const MAGIC: usize = 0x4252_4F54;

/// Отправляет команду работающему плееру; `false`, если плеера нет.
pub fn send(message: &Message) -> bool {
    let bytes = message.encode();
    let data = COPYDATASTRUCT { dwData: MAGIC, cbData: bytes.len() as u32, lpData: bytes.as_ptr() as *mut _ };
    for _ in 0..10 {
        let mut accepted = 0;
        unsafe {
            let Ok(window) = FindWindowW(WINDOW_CLASS, None) else { return false };
            SendMessageTimeoutW(
                window,
                WM_COPYDATA,
                WPARAM(0),
                LPARAM(&raw const data as isize),
                SMTO_ABORTIFHUNG,
                1000,
                Some(&mut accepted),
            );
        }
        if accepted == 1 {
            return true;
        }
        sleep(Duration::from_millis(50)); // плеер занят или как раз закрывается
    }
    false
}

/// Как `send`, но запускает плеер, если его нет.
pub fn start(message: &Message) {
    if send(message) {
        return;
    }
    launch(&["play", &message.verb, &message.session, &message.transcript, &message.host.to_string()]);
}

/// Запускает ещё один `brainrot`, который переживёт хук.
pub fn launch(args: &[&str]) {
    let Ok(exe) = std::env::current_exe() else { return };
    let quote = |text: &str| format!("\"{}\"", text.replace('"', ""));
    let mut line = quote(&exe.to_string_lossy());
    for arg in args {
        line += &format!(" {}", quote(arg));
    }
    let folder = HSTRING::from(exe.parent().unwrap_or(&exe));
    // Хук могут запускать внутри job object, который убивают вместе с хуком.
    for flags in [CREATE_NO_WINDOW | CREATE_BREAKAWAY_FROM_JOB, CREATE_NO_WINDOW] {
        let mut line: Vec<u16> = line.encode_utf16().chain([0]).collect();
        let info = STARTUPINFOW { cb: size_of::<STARTUPINFOW>() as u32, ..Default::default() };
        let mut process = PROCESS_INFORMATION::default();
        unsafe {
            // std::process::Command не подходит: он всегда наследует дескрипторы, и агент
            // ждал бы закрытия каналов хука, пока плеер не завершится.
            let started = CreateProcessW(
                &HSTRING::from(exe.as_path()),
                Some(PWSTR(line.as_mut_ptr())),
                None,
                None,
                false,
                flags,
                None,
                &folder,
                &info,
                &mut process,
            );
            if started.is_ok() {
                let _ = CloseHandle(process.hThread);
                let _ = CloseHandle(process.hProcess);
                return;
            }
        }
    }
}
