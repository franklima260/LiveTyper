//! Tray icons: the same images and colors as the Linux tray (`src/linux/tray.rs`).
//!
//! `assets/tray-icon.png` is white when LiveTyper is ready, red while recording and amber while
//! finishing. `assets/tray-icon-muted.png` shows when dictation is paused, the microphone is closed,
//! or LiveTyper cannot dictate. If an image cannot be read, the drawn microphone shows instead.

use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateBitmap, CreateDIBSection, DIB_RGB_COLORS,
    DeleteObject,
};
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_WICPixelFormat32bppPBGRA, IWICImagingFactory,
    WICBitmapDitherTypeNone, WICBitmapInterpolationModeHighQualityCubic,
    WICBitmapPaletteTypeCustom, WICDecodeMetadataCacheOnDemand,
};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateIconIndirect, DestroyIcon, GetSystemMetrics, HICON, ICONINFO, SM_CXSMICON,
};
use windows::core::Result;

use crate::icon_shape;

const ICON_PNG: &[u8] = include_bytes!("../assets/tray-icon.png");
const MUTED_ICON_PNG: &[u8] = include_bytes!("../assets/tray-icon-muted.png");

const WHITE: [u8; 3] = [255, 255, 255];
const RED: [u8; 3] = [229, 72, 77];
const AMBER: [u8; 3] = [245, 165, 36];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IconState {
    /// Ready: the Talk Key starts a Dictation.
    Ready,
    Recording,
    /// The last Recast runs, or the text is pasted.
    Busy,
    /// Paused, microphone closed, or LiveTyper cannot dictate.
    Muted,
}

pub struct Icons {
    ready: HICON,
    recording: HICON,
    busy: HICON,
    muted: HICON,
}

impl Icons {
    pub fn new() -> Result<Icons> {
        let size = unsafe { GetSystemMetrics(SM_CXSMICON) }.max(16) as u32;
        // WIC needs COM on this thread. Another mode set earlier is fine too.
        let _ = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        Ok(Icons {
            ready: make_icon(ICON_PNG, size, WHITE)?,
            recording: make_icon(ICON_PNG, size, RED)?,
            busy: make_icon(ICON_PNG, size, AMBER)?,
            muted: make_icon(MUTED_ICON_PNG, size, WHITE)?,
        })
    }

    pub fn get(&self, state: IconState) -> HICON {
        match state {
            IconState::Ready => self.ready,
            IconState::Recording => self.recording,
            IconState::Busy => self.busy,
            IconState::Muted => self.muted,
        }
    }
}

impl Drop for Icons {
    fn drop(&mut self) {
        for icon in [self.ready, self.recording, self.busy, self.muted] {
            let _ = unsafe { DestroyIcon(icon) };
        }
    }
}

/// The icon from `png`, scaled to `size`, tinted, as an HICON.
fn make_icon(png: &[u8], size: u32, tint: [u8; 3]) -> Result<HICON> {
    let pixels = match png_pixels(png, size) {
        Ok(pixels) => tinted(pixels, tint),
        Err(e) => {
            log::warn!("tray icon image: {e}; using the built-in microphone");
            drawn_microphone(size, tint)
        }
    };
    icon_from_pixels(&pixels, size)
}

/// Premultiplied BGRA pixels of `png` at `size`×`size`, row by row from the top.
fn png_pixels(png: &[u8], size: u32) -> Result<Vec<u8>> {
    unsafe {
        let factory: IWICImagingFactory =
            CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
        let stream = factory.CreateStream()?;
        stream.InitializeFromMemory(png)?;
        let decoder = factory.CreateDecoderFromStream(
            &stream,
            std::ptr::null(),
            WICDecodeMetadataCacheOnDemand,
        )?;
        let frame = decoder.GetFrame(0)?;
        // Premultiply before scaling, so that transparent pixels do not darken the edges.
        let converter = factory.CreateFormatConverter()?;
        converter.Initialize(
            &frame,
            &GUID_WICPixelFormat32bppPBGRA,
            WICBitmapDitherTypeNone,
            None,
            0.0,
            WICBitmapPaletteTypeCustom,
        )?;
        let scaler = factory.CreateBitmapScaler()?;
        scaler.Initialize(
            &converter,
            size,
            size,
            WICBitmapInterpolationModeHighQualityCubic,
        )?;
        let mut pixels = vec![0u8; (size * size * 4) as usize];
        scaler.CopyPixels(std::ptr::null(), size * 4, &mut pixels)?;
        Ok(pixels)
    }
}

/// Multiplies each color channel by `tint`, as the Linux tray does. The images are white, so a
/// white tint keeps them and red or amber colors them.
fn tinted(mut bgra: Vec<u8>, tint: [u8; 3]) -> Vec<u8> {
    let scale = |value: u8, tint: u8| (u16::from(value) * u16::from(tint) / 255) as u8;
    for p in bgra.as_chunks_mut::<4>().0 {
        p[0] = scale(p[0], tint[2]);
        p[1] = scale(p[1], tint[1]);
        p[2] = scale(p[2], tint[0]);
    }
    bgra
}

/// The drawn microphone in premultiplied BGRA, for when an image cannot be read.
fn drawn_microphone(size: u32, rgb: [u8; 3]) -> Vec<u8> {
    let mut out = Vec::with_capacity((size * size * 4) as usize);
    for alpha in icon_shape::alpha(size as usize) {
        out.extend([
            (f32::from(rgb[2]) * alpha) as u8,
            (f32::from(rgb[1]) * alpha) as u8,
            (f32::from(rgb[0]) * alpha) as u8,
            (alpha * 255.0) as u8,
        ]);
    }
    out
}

fn icon_from_pixels(bgra: &[u8], size: u32) -> Result<HICON> {
    unsafe {
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: size as i32,
                biHeight: -(size as i32), // top-down
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits = std::ptr::null_mut();
        let color = CreateDIBSection(None, &info, DIB_RGB_COLORS, &mut bits, None, 0)?;
        std::slice::from_raw_parts_mut(bits as *mut u8, bgra.len()).copy_from_slice(bgra);
        let mask = CreateBitmap(size as i32, size as i32, 1, 1, None);
        let icon = CreateIconIndirect(&ICONINFO {
            fIcon: true.into(),
            hbmMask: mask,
            hbmColor: color,
            ..Default::default()
        });
        let _ = DeleteObject(color.into());
        let _ = DeleteObject(mask.into());
        icon
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_tray_images_decode_at_tray_sizes() {
        let _ = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        for png in [ICON_PNG, MUTED_ICON_PNG] {
            for size in [16, 20, 24, 32] {
                let pixels = png_pixels(png, size).expect("the PNG decodes");
                assert_eq!(pixels.len(), (size * size * 4) as usize);
                // The icon has visible pixels and transparent corners.
                assert!(pixels.as_chunks::<4>().0.iter().any(|p| p[3] > 200));
                assert_eq!(pixels[3], 0);
            }
        }
    }

    #[test]
    fn tinting_white_gives_the_linux_colors() {
        // One opaque white pixel and one half-covered (premultiplied) white pixel.
        let red = tinted(vec![255, 255, 255, 255, 128, 128, 128, 128], RED);
        assert_eq!(&red[..4], &[77, 72, 229, 255]);
        assert_eq!(&red[4..], &[38, 36, 114, 128]);
        assert_eq!(
            tinted(vec![255, 255, 255, 255], WHITE),
            vec![255, 255, 255, 255]
        );
    }

    #[test]
    fn the_fallback_microphone_has_the_right_size() {
        assert_eq!(drawn_microphone(16, AMBER).len(), 16 * 16 * 4);
    }
}
