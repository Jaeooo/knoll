//! Extracts Windows app icons as PNG data URLs.
use base64::{Engine, engine::general_purpose::STANDARD};
use std::{ffi::c_void, mem::size_of};
use windows::Win32::Foundation::SIZE;
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAP, BITMAPINFO, BITMAPINFOHEADER, DIB_RGB_COLORS, DeleteObject, GetDC, GetDIBits, GetObjectW, HBITMAP, ReleaseDC,
};
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize};
use windows::Win32::UI::Shell::{IShellItemImageFactory, SHCreateItemFromParsingName, SIIGBF_ICONONLY};
use windows::Win32::UI::WindowsAndMessaging::{DestroyIcon, GetIconInfo, HICON, ICONINFO, PrivateExtractIconsW};
use windows::core::HSTRING;

/// The page draws them at 24 to 32px. This size stays sharp up to 150% scaling.
const SIZE_PX: i32 = 48;

/// Allows reading icons only while COM is on.
pub struct Icons(bool);

impl Icons {
    pub fn new() -> Self {
        // SAFETY: turned off in Drop on the same thread, and only if this succeeded.
        Self(unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.is_ok())
    }

    /// The icon for a registry DisplayIcon value ("path,number")
    pub fn file_icon(&self, display_icon: &str) -> Option<String> {
        let (path, index) = split_index(display_icon);
        // Opening a network path would connect to another computer, so skip it.
        if path.is_empty() || path.starts_with(r"\\") || path.len() >= 260 {
            return None;
        }
        let mut name = [0u16; 260];
        for (to, from) in name.iter_mut().zip(path.encode_utf16()) {
            *to = from;
        }
        let mut icon = [HICON::default()];
        // SAFETY: the buffer ends with 0, and the icon and bitmaps we get are each released once below.
        unsafe {
            PrivateExtractIconsW(&name, index, SIZE_PX, SIZE_PX, Some(&mut icon), None, 0);
            if icon[0].is_invalid() {
                return None;
            }
            let mut info = ICONINFO::default();
            let read = GetIconInfo(icon[0], &mut info);
            let _ = DestroyIcon(icon[0]);
            read.ok()?;
            let color = pixels(info.hbmColor);
            let mask = pixels(info.hbmMask);
            let _ = DeleteObject(info.hbmColor.into());
            let _ = DeleteObject(info.hbmMask.into());
            let (width, height, mut rgba) = color?;
            // Old icons use a black and white mask instead of transparency. Black areas of the mask are visible.
            if rgba.as_chunks::<4>().0.iter().all(|p| p[3] == 0) {
                for (p, m) in rgba.as_chunks_mut::<4>().0.iter_mut().zip(mask?.2.as_chunks::<4>().0) {
                    p[3] = 255 - m[0];
                }
            }
            data_url(width, height, &rgba)
        }
    }

    /// The icon of an app in the Start menu. Store apps can only be read this way.
    pub fn start_menu_icon(&self, app_id: &str) -> Option<String> {
        if !self.0 || app_id.is_empty() {
            return None;
        }
        // SAFETY: COM is on, and the bitmap we get is released after reading.
        let (width, height, mut rgba) = unsafe {
            let item: IShellItemImageFactory =
                SHCreateItemFromParsingName(&HSTRING::from(format!(r"shell:AppsFolder\{app_id}")), None).ok()?;
            let bitmap = item.GetImage(SIZE { cx: SIZE_PX, cy: SIZE_PX }, SIIGBF_ICONONLY).ok()?;
            let read = pixels(bitmap);
            let _ = DeleteObject(bitmap.into());
            read?
        };
        // The shell returns colors already multiplied by alpha, but PNG uses unmultiplied colors.
        for p in rgba.as_chunks_mut::<4>().0.iter_mut().filter(|p| p[3] > 0) {
            let alpha = p[3] as u32;
            for c in &mut p[..3] {
                *c = (*c as u32 * 255 / alpha).min(255) as u8;
            }
        }
        data_url(width, height, &rgba)
    }
}

impl Drop for Icons {
    fn drop(&mut self) {
        if self.0 {
            // SAFETY: pairs with the one turned on in new.
            unsafe { CoUninitialize() };
        }
    }
}

fn split_index(value: &str) -> (&str, i32) {
    let value = value.trim();
    let (path, index) = match value.rsplit_once(',') {
        Some((path, index)) => match index.trim().parse() {
            Ok(index) => (path, index),
            Err(_) => (value, 0),
        },
        None => (value, 0),
    };
    (path.trim().trim_matches('"'), index)
}

/// Reads a bitmap from top to bottom and returns RGBA.
unsafe fn pixels(bitmap: HBITMAP) -> Option<(u32, u32, Vec<u8>)> {
    let mut shape = BITMAP::default();
    // SAFETY: the struct size is passed along, and the buffer has width*height*4 bytes.
    unsafe {
        if GetObjectW(bitmap.into(), size_of::<BITMAP>() as i32, Some(&mut shape as *mut _ as *mut c_void)) == 0 {
            return None;
        }
        let (width, height) = (shape.bmWidth, shape.bmHeight);
        if !(1..=256).contains(&width) || !(1..=256).contains(&height) {
            return None;
        }
        let mut info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                biHeight: -height,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut data = vec![0u8; (width * height * 4) as usize];
        let screen = GetDC(None);
        let rows = GetDIBits(screen, bitmap, 0, height as u32, Some(data.as_mut_ptr().cast()), &mut info, DIB_RGB_COLORS);
        ReleaseDC(None, screen);
        for p in data.as_chunks_mut::<4>().0 {
            p.swap(0, 2);
        }
        (rows == height).then_some((width as u32, height as u32, data))
    }
}

fn data_url(width: u32, height: u32, rgba: &[u8]) -> Option<String> {
    if rgba.as_chunks::<4>().0.iter().all(|p| p[3] == 0) {
        return None;
    }
    let mut file = vec![];
    let mut encoder = png::Encoder::new(&mut file, width, height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.write_header().ok()?.write_image_data(rgba).ok()?;
    Some(format!("data:image/png;base64,{}", STANDARD.encode(file)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_display_icon() {
        assert_eq!(split_index(r#""C:\a b\x.exe",-101"#), (r"C:\a b\x.exe", -101));
        assert_eq!(split_index(r"C:\a,b\x.ico"), (r"C:\a,b\x.ico", 0));
        assert_eq!(split_index(""), ("", 0));
    }

    #[test]
    fn reads_an_icon_and_refuses_network_paths() {
        let icons = Icons::new();
        assert!(icons.file_icon(r"C:\Windows\explorer.exe,0").unwrap().starts_with("data:image/png"));
        assert_eq!(icons.file_icon(r"\\server\share\x.exe"), None);
        assert_eq!(icons.file_icon(r"C:\없는파일.exe"), None);
    }
}
