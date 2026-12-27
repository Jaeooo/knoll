//! Windows 앱의 아이콘을 PNG data URL로 꺼낸다.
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

/// 화면에서는 24~32px로 그린다. 배율 150%까지 선명한 크기다.
const SIZE_PX: i32 = 48;

/// COM을 켠 동안만 아이콘을 읽게 한다.
pub struct Icons(bool);

impl Icons {
    pub fn new() -> Self {
        // SAFETY: 성공했을 때만 같은 스레드의 Drop에서 짝을 맞춰 끈다.
        Self(unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.is_ok())
    }

    /// 레지스트리 DisplayIcon 값("경로,번호")의 아이콘
    pub fn file_icon(&self, display_icon: &str) -> Option<String> {
        let (path, index) = split_index(display_icon);
        // 네트워크 경로를 열면 다른 컴퓨터에 접속하게 되므로 건너뛴다.
        if path.is_empty() || path.starts_with(r"\\") || path.len() >= 260 {
            return None;
        }
        let mut name = [0u16; 260];
        for (to, from) in name.iter_mut().zip(path.encode_utf16()) {
            *to = from;
        }
        let mut icon = [HICON::default()];
        // SAFETY: 버퍼는 0으로 끝나고, 얻은 아이콘과 비트맵은 아래에서 한 번씩 해제한다.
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
            // 오래된 아이콘은 투명도 대신 흑백 마스크를 쓴다. 마스크의 검은 곳이 보이는 곳이다.
            if rgba.as_chunks::<4>().0.iter().all(|p| p[3] == 0) {
                for (p, m) in rgba.as_chunks_mut::<4>().0.iter_mut().zip(mask?.2.as_chunks::<4>().0) {
                    p[3] = 255 - m[0];
                }
            }
            data_url(width, height, &rgba)
        }
    }

    /// 시작 메뉴에 있는 앱의 아이콘. Store 앱은 이 방법으로만 읽을 수 있다.
    pub fn start_menu_icon(&self, app_id: &str) -> Option<String> {
        if !self.0 || app_id.is_empty() {
            return None;
        }
        // SAFETY: COM이 켜져 있고, 얻은 비트맵은 읽은 뒤 해제한다.
        let (width, height, mut rgba) = unsafe {
            let item: IShellItemImageFactory =
                SHCreateItemFromParsingName(&HSTRING::from(format!(r"shell:AppsFolder\{app_id}")), None).ok()?;
            let bitmap = item.GetImage(SIZE { cx: SIZE_PX, cy: SIZE_PX }, SIIGBF_ICONONLY).ok()?;
            let read = pixels(bitmap);
            let _ = DeleteObject(bitmap.into());
            read?
        };
        // 셸은 색에 투명도를 미리 곱해 주지만 PNG는 곱하지 않은 색을 쓴다.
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
            // SAFETY: new에서 켠 것과 짝을 이룬다.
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

/// 비트맵을 위에서 아래로 읽어 RGBA로 돌려준다.
unsafe fn pixels(bitmap: HBITMAP) -> Option<(u32, u32, Vec<u8>)> {
    let mut shape = BITMAP::default();
    // SAFETY: 구조체 크기를 함께 넘기고, 버퍼는 width*height*4 바이트로 잡는다.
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
