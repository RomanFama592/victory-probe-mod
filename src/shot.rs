//! Screenshots of the game window's picture, for comparing runs by eye.
//!
//! Taken from the screen (what is shown, as `CopyFromScreen` sees it), not
//! from the window's own surface: the layer presents through a flip-model
//! swap chain, which a window DC does not hold. So the game window must be
//! visible, and the menu and its messages are hidden for the moment of the
//! copy. Saved as 24-bit BMP: no encoder to carry, any viewer opens it.

use std::path::Path;
use std::time::Duration;

use windows_sys::Win32::Foundation::{POINT, RECT};
use windows_sys::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BitBlt, CAPTUREBLT, ClientToScreen, CreateCompatibleBitmap, CreateCompatibleDC,
    DIB_RGB_COLORS, DeleteDC, DeleteObject, GetDC, GetDIBits, ReleaseDC, SRCCOPY, SelectObject,
};
use windows_sys::Win32::UI::WindowsAndMessaging::GetClientRect;

use crate::game;

/// The game window's client area, to `file` (folders made as needed).
pub fn take(file: &Path) -> Result<(), String> {
    let game = game::snapshot().and_then(|s| s.game).ok_or("no game window")?;
    crate::overlay::hide_for_shot();
    std::thread::sleep(Duration::from_millis(150));
    let mut origin = POINT { x: 0, y: 0 };
    // SAFETY: a zeroed RECT is valid; plain calls.
    let mut r: RECT = unsafe { std::mem::zeroed() };
    unsafe {
        GetClientRect(game, &mut r);
        ClientToScreen(game, &mut origin);
    }
    let (w, h) = (r.right, r.bottom);
    if w <= 0 || h <= 0 {
        return Err("the game window has no size (minimised?)".into());
    }
    let stride = ((w * 3 + 3) & !3) as usize;
    let mut pixels = vec![0u8; stride * h as usize];
    // SAFETY: GDI objects made, used and freed here; the buffer holds `h` rows of `stride` bytes.
    let copied = unsafe {
        let screen = GetDC(std::ptr::null_mut());
        let mem = CreateCompatibleDC(screen);
        let bmp = CreateCompatibleBitmap(screen, w, h);
        let old = SelectObject(mem, bmp);
        let blit = BitBlt(mem, 0, 0, w, h, screen, origin.x, origin.y, SRCCOPY | CAPTUREBLT);
        SelectObject(mem, old);
        let mut info: BITMAPINFO = std::mem::zeroed();
        info.bmiHeader = header(w, h);
        let rows = GetDIBits(mem, bmp, 0, h as u32, pixels.as_mut_ptr().cast(), &mut info, DIB_RGB_COLORS);
        DeleteObject(bmp);
        DeleteDC(mem);
        ReleaseDC(std::ptr::null_mut(), screen);
        blit != 0 && rows == h
    };
    if !copied {
        return Err("the screen copy failed".into());
    }
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    std::fs::write(file, bmp_file(w, h, &pixels)).map_err(|e| e.to_string())
}

fn header(w: i32, h: i32) -> BITMAPINFOHEADER {
    BITMAPINFOHEADER {
        biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
        biWidth: w,
        // Positive: rows bottom-up, as a BMP file keeps them.
        biHeight: h,
        biPlanes: 1,
        biBitCount: 24,
        biCompression: BI_RGB,
        biSizeImage: 0,
        biXPelsPerMeter: 0,
        biYPelsPerMeter: 0,
        biClrUsed: 0,
        biClrImportant: 0,
    }
}

/// A BMP file: the 14-byte file header, the info header, the rows.
fn bmp_file(w: i32, h: i32, pixels: &[u8]) -> Vec<u8> {
    let info = header(w, h);
    let offset = 14 + info.biSize;
    let mut out = Vec::with_capacity(offset as usize + pixels.len());
    out.extend_from_slice(b"BM");
    out.extend_from_slice(&(offset + pixels.len() as u32).to_le_bytes());
    out.extend_from_slice(&[0; 4]);
    out.extend_from_slice(&offset.to_le_bytes());
    for v in [info.biSize, w as u32, h as u32] {
        out.extend_from_slice(&v.to_le_bytes());
    }
    out.extend_from_slice(&info.biPlanes.to_le_bytes());
    out.extend_from_slice(&info.biBitCount.to_le_bytes());
    for v in [info.biCompression, 0, 0, 0, 0, 0] {
        out.extend_from_slice(&v.to_le_bytes());
    }
    out.extend_from_slice(pixels);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_bmp_has_its_headers_and_sizes() {
        let (w, h) = (3, 2);
        let stride = ((w * 3 + 3) & !3) as usize;
        let f = bmp_file(w, h, &vec![7u8; stride * h as usize]);
        assert_eq!(&f[..2], b"BM");
        assert_eq!(u32::from_le_bytes(f[2..6].try_into().unwrap()) as usize, f.len());
        assert_eq!(u32::from_le_bytes(f[10..14].try_into().unwrap()), 54);
        assert_eq!(u32::from_le_bytes(f[14..18].try_into().unwrap()), 40);
        assert_eq!(f.len(), 54 + 12 * 2);
    }
}
