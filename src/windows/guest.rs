//! Гость в прозрачном окне: летает от края к краю, как логотип DVD, и рассыпается.

use super::{
    host::Host,
    snap::{Snap, Sprite, bounce},
};
use std::{path::Path, time::Instant};
use windows::Win32::{
    Foundation::{COLORREF, HWND, POINT, SIZE},
    Graphics::Gdi::*,
    UI::WindowsAndMessaging::{SWP_NOACTIVATE, SWP_NOSIZE, SWP_NOZORDER, SetWindowPos, ULW_ALPHA, UpdateLayeredWindow},
};

const FLIGHT: f32 = 12.0;
const SNAP: f32 = 3.0;
const SIZE_96: i32 = 300;
const SPEED_96: f32 = 260.0;

pub struct Guest {
    snap: Snap,
    since: Instant,
    /// Откуда начинает: доля пути по каждой оси.
    from: (f32, f32),
    drawn: bool,
    canvas: Canvas,
}

/// Память, из которой Windows берёт точки окна.
struct Canvas {
    dc: HDC,
    bitmap: HBITMAP,
    old: HGDIOBJ,
    bits: *mut u32,
    side: usize,
}

impl Guest {
    pub fn new(file: &Path, host: &Host, mut random: impl FnMut() -> u64) -> Option<Self> {
        let area = host.area();
        let size = (SIZE_96 * host.dpi() / 96).min((area.right - area.left) / 2).min((area.bottom - area.top) / 2);
        let sprite = Sprite::parse(&std::fs::read(file).ok()?, size.max(1) as usize)?;
        let from = ((random() % 1000) as f32 / 500.0, (random() % 1000) as f32 / 500.0);
        let snap = Snap::new(sprite, random);
        let canvas = Canvas::new(snap.canvas())?;
        Some(Self { snap, since: Instant::now(), from, drawn: false, canvas })
    }

    /// Следующий кадр; `false`, когда гость рассыпался.
    pub fn step(&mut self, window: HWND, host: &Host) -> bool {
        let time = self.since.elapsed().as_secs_f32();
        let progress = (time - FLIGHT) / SNAP;
        if progress >= 1.0 {
            return false;
        }
        let area = host.area();
        let size = self.snap.size() as f32;
        // Щёлкнули — замирает на месте.
        let way = SPEED_96 * host.dpi() as f32 / 96.0 * time.min(FLIGHT);
        let axis = |from: f32, length: i32| {
            let free = length as f32 - size;
            bounce(from * free + way, free) as i32
        };
        let margin = self.snap.margin() as i32;
        let corner = POINT {
            x: area.left + axis(self.from.0, area.right - area.left) - margin,
            y: area.top + axis(self.from.1, area.bottom - area.top) - margin,
        };
        unsafe {
            if self.drawn && progress <= 0.0 {
                let flags = SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE;
                let _ = SetWindowPos(window, None, corner.x, corner.y, 0, 0, flags);
                return true;
            }
            self.snap.draw(progress.max(0.0), self.canvas.pixels());
            let side = self.canvas.side as i32;
            let blend = BLENDFUNCTION {
                BlendOp: AC_SRC_OVER as u8,
                SourceConstantAlpha: 255,
                AlphaFormat: AC_SRC_ALPHA as u8,
                ..Default::default()
            };
            let _ = UpdateLayeredWindow(
                window,
                None,
                Some(&corner),
                Some(&SIZE { cx: side, cy: side }),
                Some(self.canvas.dc),
                Some(&POINT::default()),
                COLORREF(0),
                Some(&blend),
                ULW_ALPHA,
            );
        }
        self.drawn = true;
        true
    }
}

impl Canvas {
    fn new(side: usize) -> Option<Self> {
        unsafe {
            let header = BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: side as i32,
                biHeight: -(side as i32), // строки сверху вниз
                biPlanes: 1,
                biBitCount: 32,
                ..Default::default()
            };
            let info = BITMAPINFO { bmiHeader: header, ..Default::default() };
            let mut bits = std::ptr::null_mut();
            let bitmap = CreateDIBSection(None, &info, DIB_RGB_COLORS, &mut bits, None, 0).ok()?;
            let dc = CreateCompatibleDC(None);
            let old = SelectObject(dc, bitmap.into());
            Some(Self { dc, bitmap, old, bits: bits.cast(), side })
        }
    }

    fn pixels(&mut self) -> &mut [u32] {
        unsafe {
            let _ = GdiFlush();
            std::slice::from_raw_parts_mut(self.bits, self.side * self.side)
        }
    }
}

impl Drop for Canvas {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.old);
            let _ = DeleteDC(self.dc);
            let _ = DeleteObject(self.bitmap.into());
        }
    }
}
