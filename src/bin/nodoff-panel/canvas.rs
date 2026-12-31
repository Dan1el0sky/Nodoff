// Copyright (C) 2026 Dan1el0sky
// SPDX-License-Identifier: GPL-3.0-only

//! A thin layer over Direct2D that draws into a transparent window.
//! Software rendering on purpose: no graphics driver gets loaded into this process.

use windows::core::{w, Result, BOOL, PCWSTR};
use windows::Win32::Foundation::{COLORREF, HWND, POINT, RECT, SIZE};
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::UI::WindowsAndMessaging::{UpdateLayeredWindow, ULW_ALPHA};
use windows_numerics::{Matrix3x2, Vector2};

use crate::shared::high_contrast;

#[derive(Clone, Copy)]
pub struct Rgba(pub f32, pub f32, pub f32, pub f32);

impl Rgba {
    pub const fn hex(v: u32) -> Rgba {
        Rgba(((v >> 16) & 255) as f32 / 255.0, ((v >> 8) & 255) as f32 / 255.0, (v & 255) as f32 / 255.0, 1.0)
    }
    pub fn alpha(self, a: f32) -> Rgba {
        Rgba(self.0, self.1, self.2, self.3 * a.clamp(0.0, 1.0))
    }
    pub fn mix(self, to: Rgba, t: f32) -> Rgba {
        let t = t.clamp(0.0, 1.0);
        let m = |a: f32, b: f32| a + (b - a) * t;
        Rgba(m(self.0, to.0), m(self.1, to.1), m(self.2, to.2), m(self.3, to.3))
    }
    fn d2d(self) -> D2D1_COLOR_F {
        D2D1_COLOR_F { r: self.0, g: self.1, b: self.2, a: self.3 }
    }
}

#[derive(Clone, Copy)]
pub struct Palette {
    pub panel: Rgba,
    pub raise: Rgba,
    pub line: Rgba,
    pub text: Rgba,
    pub sub: Rgba,
    pub mute: Rgba,
    pub lamp: Rgba,
    pub amber: Rgba,
    /// "It sees you."
    pub good: Rgba,
    /// High contrast: controls get outlines, since their fills hardly differ from the background.
    pub contrast: bool,
}

pub const DARK: Palette = Palette {
    panel: Rgba::hex(0x222225),
    raise: Rgba::hex(0x2d2d31),
    line: Rgba(1.0, 1.0, 1.0, 0.075),
    text: Rgba::hex(0xf3f3f4),
    sub: Rgba::hex(0xb8b8bd),
    mute: Rgba::hex(0x95959c),
    lamp: Rgba::hex(0xff5a5f),
    amber: Rgba::hex(0xe8b04b),
    good: Rgba::hex(0x5ccf6e),
    contrast: false,
};

pub const LIGHT: Palette = Palette {
    panel: Rgba::hex(0xffffff),
    raise: Rgba::hex(0xeeeef0),
    line: Rgba(0.0, 0.0, 0.0, 0.085),
    text: Rgba::hex(0x19191b),
    sub: Rgba::hex(0x4b4b51),
    mute: Rgba::hex(0x6d6d74),
    lamp: Rgba::hex(0xd9363e),
    amber: Rgba::hex(0xa8690a),
    good: Rgba::hex(0x2e8b41),
    contrast: false,
};

/// The theme's colours, or Windows' own where high contrast is on.
pub fn palette(light: bool) -> Palette {
    if !high_contrast() {
        return if light { LIGHT } else { DARK };
    }
    // Windows keeps a colour as blue, green, red.
    let system = |index| {
        let color = unsafe { GetSysColor(index) };
        Rgba::hex((color & 0xff) << 16 | (color & 0xff00) | (color >> 16 & 0xff))
    };
    let (back, text) = (system(COLOR_WINDOW), system(COLOR_WINDOWTEXT));
    Palette {
        panel: back,
        raise: back.mix(text, 0.14),
        line: back.mix(text, 0.4),
        text,
        sub: text,
        mute: text,
        lamp: system(COLOR_HIGHLIGHT),
        amber: system(COLOR_HOTLIGHT),
        good: text,
        contrast: true,
    }
}

#[derive(Clone, Copy)]
pub enum Font {
    Body,
    Small,
    SmallBold,
    Title,
    Count,
    Large,
}

/// One step of an outline, in the caller's units.
pub enum Seg {
    Move(f32, f32),
    Line(f32, f32),
    Quad(f32, f32, f32, f32),
    Cubic(f32, f32, f32, f32, f32, f32),
    /// Radius, end point, clockwise, larger than half a turn.
    Arc(f32, f32, f32, bool, bool),
}

pub struct Canvas {
    factory: ID2D1Factory,
    target: ID2D1DCRenderTarget,
    brush: ID2D1SolidColorBrush,
    round: ID2D1StrokeStyle,
    write: IDWriteFactory,
    fonts: [IDWriteTextFormat; 6],
    dc: HDC,
    bitmap: HBITMAP,
    #[cfg_attr(not(feature = "preview"), allow(dead_code))]
    bits: *mut u8,
    pub width: i32,
    pub height: i32,
    /// Applied on top of everything drawn.
    pub fade: f32,
    base: Matrix3x2,
}

impl Canvas {
    pub fn new(width: i32, height: i32) -> Result<Canvas> {
        unsafe {
            let factory: ID2D1Factory = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            let target = factory.CreateDCRenderTarget(&D2D1_RENDER_TARGET_PROPERTIES {
                r#type: D2D1_RENDER_TARGET_TYPE_SOFTWARE,
                pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED },
                dpiX: 96.0,
                dpiY: 96.0,
                ..Default::default()
            })?;
            let dc = CreateCompatibleDC(None);
            let info = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: width,
                    biHeight: -height,
                    biPlanes: 1,
                    biBitCount: 32,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits = std::ptr::null_mut();
            let bitmap = CreateDIBSection(None, &info, DIB_RGB_COLORS, &mut bits, None, 0)?;
            SelectObject(dc, bitmap.into());
            target.BindDC(dc, &RECT { left: 0, top: 0, right: width, bottom: height })?;
            target.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            let brush = target.CreateSolidColorBrush(&DARK.text.d2d(), None)?;
            let round = factory.CreateStrokeStyle(
                &D2D1_STROKE_STYLE_PROPERTIES {
                    startCap: D2D1_CAP_STYLE_ROUND,
                    endCap: D2D1_CAP_STYLE_ROUND,
                    dashCap: D2D1_CAP_STYLE_ROUND,
                    lineJoin: D2D1_LINE_JOIN_ROUND,
                    miterLimit: 1.0,
                    dashStyle: D2D1_DASH_STYLE_SOLID,
                    dashOffset: 0.0,
                },
                None,
            )?;
            let write: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
            let font = |family: PCWSTR, weight: DWRITE_FONT_WEIGHT, size: f32| -> Result<IDWriteTextFormat> {
                let f = write.CreateTextFormat(family, None, weight, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_STRETCH_NORMAL, size, w!("en-us"))?;
                f.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
                f.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
                Ok(f)
            };
            // The variable fonts come with Windows 11; Windows 10 has plain Segoe UI.
            let text = installed(&write, w!("Segoe UI Variable Text"), w!("Segoe UI"));
            let display = installed(&write, w!("Segoe UI Variable Display"), w!("Segoe UI"));
            let fonts = [
                font(text, DWRITE_FONT_WEIGHT_NORMAL, 14.0)?,
                font(text, DWRITE_FONT_WEIGHT_NORMAL, 13.0)?,
                font(text, DWRITE_FONT_WEIGHT_SEMI_BOLD, 13.0)?,
                font(display, DWRITE_FONT_WEIGHT_SEMI_BOLD, 18.0)?,
                font(display, DWRITE_FONT_WEIGHT_SEMI_BOLD, 14.5)?,
                font(display, DWRITE_FONT_WEIGHT_SEMI_BOLD, 26.0)?,
            ];
            Ok(Canvas {
                factory,
                target,
                brush,
                round,
                write,
                fonts,
                dc,
                bitmap,
                bits: bits.cast(),
                width,
                height,
                fade: 1.0,
                base: Matrix3x2 { M11: 1.0, M12: 0.0, M21: 0.0, M22: 1.0, M31: 0.0, M32: 0.0 },
            })
        }
    }

    /// Starts a frame. Coordinates are then multiplied by `scale` and moved by (x, y) pixels.
    /// Without `clear` the previous frame stays, to be painted over in part.
    pub fn begin(&mut self, scale: f32, x: f32, y: f32, clear: bool) {
        self.base = Matrix3x2 { M11: scale, M12: 0.0, M21: 0.0, M22: scale, M31: x, M32: y };
        self.fade = 1.0;
        unsafe {
            self.target.BeginDraw();
            if clear {
                self.target.Clear(Some(&Rgba(0.0, 0.0, 0.0, 0.0).d2d()));
            }
            self.target.SetTransform(&self.base);
        }
    }

    pub fn end(&mut self) {
        unsafe {
            let _ = self.target.EndDraw(None, None);
        }
    }

    /// Puts the frame on screen with its top left corner at `at`, or where the window already is.
    pub fn present(&self, window: HWND, at: Option<POINT>, alpha: f32) {
        let size = SIZE { cx: self.width, cy: self.height };
        let from = POINT::default();
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: (alpha.clamp(0.0, 1.0) * 255.0) as u8,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };
        unsafe {
            let _ = UpdateLayeredWindow(window, None, at.as_ref().map(std::ptr::from_ref), Some(&size), Some(self.dc), Some(&from), COLORREF(0), Some(&blend), ULW_ALPHA);
        }
    }

    /// The finished frame as premultiplied BGRA bytes.
    #[cfg(feature = "preview")]
    pub fn pixels(&self) -> &[u8] {
        unsafe {
            let _ = GdiFlush();
            std::slice::from_raw_parts(self.bits, (self.width * self.height * 4) as usize)
        }
    }

    fn paint(&self, color: Rgba) -> &ID2D1SolidColorBrush {
        unsafe { self.brush.SetColor(&color.alpha(self.fade).d2d()) };
        &self.brush
    }

    fn rounded(&self, x: f32, y: f32, w: f32, h: f32, r: f32) -> D2D1_ROUNDED_RECT {
        D2D1_ROUNDED_RECT { rect: D2D_RECT_F { left: x, top: y, right: x + w.max(0.0), bottom: y + h.max(0.0) }, radiusX: r, radiusY: r }
    }

    pub fn fill(&self, x: f32, y: f32, w: f32, h: f32, r: f32, color: Rgba) {
        unsafe { self.target.FillRoundedRectangle(&self.rounded(x, y, w, h, r), self.paint(color)) };
    }

    pub fn outline(&self, x: f32, y: f32, w: f32, h: f32, r: f32, width: f32, color: Rgba) {
        unsafe { self.target.DrawRoundedRectangle(&self.rounded(x, y, w, h, r), self.paint(color), width, None) };
    }

    pub fn circle(&self, x: f32, y: f32, r: f32, width: f32, color: Rgba) {
        let e = D2D1_ELLIPSE { point: Vector2 { X: x, Y: y }, radiusX: r, radiusY: r };
        unsafe { self.target.DrawEllipse(&e, self.paint(color), width, None) };
    }

    fn geometry(&self, segments: &[Seg], filled: bool) -> Result<ID2D1PathGeometry> {
        let p = |x: f32, y: f32| Vector2 { X: x, Y: y };
        unsafe {
            let path = self.factory.CreatePathGeometry()?;
            let sink = path.Open()?;
            let begin = if filled { D2D1_FIGURE_BEGIN_FILLED } else { D2D1_FIGURE_BEGIN_HOLLOW };
            let end = if filled { D2D1_FIGURE_END_CLOSED } else { D2D1_FIGURE_END_OPEN };
            let mut open = false;
            for segment in segments {
                match *segment {
                    Seg::Move(x, y) => {
                        if open {
                            sink.EndFigure(end);
                        }
                        sink.BeginFigure(p(x, y), begin);
                        open = true;
                    }
                    Seg::Line(x, y) => sink.AddLine(p(x, y)),
                    Seg::Quad(cx, cy, x, y) => sink.AddQuadraticBezier(&D2D1_QUADRATIC_BEZIER_SEGMENT { point1: p(cx, cy), point2: p(x, y) }),
                    Seg::Cubic(ax, ay, bx, by, x, y) => sink.AddBezier(&D2D1_BEZIER_SEGMENT { point1: p(ax, ay), point2: p(bx, by), point3: p(x, y) }),
                    Seg::Arc(r, x, y, clockwise, large) => sink.AddArc(&D2D1_ARC_SEGMENT {
                        point: p(x, y),
                        size: D2D_SIZE_F { width: r, height: r },
                        rotationAngle: 0.0,
                        sweepDirection: if clockwise { D2D1_SWEEP_DIRECTION_CLOCKWISE } else { D2D1_SWEEP_DIRECTION_COUNTER_CLOCKWISE },
                        arcSize: if large { D2D1_ARC_SIZE_LARGE } else { D2D1_ARC_SIZE_SMALL },
                    }),
                }
            }
            if open {
                sink.EndFigure(end);
            }
            sink.Close()?;
            Ok(path)
        }
    }

    pub fn stroke(&self, segments: &[Seg], width: f32, color: Rgba) {
        if let Ok(path) = self.geometry(segments, false) {
            unsafe { self.target.DrawGeometry(&path, self.paint(color), width, &self.round) };
        }
    }

    pub fn solid(&self, segments: &[Seg], color: Rgba) {
        if let Ok(path) = self.geometry(segments, true) {
            unsafe { self.target.FillGeometry(&path, self.paint(color), None) };
        }
    }

    /// A rectangle fading from clear at `from_y` to `color` at `to_y`.
    pub fn glow(&self, x: f32, w: f32, from_y: f32, to_y: f32, color: Rgba) {
        if (to_y - from_y).abs() < 0.05 {
            return;
        }
        let stops = [
            D2D1_GRADIENT_STOP { position: 0.0, color: color.alpha(0.0).d2d() },
            D2D1_GRADIENT_STOP { position: 1.0, color: color.alpha(self.fade).d2d() },
        ];
        unsafe {
            let Ok(stops) = self.target.CreateGradientStopCollection(&stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP) else { return };
            let ends = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
                startPoint: Vector2 { X: x, Y: from_y },
                endPoint: Vector2 { X: x, Y: to_y },
            };
            let Ok(brush) = self.target.CreateLinearGradientBrush(&ends, None, &stops) else { return };
            let rect = D2D_RECT_F { left: x, top: from_y.min(to_y), right: x + w, bottom: from_y.max(to_y) };
            self.target.FillRectangle(&rect, &brush);
        }
    }

    pub fn measure(&self, text: &str, font: Font) -> f32 {
        let wide: Vec<u16> = text.encode_utf16().collect();
        unsafe {
            let Ok(layout) = self.write.CreateTextLayout(&wide, &self.fonts[font as usize], 1000.0, 100.0) else { return 0.0 };
            let mut metrics = DWRITE_TEXT_METRICS::default();
            let _ = layout.GetMetrics(&mut metrics);
            metrics.widthIncludingTrailingWhitespace
        }
    }

    /// Text whose line is vertically centred on `middle`, starting at `x`.
    pub fn text(&self, text: &str, font: Font, x: f32, middle: f32, color: Rgba) {
        let wide: Vec<u16> = text.encode_utf16().collect();
        let y = middle;
        let rect = D2D_RECT_F { left: x, top: y - 20.0, right: x + 1000.0, bottom: y + 20.0 };
        unsafe {
            self.target.DrawText(&wide, &self.fonts[font as usize], &rect, self.paint(color), D2D1_DRAW_TEXT_OPTIONS_NONE, DWRITE_MEASURING_MODE_NATURAL);
        }
    }

    /// Moves everything drawn from now on sideways; call again with the opposite to undo.
    pub fn shift(&mut self, dx: f32) {
        self.base.M31 += self.base.M11 * dx;
        unsafe { self.target.SetTransform(&self.base) };
    }

    /// A picture stretched to fill a rounded rectangle, cropped rather than squashed.
    pub fn picture(&self, pixels: &[u32], size: (usize, usize), x: f32, y: f32, w: f32, h: f32, r: f32) {
        let (width, height) = size;
        if width == 0 || height == 0 || pixels.len() < width * height {
            return;
        }
        let properties = D2D1_BITMAP_PROPERTIES {
            pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_IGNORE },
            dpiX: 96.0,
            dpiY: 96.0,
        };
        let size = D2D_SIZE_U { width: width as u32, height: height as u32 };
        unsafe {
            let Ok(bitmap) = self.target.CreateBitmap(size, Some(pixels.as_ptr().cast()), width as u32 * 4, &properties) else { return };
            let Ok(brush) = self.target.CreateBitmapBrush(&bitmap, None, None) else { return };
            let (k, left, top) = cover((width as f32, height as f32), (x, y, w, h));
            brush.SetTransform(&Matrix3x2 { M11: k, M12: 0.0, M21: 0.0, M22: k, M31: left, M32: top });
            brush.SetOpacity(self.fade);
            self.target.FillRoundedRectangle(&self.rounded(x, y, w, h, r), &brush);
        }
    }

    pub fn clip(&self, x: f32, y: f32, w: f32, h: f32) {
        let rect = D2D_RECT_F { left: x, top: y, right: x + w, bottom: y + h };
        unsafe { self.target.PushAxisAlignedClip(&rect, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE) };
    }

    pub fn unclip(&self) {
        unsafe { self.target.PopAxisAlignedClip() };
    }

    /// Scales what follows around a point (for a pressed button), or back to normal with 1.
    pub fn zoom(&self, k: f32, x: f32, y: f32) {
        let b = self.base;
        let m = Matrix3x2 {
            M11: b.M11 * k,
            M12: 0.0,
            M21: 0.0,
            M22: b.M22 * k,
            M31: b.M31 + b.M11 * x * (1.0 - k),
            M32: b.M32 + b.M22 * (y) * (1.0 - k),
        };
        unsafe { self.target.SetTransform(&m) };
    }
}

/// `wanted` if this PC has that font, else `otherwise`.
fn installed(write: &IDWriteFactory, wanted: PCWSTR, otherwise: PCWSTR) -> PCWSTR {
    let mut fonts = None;
    let (mut index, mut found) = (0, BOOL::default());
    unsafe {
        if write.GetSystemFontCollection(&mut fonts, false).is_ok() {
            if let Some(fonts) = fonts {
                let _ = fonts.FindFamilyName(wanted, &mut index, &mut found);
            }
        }
    }
    if found.as_bool() {
        wanted
    } else {
        otherwise
    }
}

/// The scale and top left corner at which a picture of `size` fills the box (x, y, w, h).
pub fn cover(size: (f32, f32), (x, y, w, h): (f32, f32, f32, f32)) -> (f32, f32, f32) {
    let k = (w / size.0).max(h / size.1);
    (k, x + (w - size.0 * k) / 2.0, y + (h - size.1 * k) / 2.0)
}

impl Drop for Canvas {
    fn drop(&mut self) {
        unsafe {
            let _ = DeleteDC(self.dc);
            let _ = DeleteObject(self.bitmap.into());
        }
    }
}
