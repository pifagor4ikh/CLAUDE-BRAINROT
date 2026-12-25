//! Окошки с роликами, приклеенные к окну агента: двигаются, сворачиваются и перекрываются
//! вместе с ним, не забирают фокус и закрываются вместе с последней сессией.

use super::{
    guest::Guest,
    host::Host,
    ipc::{MAGIC, WINDOW_CLASS, send},
};
use crate::{
    clips::{Guests, Shuffle, library},
    config::{Config, Place, Result},
    message::Message,
    sessions::Sessions,
};
use std::{
    cell::RefCell,
    path::PathBuf,
    thread::sleep,
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Foundation::*,
        Graphics::{
            Direct3D::D3D_DRIVER_TYPE_HARDWARE,
            Direct3D11::*,
            Dwm::{DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND, DwmSetWindowAttribute},
            Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM,
            Gdi::*,
        },
        Media::MediaFoundation::*,
        System::{
            Com::{CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx},
            DataExchange::COPYDATASTRUCT,
            LibraryLoader::GetModuleHandleW,
            Threading::CreateMutexW,
        },
        UI::{
            Accessibility::{HWINEVENTHOOK, SetWinEventHook},
            HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext},
            Input::KeyboardAndMouse::{GetCapture, ReleaseCapture, SetCapture},
            WindowsAndMessaging::*,
        },
    },
    core::{BSTR, Interface, PCWSTR, implement, w},
};

/// События Media Engine приходят из чужих потоков; пересылаем их в поток окна.
const WM_MEDIA: u32 = WM_APP + 1;
/// Окно агента могло сдвинуться, свернуться или уйти на задний план.
const WM_FOLLOW: u32 = WM_APP + 2;
const GUEST_TIMER: usize = 2;
const PANE_CLASS: PCWSTR = w!("BrainrotPane");
const CLIP_TIME: Duration = Duration::from_secs(60);

thread_local! {
    static PLAYER: RefCell<Option<Player>> = const { RefCell::new(None) };
}

struct Pane {
    window: HWND,
    engine: IMFMediaEngineEx,
}

/// Место для ролика. Следующий грузится в заднем окошке, пока переднее показывает нынешний,
/// и выходит вперёд с уже идущей картинкой — поэтому между роликами нет чёрного кадра.
struct Slot {
    front: Pane,
    back: Pane,
    clip: PathBuf,
    state: Loading,
    switch_at: Instant,
    failures: usize,
}

#[derive(PartialEq)]
enum Loading {
    No,
    Opening,
    Playing,
    /// Время пошло, но первый кадр может ещё не дойти до экрана.
    Moving,
}

impl Slot {
    fn windows(&self) -> [HWND; 2] {
        // Заднее первым: когда оба поднимают наверх, переднее должно оказаться выше.
        [self.back.window, self.front.window]
    }
}

struct Player {
    window: HWND,
    config: Config,
    slots: Vec<Slot>,
    guests: Guests,
    guest_window: HWND,
    guest: Option<Guest>,
    /// Гость, которого позвали до того, как стало известно окно агента.
    invited: Option<PathBuf>,
    shuffle: Shuffle,
    sessions: Sessions<Host>,
    /// Окно агента, в котором сейчас показываем.
    host: Option<Host>,
    visible: bool,
    dismissed: bool,
    drag: Option<Drag>,
}

struct Drag {
    cursor: POINT,
    window: POINT,
    moved: bool,
}

#[implement(IMFMediaEngineNotify)]
struct Notify {
    window: isize,
    /// Окошко, для которого создан этот проигрыватель.
    pane: isize,
}

impl IMFMediaEngineNotify_Impl for Notify_Impl {
    fn EventNotify(&self, event: u32, _: usize, _: u32) -> windows::core::Result<()> {
        let event = MF_MEDIA_ENGINE_EVENT(event as i32);
        let useful = [
            MF_MEDIA_ENGINE_EVENT_LOADEDMETADATA,
            MF_MEDIA_ENGINE_EVENT_PLAYING,
            MF_MEDIA_ENGINE_EVENT_TIMEUPDATE,
            MF_MEDIA_ENGINE_EVENT_ENDED,
            MF_MEDIA_ENGINE_EVENT_ERROR,
        ];
        if useful.contains(&event) {
            let window = HWND(self.window as *mut _);
            unsafe { PostMessageW(Some(window), WM_MEDIA, WPARAM(self.pane as usize), LPARAM(event.0 as isize))? };
        }
        Ok(())
    }
}

pub fn run(first: &Message) -> Result<()> {
    unsafe {
        // Один плеер на пользователя: второй отдаёт сообщение первому и выходит.
        let deadline = Instant::now() + Duration::from_secs(5);
        let _mutex = loop {
            let mutex = CreateMutexW(None, false, w!("Local\\BrainrotPlayer"))?;
            if GetLastError() != ERROR_ALREADY_EXISTS {
                break mutex;
            }
            CloseHandle(mutex)?;
            if send(first) {
                return Ok(());
            }
            if Instant::now() > deadline {
                return Err("другой плеер не отвечает".into());
            }
            sleep(Duration::from_millis(50));
        };

        let config = Config::load();
        let clips = library(config.count);
        if clips.is_empty() {
            return Err("нет роликов; добавь их командой `brainrot add`".into());
        }
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        CoInitializeEx(None, COINIT_MULTITHREADED).ok()?;
        MFStartup(MF_VERSION, MFSTARTUP_FULL)?;

        let window = create_windows()?;
        let mut player = Player {
            window,
            slots: create_slots(window, config.count)?,
            guests: Guests::load(),
            guest_window: create_guest_window()?,
            guest: None,
            invited: None,
            shuffle: Shuffle::new(clips),
            config,
            sessions: Sessions::new(),
            host: None,
            visible: false,
            dismissed: false,
            drag: None,
        };
        player.receive(first);
        PLAYER.set(Some(player));
        SetTimer(Some(window), 1, 1000, None);
        for (first, last) in [
            (EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_FOREGROUND),
            (EVENT_SYSTEM_MINIMIZESTART, EVENT_SYSTEM_MINIMIZEEND),
            (EVENT_OBJECT_LOCATIONCHANGE, EVENT_OBJECT_LOCATIONCHANGE),
            (EVENT_OBJECT_CLOAKED, EVENT_OBJECT_UNCLOAKED),
        ] {
            SetWinEventHook(first, last, None, Some(host_event), 0, 0, WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS);
        }

        let mut message = MSG::default();
        while GetMessageW(&mut message, None, 0, 0).as_bool() {
            DispatchMessageW(&message);
        }
        if let Some(player) = PLAYER.take() {
            for slot in &player.slots {
                let _ = slot.front.engine.Shutdown();
                let _ = slot.back.engine.Shutdown();
            }
        }
        let _ = MFShutdown();
    }
    Ok(())
}

/// Скрытое главное окно принимает команды; ролики живут в отдельных окошках.
unsafe fn create_windows() -> Result<HWND> {
    unsafe {
        let main = WNDCLASSW {
            lpfnWndProc: Some(window_proc),
            hInstance: GetModuleHandleW(None)?.into(),
            lpszClassName: WINDOW_CLASS,
            hbrBackground: HBRUSH(GetStockObject(BLACK_BRUSH).0),
            hCursor: LoadCursorW(None, IDC_HAND)?,
            ..Default::default()
        };
        RegisterClassW(&main);
        RegisterClassW(&WNDCLASSW { lpszClassName: PANE_CLASS, ..main });
        create_window(WINDOW_CLASS)
    }
}

unsafe fn create_window(class: PCWSTR) -> Result<HWND> {
    unsafe {
        let style = WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_LAYERED;
        Ok(CreateWindowExW(style, class, w!("Brainrot"), WS_POPUP, 0, 0, 1, 1, None, None, None, None)?)
    }
}

/// Прозрачное окно, сквозь которое проходят клики: гость не должен мешать работать.
unsafe fn create_guest_window() -> Result<HWND> {
    unsafe {
        let window = create_window(PANE_CLASS)?;
        let style = GetWindowLongW(window, GWL_EXSTYLE) as u32 | WS_EX_TRANSPARENT.0;
        SetWindowLongW(window, GWL_EXSTYLE, style as i32);
        Ok(window)
    }
}

unsafe fn create_slots(window: HWND, count: usize) -> Result<Vec<Slot>> {
    unsafe {
        let factory: IMFMediaEngineClassFactory = CoCreateInstance(&CLSID_MFMediaEngineClassFactory, None, CLSCTX_INPROC_SERVER)?;
        let graphics = graphics_manager().ok(); // без видеокарты сработает программное декодирование
        let create_pane = || -> Result<Pane> {
            let pane_window = create_window(PANE_CLASS)?;
            // Скругление есть только в Windows 11, на 10 вызов просто не сработает.
            let corners = DWMWCP_ROUND;
            let _ = DwmSetWindowAttribute(pane_window, DWMWA_WINDOW_CORNER_PREFERENCE, &raw const corners as *const _, 4);
            // До первого кадра окошко не показываем.
            reveal(pane_window, false);
            let notify: IMFMediaEngineNotify = Notify { window: window.0 as isize, pane: pane_window.0 as isize }.into();
            let mut attributes = None;
            MFCreateAttributes(&mut attributes, 4)?;
            let attributes = attributes.ok_or("нет атрибутов Media Foundation")?;
            attributes.SetUnknown(&MF_MEDIA_ENGINE_CALLBACK, &notify)?;
            attributes.SetUINT64(&MF_MEDIA_ENGINE_PLAYBACK_HWND, pane_window.0 as u64)?;
            attributes.SetUINT32(&MF_MEDIA_ENGINE_VIDEO_OUTPUT_FORMAT, DXGI_FORMAT_B8G8R8A8_UNORM.0 as u32)?;
            if let Some(graphics) = &graphics {
                attributes.SetUnknown(&MF_MEDIA_ENGINE_DXGI_MANAGER, graphics)?;
            }
            let engine: IMFMediaEngineEx = factory.CreateInstance(0, &attributes)?.cast()?;
            Ok(Pane { window: pane_window, engine })
        };
        let slot = |_| {
            Ok(Slot {
                front: create_pane()?,
                back: create_pane()?,
                clip: PathBuf::new(),
                state: Loading::No,
                switch_at: Instant::now(),
                failures: 0,
            })
        };
        (0..count).map(slot).collect()
    }
}

/// Прозрачное окошко, в отличие от спрятанного, продолжает рисовать, поэтому появляется без чёрной вспышки.
unsafe fn reveal(window: HWND, visible: bool) {
    let _ = unsafe { SetLayeredWindowAttributes(window, COLORREF(0), if visible { 255 } else { 0 }, LWA_ALPHA) };
}

unsafe fn graphics_manager() -> windows::core::Result<IMFDXGIDeviceManager> {
    unsafe {
        let mut device = None;
        D3D11CreateDevice(
            None,
            D3D_DRIVER_TYPE_HARDWARE,
            HMODULE::default(),
            D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
            None,
            D3D11_SDK_VERSION,
            Some(&mut device),
            None,
            None,
        )?;
        let device = device.ok_or_else(windows::core::Error::empty)?;
        let _ = device.cast::<ID3D11Multithread>()?.SetMultithreadProtected(true);
        let (mut token, mut manager) = (0, None);
        MFCreateDXGIDeviceManager(&mut token, &mut manager)?;
        let manager = manager.ok_or_else(windows::core::Error::empty)?;
        manager.ResetDevice(&device, token)?;
        Ok(manager)
    }
}

impl Player {
    fn receive(&mut self, message: &Message) {
        if self.sessions.receive(message, || Host::new(message.host)) {
            self.dismissed = false;
            self.invited = self.guests.requested(&message.session);
        }
        self.refresh();
    }

    fn tick(&mut self) {
        self.sessions.sweep(Host::alive);
        self.refresh();
        if self.visible {
            for i in 0..self.config.count {
                if Instant::now() >= self.slots[i].switch_at {
                    self.clip_ended(i);
                }
            }
        }
    }

    /// Приводит окошки в соответствие с сессиями и окном агента.
    fn refresh(&mut self) {
        self.host = self.sessions.working();
        let show = !self.dismissed && self.host.is_some_and(|host| host.on_screen());
        if show {
            self.place();
        }
        if show == self.visible {
            return self.welcome();
        }
        self.visible = show;
        for i in 0..self.slots.len() {
            let slot = &self.slots[i];
            unsafe {
                if !show {
                    let _ = slot.front.engine.Pause();
                    let _ = slot.back.engine.Pause();
                } else if !slot.clip.as_os_str().is_empty() {
                    let _ = slot.front.engine.Play();
                    if slot.state != Loading::No {
                        let _ = slot.back.engine.Play();
                    }
                }
                for window in slot.windows() {
                    let _ = ShowWindow(window, if show { SW_SHOWNOACTIVATE } else { SW_HIDE });
                }
            }
            if show && self.slots[i].clip.as_os_str().is_empty() {
                self.next_clip(i);
            }
        }
        if show {
            self.welcome();
        } else {
            self.dismiss_guest();
        }
    }

    fn clip_ended(&mut self, i: usize) {
        self.next_clip(i);
        if self.guest.is_none()
            && let Some(guest) = self.guests.roll(&mut self.shuffle)
        {
            self.invited = Some(guest);
            self.welcome();
        }
    }

    /// Впускает приглашённого гостя, если есть куда.
    fn welcome(&mut self) {
        if !self.visible {
            return;
        }
        let (Some(file), Some(host)) = (self.invited.take(), self.host) else { return };
        self.guest = Guest::new(&file, &host, || self.shuffle.random());
        self.animate();
        if self.guest.is_some() {
            unsafe {
                let _ = ShowWindow(self.guest_window, SW_SHOWNOACTIVATE);
                raise(self.guest_window, &host);
                SetTimer(Some(self.window), GUEST_TIMER, 15, None);
            }
        }
    }

    fn animate(&mut self) {
        let (Some(guest), Some(host)) = (&mut self.guest, self.host) else { return };
        if !guest.step(self.guest_window, &host) {
            self.dismiss_guest();
        }
    }

    fn dismiss_guest(&mut self) {
        if self.guest.take().is_some() {
            unsafe {
                let _ = KillTimer(Some(self.window), GUEST_TIMER);
                let _ = ShowWindow(self.guest_window, SW_HIDE);
            }
        }
    }

    /// Начинает грузить следующий ролик в заднее окошко.
    fn next_clip(&mut self, i: usize) {
        let busy: Vec<PathBuf> = self.slots.iter().map(|slot| slot.clip.clone()).collect();
        let Some(clip) = self.shuffle.next(&busy) else { return };
        let slot = &mut self.slots[i];
        // Разное время у слотов, чтобы они не переключались одновременно.
        slot.switch_at = Instant::now() + CLIP_TIME + Duration::from_secs(7 * i as u64);
        slot.state = Loading::Opening;
        unsafe {
            let _ = slot.back.engine.SetMuted(true);
            let _ = slot.back.engine.SetSource(&BSTR::from(clip.to_string_lossy().as_ref()));
            let _ = slot.back.engine.Play();
        }
        slot.clip = clip;
    }

    /// Меняет окошки местами: у заднего картинка уже идёт.
    fn swap(&mut self, i: usize) {
        let slot = &mut self.slots[i];
        std::mem::swap(&mut slot.front, &mut slot.back);
        slot.state = Loading::No;
        slot.failures = 0;
        unsafe {
            reveal(slot.front.window, true);
            // Опускаем старое под новое, а не наоборот: гость и чужие окна остаются выше.
            let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE;
            let _ = SetWindowPos(slot.back.window, Some(slot.front.window), 0, 0, 0, 0, flags);
            let _ = slot.back.engine.Pause();
            // Звук только у первого слота, иначе каша.
            let _ = slot.front.engine.SetMuted(self.config.muted || i != 0);
        }
    }

    fn media_event(&mut self, window: HWND, event: MF_MEDIA_ENGINE_EVENT) {
        let Some(i) = self.slot_of(window) else { return };
        let slot = &mut self.slots[i];
        let back = slot.back.window == window;
        match event {
            MF_MEDIA_ENGINE_EVENT_LOADEDMETADATA if back => {
                crop(&slot.back);
                // Длинный геймплей каждый раз начинаем со случайного места.
                let duration = unsafe { slot.back.engine.GetDuration() };
                if duration.is_finite() && duration > 90.0 {
                    let start = self.shuffle.random() % (duration as u64 - 60);
                    let _ = unsafe { slot.back.engine.SetCurrentTime(start as f64) };
                }
            }
            MF_MEDIA_ENGINE_EVENT_PLAYING if back && slot.state == Loading::Opening => slot.state = Loading::Playing,
            MF_MEDIA_ENGINE_EVENT_TIMEUPDATE if back && slot.state == Loading::Playing => slot.state = Loading::Moving,
            MF_MEDIA_ENGINE_EVENT_TIMEUPDATE if back && slot.state == Loading::Moving => self.swap(i),
            MF_MEDIA_ENGINE_EVENT_ENDED if back && slot.state != Loading::No => self.swap(i),
            // Пока грузится следующий, на экране остаётся последний кадр.
            MF_MEDIA_ENGINE_EVENT_ENDED if !back && slot.state == Loading::No => self.clip_ended(i),
            MF_MEDIA_ENGINE_EVENT_ERROR if back && slot.state != Loading::No => {
                // Неподдерживаемый файл пропускаем, но не крутимся вечно, если не играет ничего.
                slot.failures += 1;
                if slot.failures <= self.shuffle.len() {
                    self.next_clip(i);
                }
            }
            _ => {}
        }
    }

    fn slot_of(&self, window: HWND) -> Option<usize> {
        self.slots.iter().position(|slot| slot.windows().contains(&window))
    }

    /// Ставит окошки на места внутри окна агента и сразу над ним.
    fn place(&mut self) {
        let Some(host) = self.host else { return };
        if self.drag.is_some() {
            return;
        }
        let area = host.area();
        let layout = host.layout(self.config.count, self.config.width);
        for (i, mut target) in layout.into_iter().enumerate() {
            let (width, height) = (target.right - target.left, target.bottom - target.top);
            if let Some(place) = self.config.places[i] {
                let x = if place.right { area.right - place.x - width } else { area.left + place.x };
                let y = area.bottom - place.y - height;
                target.left = x.clamp(area.left, (area.right - width).max(area.left));
                target.top = y.clamp(area.top, (area.bottom - height).max(area.top));
            }
            let slot = &self.slots[i];
            for pane in [&slot.back, &slot.front] {
                unsafe {
                    let mut old = RECT::default();
                    let _ = GetWindowRect(pane.window, &mut old);
                    let (x, y) = (target.left, target.top);
                    let resized = (old.right - old.left, old.bottom - old.top) != (width, height);
                    if resized || (old.left, old.top) != (x, y) {
                        let _ = SetWindowPos(pane.window, None, x, y, width, height, SWP_NOACTIVATE | SWP_NOZORDER);
                    }
                    raise(pane.window, &host);
                    if resized {
                        crop(pane);
                    }
                }
            }
            unsafe {
                // Порядок мог сбиться, пока окна поднимались по одному.
                if GetWindow(slot.front.window, GW_HWNDNEXT).ok() != Some(slot.back.window) {
                    let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE;
                    let _ = SetWindowPos(slot.back.window, Some(slot.front.window), 0, 0, 0, 0, flags);
                }
            }
        }
        if self.guest.is_some() {
            unsafe { raise(self.guest_window, &host) };
        }
    }

    /// Пишет только то, что меняется мышью: остальное могли поправить командой `config`.
    fn save(&self) {
        let mut config = Config::load();
        if config.count == self.config.count {
            config.width = self.config.width;
            config.places = self.config.places;
        }
        config.muted = self.config.muted;
        let _ = config.save();
    }

    fn mouse(&mut self, window: HWND, message: u32, wparam: WPARAM) {
        let Some(i) = self.slot_of(window) else { return };
        unsafe {
            let mut cursor = POINT::default();
            let mut rect = RECT::default();
            let _ = GetCursorPos(&mut cursor);
            let _ = GetWindowRect(window, &mut rect);
            match message {
                WM_LBUTTONDOWN => {
                    SetCapture(window);
                    self.drag = Some(Drag { cursor, window: POINT { x: rect.left, y: rect.top }, moved: false });
                }
                WM_MOUSEMOVE if GetCapture() == window => {
                    let Some(drag) = &mut self.drag else { return };
                    let (dx, dy) = (cursor.x - drag.cursor.x, cursor.y - drag.cursor.y);
                    drag.moved |= dx.abs().max(dy.abs()) > 5;
                    if drag.moved {
                        let (x, y) = (drag.window.x + dx, drag.window.y + dy);
                        for window in self.slots[i].windows() {
                            let flags = SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE;
                            let _ = SetWindowPos(window, None, x, y, 0, 0, flags);
                        }
                    }
                }
                WM_LBUTTONUP => {
                    let _ = ReleaseCapture();
                    let Some(drag) = self.drag.take() else { return };
                    if !drag.moved {
                        self.next_clip(i);
                    } else if let Some(host) = self.host {
                        let area = host.area();
                        let right = rect.left + rect.right > area.left + area.right;
                        let x = if right { area.right - rect.right } else { rect.left - area.left };
                        self.config.places[i] = Some(Place { right, x, y: area.bottom - rect.bottom });
                        self.place();
                        self.save();
                    }
                }
                WM_RBUTTONUP => {
                    self.dismissed = true;
                    self.sessions.end_demo();
                    self.refresh();
                }
                WM_MBUTTONUP => {
                    self.config.muted = !self.config.muted;
                    let _ = self.slots[0].front.engine.SetMuted(self.config.muted);
                    self.save();
                }
                WM_MOUSEWHEEL => {
                    let up = (wparam.0 >> 16) as i16 > 0;
                    let width = rect.right - rect.left;
                    self.config.width = Some(if up { width * 11 / 10 + 1 } else { (width * 10 / 11).max(60) });
                    self.place();
                    self.save();
                }
                _ => {}
            }
        }
    }
}

/// Заполняет слот целиком, обрезая лишнее по краям.
fn crop(pane: &Pane) {
    unsafe {
        let mut area = RECT::default();
        let (mut width, mut height) = (0, 0);
        if GetClientRect(pane.window, &mut area).is_err()
            || pane.engine.GetNativeVideoSize(Some(&mut width), Some(&mut height)).is_err()
            || height == 0
            || area.bottom == 0
        {
            return;
        }
        let ratio = (width as f32 / height as f32) / (area.right as f32 / area.bottom as f32);
        let (x, y) = if ratio > 1.0 { ((1.0 - 1.0 / ratio) / 2.0, 0.0) } else { (0.0, (1.0 - ratio) / 2.0) };
        let source = MFVideoNormalizedRect { left: x, top: y, right: 1.0 - x, bottom: 1.0 - y };
        let _ = pane.engine.UpdateVideoStream(Some(&source), Some(&area), None);
    }
}

/// Держит окошко сразу над окном агента: чужие окна закрывают их вместе.
unsafe fn raise(window: HWND, host: &Host) {
    unsafe {
        let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE;
        let topmost = |w: HWND| GetWindowLongW(w, GWL_EXSTYLE) as u32 & WS_EX_TOPMOST.0 != 0;
        // Фоновый процесс не может надёжно встать над активным окном иначе как через TOPMOST.
        let pinned = topmost(host.window);
        if host.active() && !pinned {
            if !topmost(window) {
                let _ = SetWindowPos(window, Some(HWND_TOPMOST), 0, 0, 0, 0, flags);
            }
            return;
        }
        if topmost(window) && !pinned {
            let _ = SetWindowPos(window, Some(HWND_NOTOPMOST), 0, 0, 0, 0, flags);
        }
        // Уже над окном агента, если между ними только наши окошки.
        let mut above = GetWindow(host.window, GW_HWNDPREV);
        while let Ok(next) = above {
            if next == window {
                return;
            }
            let mut class = [0u16; 16];
            let length = GetClassNameW(next, &mut class) as usize;
            if class[..length] != *PANE_CLASS.as_wide() {
                break;
            }
            above = GetWindow(next, GW_HWNDPREV);
        }
        if pinned {
            // Окно агента закреплено поверх остальных — встаём туда же.
            let _ = SetWindowPos(window, Some(HWND_TOPMOST), 0, 0, 0, 0, flags);
            return;
        }
        let after = above.ok().filter(|w| !topmost(*w)).unwrap_or(HWND_TOP);
        let _ = SetWindowPos(window, Some(after), 0, 0, 0, 0, flags);
    }
}

unsafe extern "system" fn host_event(_: HWINEVENTHOOK, event: u32, window: HWND, object: i32, _: i32, _: u32, _: u32) {
    if object != OBJID_WINDOW.0 {
        return;
    }
    let target = PLAYER.with(|cell| {
        let guard = cell.try_borrow().ok()?;
        let player = guard.as_ref()?;
        let ours = event == EVENT_SYSTEM_FOREGROUND || player.host.is_some_and(|host| host.window == window);
        ours.then_some(player.window)
    });
    if let Some(window) = target {
        let _ = unsafe { PostMessageW(Some(window), WM_FOLLOW, WPARAM(0), LPARAM(0)) };
    }
}

extern "system" fn window_proc(window: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match message {
        WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as isize),
        WM_DESTROY if PLAYER.with(|p| p.try_borrow().is_ok_and(|p| p.as_ref().is_some_and(|p| p.window == window))) => {
            unsafe { PostQuitMessage(0) };
            return LRESULT(0);
        }
        WM_COPYDATA | WM_TIMER | WM_MEDIA | WM_FOLLOW | WM_MOUSEFIRST..=WM_MOUSELAST => {}
        _ => return unsafe { DefWindowProcW(window, message, wparam, lparam) },
    }
    // SetWindowPos и ShowWindow могут вызвать нас повторно, пока плеер занят. Тогда отвечаем 0:
    // отправитель WM_COPYDATA повторит попытку.
    let done = PLAYER.with(|cell| {
        let mut guard = cell.try_borrow_mut().ok()?;
        let player = guard.as_mut()?;
        let mut answer = 0;
        match message {
            WM_COPYDATA => {
                let data = unsafe { &*(lparam.0 as *const COPYDATASTRUCT) };
                if data.dwData == MAGIC && !data.lpData.is_null() {
                    let bytes = unsafe { std::slice::from_raw_parts(data.lpData as *const u8, data.cbData as usize) };
                    if let Some(message) = Message::decode(bytes) {
                        player.receive(&message);
                        answer = 1;
                    }
                }
            }
            WM_TIMER if wparam.0 == GUEST_TIMER => player.animate(),
            WM_TIMER => player.tick(),
            WM_MEDIA => player.media_event(HWND(wparam.0 as *mut _), MF_MEDIA_ENGINE_EVENT(lparam.0 as i32)),
            WM_FOLLOW => player.refresh(),
            _ => player.mouse(window, message, wparam),
        }
        Some((answer, player.sessions.is_empty().then_some(player.window)))
    });
    let Some((answer, finished)) = done else { return LRESULT(0) };
    if let Some(main) = finished {
        let _ = unsafe { DestroyWindow(main) };
    }
    LRESULT(answer)
}
