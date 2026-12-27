//! 부드러운 가장자리를 직접 계산해 그리는 작은 캔버스.
//! GDI+나 Direct2D를 불러오지 않아 메모리를 아낍니다. 그리는 동안에만 존재합니다.

use std::mem::{size_of, zeroed};
use std::ptr::null_mut;
use windows_sys::Win32::Foundation::RECT;
use windows_sys::Win32::Graphics::Gdi::*;

/// 0xRRGGBB
pub type Rgb = u32;

fn colorref(c: Rgb) -> u32 {
    (c & 0xFF) << 16 | (c & 0xFF00) | (c >> 16 & 0xFF)
}

pub struct Canvas {
    pub dc: HDC,
    pub bmp: HBITMAP,
    old: HGDIOBJ,
    bits: *mut u32,
    pub w: i32,
    pub h: i32,
}

impl Canvas {
    pub fn new(w: i32, h: i32) -> Option<Canvas> {
        if w <= 0 || h <= 0 {
            return None;
        }
        unsafe {
            let mut bi: BITMAPINFO = zeroed();
            bi.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
            bi.bmiHeader.biWidth = w;
            bi.bmiHeader.biHeight = -h;
            bi.bmiHeader.biPlanes = 1;
            bi.bmiHeader.biBitCount = 32;
            let dc = CreateCompatibleDC(null_mut());
            if dc.is_null() {
                return None;
            }
            let mut bits = null_mut();
            let bmp = CreateDIBSection(dc, &bi, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
            if bmp.is_null() {
                DeleteDC(dc);
                return None;
            }
            let old = SelectObject(dc, bmp);
            SetBkMode(dc, TRANSPARENT as _);
            Some(Canvas { dc, bmp, old, bits: bits as *mut u32, w, h })
        }
    }

    pub fn pixels(&mut self) -> &mut [u32] {
        unsafe {
            GdiFlush();
            std::slice::from_raw_parts_mut(self.bits, (self.w * self.h) as usize)
        }
    }

    pub fn clear(&mut self, c: Rgb) {
        self.pixels().fill(c);
    }

    pub fn round_rect(&mut self, r: RECT, radius: f32, c: Rgb) {
        let (w, h) = (self.w, self.h);
        let px = self.pixels();
        for y in r.top.max(0)..r.bottom.min(h) {
            for x in r.left.max(0)..r.right.min(w) {
                let a = coverage(&r, radius, x, y);
                let p = &mut px[(y * w + x) as usize];
                *p = blend(*p, c, a);
            }
        }
    }

    /// 0~100 값을 꺾은선과 옅은 채움으로 그립니다. 오른쪽 끝이 최신 값입니다.
    pub fn graph(&mut self, r: RECT, values: &[u8], cap: usize, thick: f32, c: Rgb) {
        if values.len() < 2 {
            return;
        }
        let (w, gh) = (self.w, (r.bottom - r.top) as f32);
        let step = (r.right - r.left - 1) as f32 / (cap - 1) as f32;
        let start = r.right as f32 - 1.0 - step * (values.len() - 1) as f32;
        let y_of = |v: u8| r.top as f32 + gh * (1.0 - v as f32 / 100.0);
        let px = self.pixels();
        for x in (start.ceil() as i32).max(r.left)..r.right {
            let t = ((x as f32 - start) / step).max(0.0);
            let i = (t as usize).min(values.len() - 2);
            let (a, b) = (y_of(values[i]), y_of(values[i + 1]));
            let y0 = a + (b - a) * (t - i as f32).min(1.0);
            // 가파른 구간에서도 선 굵기가 일정해 보이도록 기울기로 보정합니다.
            let half = thick / 2.0 * (1.0 + ((b - a) / step).powi(2)).sqrt();
            for y in r.top..r.bottom {
                let yc = y as f32 + 0.5;
                let line = (half + 0.5 - (yc - y0).abs()).clamp(0.0, 1.0);
                let fill = if yc > y0 { 0.16 } else { 0.0 };
                let p = &mut px[(y * w + x) as usize];
                *p = blend(*p, c, line.max(fill));
            }
        }
    }

    pub fn dashes(&mut self, x0: i32, x1: i32, y: i32, dash: i32, c: Rgb) {
        let mut x = x0;
        while x < x1 {
            let r = RECT { left: x, top: y, right: (x + dash).min(x1), bottom: y + 1 };
            self.round_rect(r, 0.0, c);
            x += dash * 2;
        }
    }

    pub fn text(&mut self, s: &str, mut r: RECT, font: HFONT, c: Rgb, align: u32) {
        // 빈 문자열을 넘기면 DrawTextW가 잘못된 주소를 읽을 수 있습니다.
        if s.is_empty() {
            return;
        }
        let t: Vec<u16> = s.encode_utf16().collect();
        unsafe {
            let old = SelectObject(self.dc, font);
            SetTextColor(self.dc, colorref(c));
            let flags = align | DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX | DT_END_ELLIPSIS;
            DrawTextW(self.dc, t.as_ptr(), t.len() as i32, &mut r, flags);
            SelectObject(self.dc, old);
        }
    }
}

impl Drop for Canvas {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.old);
            DeleteObject(self.bmp);
            DeleteDC(self.dc);
        }
    }
}

/// 픽셀 (x, y)가 둥근 사각형에 덮이는 비율(0~1).
pub fn coverage(r: &RECT, radius: f32, x: i32, y: i32) -> f32 {
    let (hw, hh) = ((r.right - r.left) as f32 / 2.0, (r.bottom - r.top) as f32 / 2.0);
    let rad = radius.min(hw).min(hh);
    let dx = (x as f32 + 0.5 - r.left as f32 - hw).abs() - hw + rad;
    let dy = (y as f32 + 0.5 - r.top as f32 - hh).abs() - hh + rad;
    let d = dx.max(0.0).hypot(dy.max(0.0)) + dx.max(dy).min(0.0) - rad;
    (0.5 - d).clamp(0.0, 1.0)
}

pub fn blend(bg: u32, fg: Rgb, a: f32) -> u32 {
    let a = (a * 256.0) as u32;
    let mix = |s: u32| ((bg >> s & 0xFF) * (256 - a) + (fg >> s & 0xFF) * a) >> 8;
    mix(16) << 16 | mix(8) << 8 | mix(0)
}
