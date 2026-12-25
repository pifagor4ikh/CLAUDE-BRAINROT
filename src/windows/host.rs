//! Окно, в котором работает агент: найти его, следить за ним и расставить в нём ролики.

use std::collections::HashMap;
use windows::{
    Win32::{
        Foundation::*,
        Graphics::{
            Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute},
            Gdi::{ClientToScreen, GetMonitorInfoW, IntersectRect, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow},
        },
        System::{
            Diagnostics::ToolHelp::*,
            Threading::GetCurrentProcessId,
        },
        UI::{HiDpi::GetDpiForWindow, WindowsAndMessaging::*},
    },
    core::BOOL,
};

const GAP: i32 = 8;
/// Разметка Claude Desktop (у Codex похожая) при масштабе 100%.
const SIDEBAR: i32 = 288;
const CHAT: i32 = 960;
const HEADER: i32 = 52;
const MIN_WIDTH: i32 = 110;

#[derive(Clone, Copy, PartialEq)]
pub struct Host {
    pub window: HWND,
    /// Приложение с чатом по центру и списком сессий слева.
    chat: bool,
}

/// Окно агента: сначала ищем среди родительских процессов, иначе берём активное —
/// человек только что нажал в нём Enter.
pub fn find() -> isize {
    unsafe {
        let parents = parent_processes();
        let foreground = GetForegroundWindow();
        if parents.contains(&process_of(foreground)) {
            return foreground.0 as isize;
        }
        let mut search = (parents, HWND::default());
        let _ = EnumWindows(Some(match_parent), LPARAM(&raw mut search as isize));
        if search.1.is_invalid() { foreground.0 as isize } else { search.1.0 as isize }
    }
}

unsafe extern "system" fn match_parent(window: HWND, search: LPARAM) -> BOOL {
    unsafe {
        let (parents, found) = &mut *(search.0 as *mut (Vec<u32>, HWND));
        let normal = IsWindowVisible(window).as_bool()
            && GetWindowTextLengthW(window) > 0
            && GetWindow(window, GW_OWNER).is_err()
            && GetWindowLongW(window, GWL_EXSTYLE) as u32 & WS_EX_TOOLWINDOW.0 == 0;
        if normal && parents.contains(&process_of(window)) {
            *found = window;
            return false.into();
        }
        true.into()
    }
}

unsafe fn process_of(window: HWND) -> u32 {
    let mut process = 0;
    unsafe { GetWindowThreadProcessId(window, Some(&mut process)) };
    process
}

fn processes() -> HashMap<u32, (u32, String)> {
    let mut all = HashMap::new();
    unsafe {
        let Ok(snapshot) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else { return all };
        let mut entry = PROCESSENTRY32W { dwSize: size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let mut more = Process32FirstW(snapshot, &mut entry).is_ok();
        while more {
            let end = entry.szExeFile.iter().position(|c| *c == 0).unwrap_or(entry.szExeFile.len());
            let name = String::from_utf16_lossy(&entry.szExeFile[..end]).to_lowercase();
            all.insert(entry.th32ProcessID, (entry.th32ParentProcessID, name));
            more = Process32NextW(snapshot, &mut entry).is_ok();
        }
        let _ = CloseHandle(snapshot);
    }
    all
}

fn parent_processes() -> Vec<u32> {
    let all = processes();
    let mut chain = Vec::new();
    let mut id = unsafe { GetCurrentProcessId() };
    while let Some((parent, _)) = all.get(&id) {
        // Проводник — родитель всего, что запущено из меню «Пуск»; его окна нам не нужны.
        if chain.contains(parent) || all.get(parent).is_none_or(|(_, name)| name == "explorer.exe") {
            break;
        }
        chain.push(*parent);
        id = *parent;
    }
    chain
}

impl Host {
    pub fn new(handle: isize) -> Self {
        let window = HWND(handle as *mut _);
        let process = unsafe { process_of(window) };
        // У приложения окно Chromium; CLI с тем же именем процесса живёт в окне терминала.
        let mut class = [0u16; 64];
        let length = unsafe { GetClassNameW(window, &mut class) } as usize;
        let chromium = String::from_utf16_lossy(&class[..length]).starts_with("Chrome_WidgetWin");
        let app = |(_, name): &(u32, String)| ["claude.exe", "codex.exe", "chatgpt.exe"].contains(&name.as_str());
        let chat = chromium && processes().get(&process).is_some_and(app);
        Self { window, chat }
    }

    pub fn alive(&self) -> bool {
        unsafe { IsWindow(Some(self.window)).as_bool() }
    }

    pub fn active(&self) -> bool {
        unsafe { GetForegroundWindow() == self.window }
    }

    /// Видно ли окно: не свёрнуто, не спрятано и на текущем рабочем столе.
    pub fn on_screen(&self) -> bool {
        unsafe {
            let mut cloaked = 0u32;
            let _ = DwmGetWindowAttribute(self.window, DWMWA_CLOAKED, &raw mut cloaked as *mut _, 4);
            IsWindowVisible(self.window).as_bool() && !IsIconic(self.window).as_bool() && cloaked == 0
        }
    }

    /// Содержимое окна в координатах экрана, без ушедших за край монитора полей.
    pub fn area(&self) -> RECT {
        unsafe {
            let mut client = RECT::default();
            let mut origin = POINT::default();
            let _ = GetClientRect(self.window, &mut client);
            let _ = ClientToScreen(self.window, &mut origin);
            let client = RECT {
                left: origin.x,
                top: origin.y,
                right: origin.x + client.right,
                bottom: origin.y + client.bottom,
            };
            if !IsZoomed(self.window).as_bool() {
                return client;
            }
            let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
            let _ = GetMonitorInfoW(MonitorFromWindow(self.window, MONITOR_DEFAULTTONEAREST), &mut info);
            let mut visible = RECT::default();
            if IntersectRect(&mut visible, &client, &info.rcWork).as_bool() { visible } else { client }
        }
    }

    pub fn layout(&self, count: usize, width: Option<i32>) -> Vec<RECT> {
        layout(self.area(), self.dpi(), self.chat, count as i32, width)
    }

    pub fn dpi(&self) -> i32 {
        unsafe { GetDpiForWindow(self.window) }.max(96) as i32
    }
}

/// Места по умолчанию. В Claude Desktop и Codex ролики стоят на пустых полях слева и справа от чата,
/// в терминалах и редакторах — столбиком справа, потому что текст там начинается слева.
fn layout(area: RECT, dpi: i32, chat: bool, count: i32, width: Option<i32>) -> Vec<RECT> {
    let px = |value: i32| value * dpi / 96;
    let gap = px(GAP);
    let total = area.right - area.left;
    let top = area.top + px(HEADER);
    let rows = if chat { (count + 1) / 2 } else { count };
    let fit = ((area.bottom - top - gap * rows) / rows * 9 / 16).max(1);

    let margin = (total - px(SIDEBAR) - px(CHAT)) / 2 - 2 * gap;
    // Полей нет — левые ролики закрывают список сессий, а не текст чата.
    let roomy = margin >= px(MIN_WIDTH);
    let auto = match (chat, roomy) {
        (true, true) => margin,
        (true, false) => px(MIN_WIDTH) * 3 / 2,
        (false, _) => total / 6,
    };
    let width = width.unwrap_or(auto.max(px(MIN_WIDTH))).clamp(px(60).min(fit), fit);
    let height = width * 16 / 9;
    let left = area.left + gap + if roomy { px(SIDEBAR) } else { 0 };
    let right = area.right - gap - width;

    (0..count)
        .map(|i| {
            let (x, row) = match chat {
                true => (if i % 2 == 0 { left } else { right }, i / 2),
                false => (right, i),
            };
            // Столбец растёт снизу вверх.
            let bottom = area.bottom - gap - row * (height + gap);
            RECT { left: x, top: bottom - height, right: x + width, bottom }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn inside(outer: RECT, r: RECT) -> bool {
        r.left >= outer.left && r.right <= outer.right && r.top >= outer.top && r.bottom <= outer.bottom
    }

    #[test]
    fn chat_clips_use_empty_margins_on_both_sides() {
        let area = RECT { left: 0, top: 0, right: 1920, bottom: 1032 };
        let clips = layout(area, 96, true, 4, None);
        assert!(clips.iter().all(|r| inside(area, *r)));
        // Чат занимает 624..1584, список сессий — 0..288.
        assert_eq!(clips.iter().filter(|r| r.left >= 288 && r.right <= 624).count(), 2);
        assert_eq!(clips.iter().filter(|r| r.left >= 1584).count(), 2);
        assert!(clips[2].bottom <= clips[0].top, "ролики не перекрываются");
    }

    #[test]
    fn small_and_scaled_windows_keep_clips_inside() {
        for (w, h, dpi) in [(900, 600, 96), (1280, 720, 96), (2560, 1400, 144), (3840, 2100, 192)] {
            let area = RECT { left: -500, top: 40, right: w - 500, bottom: h + 40 };
            for chat in [true, false] {
                for count in 1..=6 {
                    let clips = layout(area, dpi, chat, count, None);
                    assert_eq!(clips.len(), count as usize);
                    assert!(clips.iter().all(|r| inside(area, *r)), "{w}x{h} {chat} {count}: {clips:?}");
                }
            }
        }
    }

    #[test]
    fn terminal_text_on_the_left_stays_free() {
        let area = RECT { left: 0, top: 0, right: 1200, bottom: 800 };
        assert!(layout(area, 96, false, 4, None).iter().all(|r| r.left > 900));
    }
}
