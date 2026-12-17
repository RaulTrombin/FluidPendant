//! Small widget layer: text, badge, progress bar, list, hold ring, QR, dialog.

use embedded_graphics::{
    mono_font::{MonoFont, MonoTextStyle, MonoTextStyleBuilder},
    pixelcolor::Rgb565,
    prelude::*,
    primitives::{Arc, Circle, Line, PrimitiveStyle, PrimitiveStyleBuilder, Rectangle, RoundedRectangle},
    text::{Alignment, Baseline, Text, TextStyleBuilder},
};
use qrcodegen_no_heap::{QrCode, QrCodeEcc, Version};

use crate::theme::{self, H, HEADER_H as HEADER_BOTTOM, HINT_H, PAD, ROW_H, Theme, W};

pub fn style(font: &'static MonoFont<'static>, c: Rgb565) -> MonoTextStyle<'static, Rgb565> {
    MonoTextStyleBuilder::new().font(font).text_color(c).build()
}

/// Draw text with its top at `y`. Returns the text width in pixels.
pub fn text<D: DrawTarget<Color = Rgb565>>(
    d: &mut D,
    s: &str,
    x: i32,
    y: i32,
    font: &'static MonoFont<'static>,
    c: Rgb565,
    align: Alignment,
) -> i32 {
    let ts = TextStyleBuilder::new().alignment(align).baseline(Baseline::Top).build();
    let _ = Text::with_text_style(s, Point::new(x, y), style(font, c), ts).draw(d);
    s.chars().count() as i32 * font.character_size.width as i32
}

/// Text clipped to `max_w` pixels with a trailing `~` when cut.
pub fn text_fit<D: DrawTarget<Color = Rgb565>>(
    d: &mut D,
    s: &str,
    x: i32,
    y: i32,
    max_w: i32,
    font: &'static MonoFont<'static>,
    c: Rgb565,
) {
    let cw = font.character_size.width as i32;
    let max = (max_w / cw).max(1) as usize;
    if s.chars().count() <= max {
        text(d, s, x, y, font, c, Alignment::Left);
    } else {
        let mut buf: heapless::String<64> = heapless::String::new();
        for ch in s.chars().take(max - 1) {
            let _ = buf.push(ch);
        }
        let _ = buf.push('~');
        text(d, &buf, x, y, font, c, Alignment::Left);
    }
}

pub fn fill<D: DrawTarget<Color = Rgb565>>(d: &mut D, r: Rectangle, c: Rgb565) {
    let _ = r.into_styled(PrimitiveStyle::with_fill(c)).draw(d);
}

pub fn rect(x: i32, y: i32, w: u32, h: u32) -> Rectangle {
    Rectangle::new(Point::new(x, y), Size::new(w, h))
}

/// Rounded pill with centred text.
pub fn badge<D: DrawTarget<Color = Rgb565>>(
    d: &mut D,
    r: Rectangle,
    label: &str,
    bg: Rgb565,
    fg: Rgb565,
    font: &'static MonoFont<'static>,
) {
    let _ = RoundedRectangle::with_equal_corners(r, Size::new(6, 6)).into_styled(PrimitiveStyle::with_fill(bg)).draw(d);
    let c = r.center();
    let ts = TextStyleBuilder::new().alignment(Alignment::Center).baseline(Baseline::Middle).build();
    let _ = Text::with_text_style(label, c + Point::new(0, 1), style(font, fg), ts).draw(d);
}

pub fn progress<D: DrawTarget<Color = Rgb565>>(d: &mut D, r: Rectangle, pct: f32, c: Rgb565) {
    let _ = RoundedRectangle::with_equal_corners(r, Size::new(3, 3))
        .into_styled(PrimitiveStyleBuilder::new().fill_color(Theme::PANEL).build())
        .draw(d);
    let w = ((r.size.width as f32) * (pct.clamp(0.0, 100.0) / 100.0)) as u32;
    if w > 0 {
        let _ = RoundedRectangle::with_equal_corners(
            Rectangle::new(r.top_left, Size::new(w, r.size.height)),
            Size::new(3, 3),
        )
        .into_styled(PrimitiveStyle::with_fill(c))
        .draw(d);
    }
}

/// Circular progress ring (0..=1), starting at 12 o'clock.
pub fn ring<D: DrawTarget<Color = Rgb565>>(d: &mut D, center: Point, diameter: u32, frac: f32, c: Rgb565, width: u32) {
    let _ = Circle::with_center(center, diameter).into_styled(PrimitiveStyle::with_stroke(Theme::TRACK, width)).draw(d);
    let f = frac.clamp(0.0, 1.0);
    if f > 0.0 {
        let _ = Arc::with_center(center, diameter, (-90.0f32).deg(), (360.0 * f).deg())
            .into_styled(PrimitiveStyle::with_stroke(c, width))
            .draw(d);
    }
}

/// Bottom hint bar, e.g. `"A open  B next"`.
pub fn hint<D: DrawTarget<Color = Rgb565>>(d: &mut D, s: &str) {
    fill(d, rect(0, H - HINT_H, W as u32, HINT_H as u32), Theme::PANEL);
    text(d, s, W / 2, H - HINT_H + 1, theme::SMALL, Theme::DIM, Alignment::Center);
}

/// A list row: label left, optional value right, highlighted when selected.
pub fn row<D: DrawTarget<Color = Rgb565>>(
    d: &mut D,
    y: i32,
    label: &str,
    value: Option<&str>,
    selected: bool,
    label_color: Rgb565,
) {
    let (bg, fg) = if selected { (Theme::SEL_BG, Theme::SEL_FG) } else { (Theme::BG, label_color) };
    fill(d, rect(0, y, W as u32, ROW_H as u32), bg);
    let vw = value.map_or(0, |v| v.chars().count() as i32 * 6 + PAD);
    text_fit(d, label, PAD, y + 3, W - 2 * PAD - vw, theme::BODY, fg);
    if let Some(v) = value {
        let vc = if selected { Theme::SEL_FG } else { Theme::DIM };
        text(d, v, W - PAD, y + 5, theme::SMALL, vc, Alignment::Right);
    }
}

/// Scroll window so `sel` is visible with `rows` rows.
pub fn window(sel: usize, len: usize, rows: usize) -> core::ops::Range<usize> {
    if len <= rows {
        return 0..len;
    }
    let start = sel.saturating_sub(rows / 2).min(len - rows);
    start..start + rows
}

/// Scrollbar on the right edge for long lists.
pub fn scrollbar<D: DrawTarget<Color = Rgb565>>(
    d: &mut D,
    top: i32,
    height: i32,
    first: usize,
    shown: usize,
    len: usize,
) {
    if len <= shown || len == 0 {
        return;
    }
    let h = (height * shown as i32 / len as i32).max(6);
    let y = top + (height - h) * first as i32 / (len - shown) as i32;
    fill(d, rect(W - 2, top, 2, height as u32), Theme::PANEL);
    fill(d, rect(W - 2, y, 2, h as u32), Theme::DIM);
}

/// Encode `text` as a QR code and draw it centred at `top`, scaled to fit
/// `max_px`. Returns the drawn height (0 if encoding failed).
pub fn qr<D: DrawTarget<Color = Rgb565>>(d: &mut D, text: &str, top: i32, max_px: i32) -> i32 {
    let mut tmp = [0u8; Version::new(8).buffer_len()];
    let mut out = [0u8; Version::new(8).buffer_len()];
    let Ok(q) =
        QrCode::encode_text(text, &mut tmp, &mut out, QrCodeEcc::Low, Version::MIN, Version::new(8), None, true)
    else {
        return 0;
    };
    let n = q.size();
    let quiet = 2;
    let scale = (max_px / (n + 2 * quiet)).max(1);
    let px = (n + 2 * quiet) * scale;
    let x0 = (W - px) / 2;
    fill(d, rect(x0, top, px as u32, px as u32), Rgb565::WHITE);
    for y in 0..n {
        for x in 0..n {
            if q.get_module(x, y) {
                fill(
                    d,
                    rect(x0 + (x + quiet) * scale, top + (y + quiet) * scale, scale as u32, scale as u32),
                    Rgb565::BLACK,
                );
            }
        }
    }
    px
}

/// Wi-Fi bars for an RSSI value.
pub fn wifi_bars<D: DrawTarget<Color = Rgb565>>(d: &mut D, x: i32, y: i32, rssi: Option<i8>) {
    let n = match rssi {
        None => 0,
        Some(r) if r >= -55 => 4,
        Some(r) if r >= -65 => 3,
        Some(r) if r >= -75 => 2,
        Some(_) => 1,
    };
    for i in 0..4 {
        let h = 3 + i * 2;
        let c = if i < n { Theme::FG } else { Theme::PANEL };
        fill(d, rect(x + i * 3, y + 9 - h, 2, h as u32), c);
    }
    if rssi.is_none() {
        let _ = Line::new(Point::new(x, y + 1), Point::new(x + 10, y + 9))
            .into_styled(PrimitiveStyle::with_stroke(Theme::BAD, 1))
            .draw(d);
    }
}

pub fn battery<D: DrawTarget<Color = Rgb565>>(d: &mut D, x: i32, y: i32, pct: Option<u8>, charging: bool) {
    let _ = rect(x, y + 1, 18, 9).into_styled(PrimitiveStyle::with_stroke(Theme::DIM, 1)).draw(d);
    fill(d, rect(x + 18, y + 3, 2, 5), Theme::DIM);
    if let Some(p) = pct {
        let c = if charging {
            Theme::INFO
        } else if p <= 15 {
            Theme::BAD
        } else if p <= 35 {
            Theme::WARN
        } else {
            Theme::OK
        };
        fill(d, rect(x + 2, y + 3, (14 * p.min(100) as u32) / 100, 5), c);
    }
}

/// A centred dialog panel.
pub fn panel<D: DrawTarget<Color = Rgb565>>(d: &mut D, y: i32, h: i32, border: Rgb565) {
    // Modal: hide whatever is underneath.
    fill(d, rect(0, HEADER_BOTTOM, W as u32, (H - HEADER_BOTTOM - HINT_H) as u32), Theme::BG);
    let r = rect(6, y, (W - 12) as u32, h as u32);
    let _ = RoundedRectangle::with_equal_corners(r, Size::new(8, 8))
        .into_styled(PrimitiveStyleBuilder::new().fill_color(Theme::PANEL).stroke_color(border).stroke_width(2).build())
        .draw(d);
}

/// Word-wrap `s` into lines of `max_chars`, drawn centred from `y`.
pub fn wrap_centered<D: DrawTarget<Color = Rgb565>>(
    d: &mut D,
    s: &str,
    y: i32,
    font: &'static MonoFont<'static>,
    c: Rgb565,
) -> i32 {
    wrap_in(d, s, y, W - 2 * PAD, font, c)
}

/// Like [`wrap_centered`] but within `max_w` pixels (dialogs).
pub fn wrap_in<D: DrawTarget<Color = Rgb565>>(
    d: &mut D,
    s: &str,
    y: i32,
    max_w: i32,
    font: &'static MonoFont<'static>,
    c: Rgb565,
) -> i32 {
    let max_chars = (max_w / font.character_size.width as i32).max(1) as usize;
    let lh = font.character_size.height as i32 + 2;
    let mut line: heapless::String<40> = heapless::String::new();
    let mut yy = y;
    for word in s.split(' ') {
        if !line.is_empty() && line.chars().count() + 1 + word.chars().count() > max_chars {
            text(d, &line, W / 2, yy, font, c, Alignment::Center);
            yy += lh;
            line.clear();
        }
        if !line.is_empty() {
            let _ = line.push(' ');
        }
        for ch in word.chars() {
            let _ = line.push(ch);
        }
    }
    if !line.is_empty() {
        text(d, &line, W / 2, yy, font, c, Alignment::Center);
        yy += lh;
    }
    yy
}
