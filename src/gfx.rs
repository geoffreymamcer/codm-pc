//! Small drawing layer over the SDL renderer: the video texture (NV12 /
//! YUV uploaded straight to the GPU, scaled there), text and shapes.

use sdl3_sys::everything::*;
use std::collections::HashMap;
use std::ffi::{CStr, CString};

use crate::decoder::{Frame, PixFmt};

pub fn sdl_error() -> String {
    unsafe { CStr::from_ptr(SDL_GetError()).to_string_lossy().into_owned() }
}

pub type Rgba = (u8, u8, u8, u8);

pub struct VideoTexture {
    tex: *mut SDL_Texture,
    key: (u32, u32, PixFmt, bool, bool),
}

impl Drop for VideoTexture {
    fn drop(&mut self) {
        unsafe { SDL_DestroyTexture(self.tex) };
    }
}

struct TextTex {
    tex: *mut SDL_Texture,
    w: f32,
    h: f32,
    used: u64,
}

pub struct Gfx {
    pub r: *mut SDL_Renderer,
    pub video: Option<VideoTexture>,
    font: Option<fontdue::Font>,
    ui_font: Option<fontdue::Font>,
    /// Draw text with the UI font (home screen) instead of the monospace one.
    pub ui: bool,
    text: HashMap<(String, u32, Rgba, bool), TextTex>,
    frame: u64,
    pub scale: f32, // UI scale for high-DPI screens
}

fn load_font(windows: &[&str], others: &[&str]) -> Option<fontdue::Font> {
    let mut candidates: Vec<std::path::PathBuf> = Vec::new();
    if let Some(windir) = std::env::var_os("WINDIR") {
        let fonts = std::path::Path::new(&windir).join("Fonts");
        for f in windows {
            candidates.push(fonts.join(f));
        }
    }
    for f in others {
        candidates.push(f.into());
    }
    for c in candidates {
        if let Ok(bytes) = std::fs::read(&c) {
            if let Ok(font) = fontdue::Font::from_bytes(bytes, fontdue::FontSettings::default()) {
                return Some(font);
            }
        }
    }
    crate::log!("No font found, using the built-in one");
    None
}

impl Gfx {
    pub fn new(r: *mut SDL_Renderer) -> Gfx {
        unsafe { SDL_SetRenderDrawBlendMode(r, SDL_BLENDMODE_BLEND) };
        let font = load_font(
            &["consolab.ttf", "consola.ttf", "segoeuib.ttf", "arial.ttf"],
            &["/usr/share/fonts/truetype/dejavu/DejaVuSansMono-Bold.ttf", "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf"],
        );
        let ui_font = load_font(&["segoeui.ttf", "arial.ttf"], &["/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf"]);
        Gfx { r, video: None, font, ui_font, ui: false, text: HashMap::new(), frame: 0, scale: 1.0 }
    }

    pub fn output_size(&self) -> (f32, f32) {
        let (mut w, mut h) = (0, 0);
        unsafe { SDL_GetRenderOutputSize(self.r, &mut w, &mut h) };
        (w as f32, h as f32)
    }

    pub fn clear(&mut self, c: Rgba) {
        self.frame += 1;
        unsafe {
            SDL_SetRenderDrawColor(self.r, c.0, c.1, c.2, c.3);
            SDL_RenderClear(self.r);
        }
    }

    pub fn present(&mut self) {
        unsafe { SDL_RenderPresent(self.r) };
        // forget text that hasn't been drawn for a while
        let now = self.frame;
        self.text.retain(|_, t| {
            let keep = now - t.used < 120;
            if !keep {
                unsafe { SDL_DestroyTexture(t.tex) };
            }
            keep
        });
    }

    /// Uploads a decoded frame (recreating the texture when the size or
    /// format changes, e.g. when the phone rotates).
    pub fn upload(&mut self, f: &Frame) -> Result<(), String> {
        let key = (f.w, f.h, f.fmt, f.full_range, f.bt709);
        if self.video.as_ref().map(|v| v.key) != Some(key) {
            self.video = None;
            let format = match f.fmt {
                PixFmt::Nv12 => SDL_PIXELFORMAT_NV12,
                PixFmt::Yuv420p => SDL_PIXELFORMAT_IYUV,
            };
            let colorspace = match (f.bt709, f.full_range) {
                (true, false) => SDL_COLORSPACE_BT709_LIMITED,
                (true, true) => SDL_COLORSPACE_BT709_FULL,
                (false, false) => SDL_COLORSPACE_BT601_LIMITED,
                (false, true) => SDL_COLORSPACE_JPEG,
            };
            unsafe {
                let props = SDL_CreateProperties();
                SDL_SetNumberProperty(props, SDL_PROP_TEXTURE_CREATE_FORMAT_NUMBER, format.0 as i64);
                SDL_SetNumberProperty(props, SDL_PROP_TEXTURE_CREATE_ACCESS_NUMBER, SDL_TEXTUREACCESS_STREAMING.0 as i64);
                SDL_SetNumberProperty(props, SDL_PROP_TEXTURE_CREATE_WIDTH_NUMBER, f.w as i64);
                SDL_SetNumberProperty(props, SDL_PROP_TEXTURE_CREATE_HEIGHT_NUMBER, f.h as i64);
                SDL_SetNumberProperty(props, SDL_PROP_TEXTURE_CREATE_COLORSPACE_NUMBER, colorspace.0 as i64);
                let tex = SDL_CreateTextureWithProperties(self.r, props);
                SDL_DestroyProperties(props);
                if tex.is_null() {
                    return Err(format!("could not create the video texture: {}", sdl_error()));
                }
                SDL_SetTextureScaleMode(tex, SDL_SCALEMODE_LINEAR);
                self.video = Some(VideoTexture { tex, key });
            }
            crate::log!("Video texture {}x{} {:?}", f.w, f.h, f.fmt);
        }
        let tex = self.video.as_ref().unwrap().tex;
        let ok = unsafe {
            match f.fmt {
                PixFmt::Nv12 => SDL_UpdateNVTexture(
                    tex,
                    std::ptr::null(),
                    f.planes[0].as_ptr(),
                    f.pitches[0] as i32,
                    f.planes[1].as_ptr(),
                    f.pitches[1] as i32,
                ),
                PixFmt::Yuv420p => SDL_UpdateYUVTexture(
                    tex,
                    std::ptr::null(),
                    f.planes[0].as_ptr(),
                    f.pitches[0] as i32,
                    f.planes[1].as_ptr(),
                    f.pitches[1] as i32,
                    f.planes[2].as_ptr(),
                    f.pitches[2] as i32,
                ),
            }
        };
        if ok { Ok(()) } else { Err(sdl_error()) }
    }

    pub fn draw_video(&mut self, dst: SDL_FRect) {
        if let Some(v) = self.video.as_ref() {
            unsafe { SDL_RenderTexture(self.r, v.tex, std::ptr::null(), &dst) };
        }
    }

    pub fn fill_rect(&mut self, x: f32, y: f32, w: f32, h: f32, c: Rgba) {
        unsafe {
            SDL_SetRenderDrawColor(self.r, c.0, c.1, c.2, c.3);
            SDL_RenderFillRect(self.r, &SDL_FRect { x, y, w, h });
        }
    }

    #[allow(dead_code)]
    pub fn rect(&mut self, x: f32, y: f32, w: f32, h: f32, c: Rgba) {
        unsafe {
            SDL_SetRenderDrawColor(self.r, c.0, c.1, c.2, c.3);
            SDL_RenderRect(self.r, &SDL_FRect { x, y, w, h });
        }
    }

    /// Opaque rectangle with rounded corners.
    pub fn round_rect(&mut self, x: f32, y: f32, w: f32, h: f32, r: f32, c: Rgba) {
        let r = r.min(w / 2.0).min(h / 2.0);
        self.fill_rect(x + r, y, w - 2.0 * r, h, c);
        self.fill_rect(x, y + r, r, h - 2.0 * r, c);
        self.fill_rect(x + w - r, y + r, r, h - 2.0 * r, c);
        for (cx, cy) in [(x + r, y + r), (x + w - r, y + r), (x + r, y + h - r), (x + w - r, y + h - r)] {
            self.disc(cx, cy, r, c);
        }
    }

    pub fn circle(&mut self, cx: f32, cy: f32, radius: f32, thickness: f32, c: Rgba) {
        let n = ((radius * 0.8) as usize).clamp(16, 96);
        unsafe { SDL_SetRenderDrawColor(self.r, c.0, c.1, c.2, c.3) };
        let mut t = 0.0;
        while t < thickness.max(1.0) {
            let rr = radius - t;
            let pts: Vec<SDL_FPoint> = (0..=n)
                .map(|i| {
                    let a = i as f32 / n as f32 * std::f32::consts::TAU;
                    SDL_FPoint { x: cx + rr * a.cos(), y: cy + rr * a.sin() }
                })
                .collect();
            unsafe { SDL_RenderLines(self.r, pts.as_ptr(), pts.len() as i32) };
            t += 1.0;
        }
    }

    pub fn disc(&mut self, cx: f32, cy: f32, radius: f32, c: Rgba) {
        let n = ((radius * 0.8) as usize).clamp(16, 96);
        let col = SDL_FColor { r: c.0 as f32 / 255.0, g: c.1 as f32 / 255.0, b: c.2 as f32 / 255.0, a: c.3 as f32 / 255.0 };
        let mut v = Vec::with_capacity(n + 1);
        v.push(SDL_Vertex { position: SDL_FPoint { x: cx, y: cy }, color: col, tex_coord: SDL_FPoint { x: 0.0, y: 0.0 } });
        for i in 0..n {
            let a = i as f32 / n as f32 * std::f32::consts::TAU;
            v.push(SDL_Vertex {
                position: SDL_FPoint { x: cx + radius * a.cos(), y: cy + radius * a.sin() },
                color: col,
                tex_coord: SDL_FPoint { x: 0.0, y: 0.0 },
            });
        }
        let mut idx = Vec::with_capacity(n * 3);
        for i in 0..n as i32 {
            idx.extend_from_slice(&[0, 1 + i, 1 + (i + 1) % n as i32]);
        }
        unsafe { SDL_RenderGeometry(self.r, std::ptr::null_mut(), v.as_ptr(), v.len() as i32, idx.as_ptr(), idx.len() as i32) };
    }

    fn text_texture(&mut self, s: &str, px: u32, color: Rgba) -> Option<(*mut SDL_Texture, f32, f32)> {
        let key = (s.to_string(), px, color, self.ui);
        if let Some(t) = self.text.get_mut(&key) {
            t.used = self.frame;
            return Some((t.tex, t.w, t.h));
        }
        let font = if self.ui { self.ui_font.as_ref().or(self.font.as_ref()) } else { self.font.as_ref() }?;
        let size = px as f32;
        let lm = font.horizontal_line_metrics(size)?;
        let ascent = lm.ascent.ceil();
        let height = (lm.ascent - lm.descent).ceil().max(1.0) as usize;
        let glyphs: Vec<_> = s.chars().map(|ch| font.rasterize(ch, size)).collect();
        let width = glyphs.iter().map(|(m, _)| m.advance_width).sum::<f32>().ceil().max(1.0) as usize;
        let mut buf = vec![0u8; width * height * 4];
        let mut pen = 0.0f32;
        for (m, bmp) in &glyphs {
            let x0 = (pen + m.xmin as f32).round() as i32;
            let y0 = (ascent - m.height as f32 - m.ymin as f32).round() as i32;
            for gy in 0..m.height {
                for gx in 0..m.width {
                    let (x, y) = (x0 + gx as i32, y0 + gy as i32);
                    if x < 0 || y < 0 || x as usize >= width || y as usize >= height {
                        continue;
                    }
                    let a = bmp[gy * m.width + gx];
                    let i = (y as usize * width + x as usize) * 4;
                    if a > buf[i + 3] {
                        buf[i..i + 4].copy_from_slice(&[color.0, color.1, color.2, (a as u32 * color.3 as u32 / 255) as u8]);
                    }
                }
            }
            pen += m.advance_width;
        }
        unsafe {
            let tex = SDL_CreateTexture(self.r, SDL_PIXELFORMAT_ABGR8888, SDL_TEXTUREACCESS_STATIC, width as i32, height as i32);
            if tex.is_null() {
                return None;
            }
            SDL_SetTextureBlendMode(tex, SDL_BLENDMODE_BLEND);
            SDL_UpdateTexture(tex, std::ptr::null(), buf.as_ptr().cast(), (width * 4) as i32);
            let (w, h) = (width as f32, height as f32);
            self.text.insert(key, TextTex { tex, w, h, used: self.frame });
            Some((tex, w, h))
        }
    }

    /// Size of a text line in pixels.
    pub fn measure(&mut self, s: &str, px: f32) -> (f32, f32) {
        let px = (px * self.scale).round() as u32;
        match self.text_texture(s, px, (255, 255, 255, 255)) {
            Some((_, w, h)) => (w, h),
            None => (s.len() as f32 * 8.0 * (px as f32 / 16.0).max(1.0), 8.0 * (px as f32 / 16.0).max(1.0)),
        }
    }

    /// Draws a line of text; with `bg`, on a dark box like the Python version.
    pub fn text(&mut self, s: &str, x: f32, y: f32, px: f32, color: Rgba, bg: bool) -> (f32, f32) {
        if s.is_empty() {
            return (0.0, 0.0);
        }
        let px = (px * self.scale).round() as u32;
        match self.text_texture(s, px, color) {
            Some((tex, w, h)) => {
                if bg {
                    self.fill_rect(x, y, w + 6.0, h + 2.0, (0, 0, 0, 150));
                }
                unsafe { SDL_RenderTexture(self.r, tex, std::ptr::null(), &SDL_FRect { x: x + 3.0, y: y + 1.0, w, h }) };
                (w + 6.0, h + 2.0)
            }
            None => {
                // built-in 8x8 font, scaled
                let k = (px as f32 / 12.0).max(1.0).round();
                let (w, h) = (s.len() as f32 * 8.0 * k, 8.0 * k);
                if bg {
                    self.fill_rect(x, y, w + 6.0, h + 4.0, (0, 0, 0, 150));
                }
                let c = CString::new(s.replace('\0', "")).unwrap_or_default();
                unsafe {
                    SDL_SetRenderScale(self.r, k, k);
                    SDL_SetRenderDrawColor(self.r, color.0, color.1, color.2, color.3);
                    SDL_RenderDebugText(self.r, (x + 3.0) / k, (y + 2.0) / k, c.as_ptr());
                    SDL_SetRenderScale(self.r, 1.0, 1.0);
                }
                (w + 6.0, h + 4.0)
            }
        }
    }
}

impl Drop for Gfx {
    fn drop(&mut self) {
        self.video = None;
        for (_, t) in self.text.drain() {
            unsafe { SDL_DestroyTexture(t.tex) };
        }
    }
}
