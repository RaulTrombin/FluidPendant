//! RGB565 frame buffer usable as a `DrawTarget`, with dirty-strip tracking.
//!
//! `PX` is the buffer size in pixels: the full screen (`FULL`) on the host,
//! or a horizontal window (`HALF`) on the device, where DRAM is too tight for
//! a 64.8 KB frame next to the Wi-Fi heap. With a window, render the frame
//! once per window position ([`FrameBuffer::set_window`]) and flush each time.
//! The target always reports the full screen size; pixels outside the window
//! are discarded, so layout code is unaware of windowing.

use embedded_graphics::{pixelcolor::Rgb565, prelude::*, primitives::Rectangle};

use crate::theme::{H, W};

pub const FULL: usize = (W * H) as usize;
pub const HALF: usize = (W * H / 2) as usize;
pub const THIRD: usize = (W * H / 3) as usize;
/// Rows per flush strip (divides both 120 and 240).
pub const STRIP_ROWS: usize = 8;
pub const STRIPS: usize = H as usize / STRIP_ROWS;

pub struct FrameBuffer<const PX: usize> {
    pub px: [u16; PX],
    /// Screen row of `px[0]`.
    y0: i32,
    /// FNV-1a hash of each screen strip as last flushed.
    flushed: [u32; STRIPS],
}

impl<const PX: usize> Default for FrameBuffer<PX> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const PX: usize> FrameBuffer<PX> {
    pub const ROWS: usize = PX / W as usize;
    /// Number of window positions needed to cover the screen.
    pub const WINDOWS: usize = H as usize / Self::ROWS;

    pub const fn new() -> Self {
        Self { px: [0; PX], y0: 0, flushed: [0; STRIPS] }
    }

    /// Select window `i` (0..WINDOWS).
    pub fn set_window(&mut self, i: usize) {
        self.y0 = (i * Self::ROWS) as i32;
    }

    pub fn window_y0(&self) -> usize {
        self.y0 as usize
    }

    fn strip_hash(&self, local_start_row: usize) -> u32 {
        let start = local_start_row * W as usize;
        let end = start + STRIP_ROWS * W as usize;
        let mut h: u32 = 0x811C_9DC5;
        for p in &self.px[start..end] {
            h = (h ^ (*p as u32)).wrapping_mul(0x0100_0193);
        }
        // Never 0, so a fresh buffer (all hashes 0) always flushes.
        h | 1
    }

    /// For every changed strip inside the current window call
    /// `flush(screen_y0, rows, pixels)`. Returns the number of strips sent.
    pub fn flush_dirty(&mut self, mut flush: impl FnMut(usize, usize, &[u16])) -> usize {
        let mut n = 0;
        let first = self.y0 as usize / STRIP_ROWS;
        for k in 0..Self::ROWS / STRIP_ROWS {
            let s = first + k;
            let h = self.strip_hash(k * STRIP_ROWS);
            if h != self.flushed[s] {
                let start = k * STRIP_ROWS * W as usize;
                flush(s * STRIP_ROWS, STRIP_ROWS, &self.px[start..start + STRIP_ROWS * W as usize]);
                self.flushed[s] = h;
                n += 1;
            }
        }
        n
    }

    /// Force a full redraw on the next flushes (e.g. after rotation).
    pub fn invalidate(&mut self) {
        self.flushed = [0; STRIPS];
    }

    /// Pixel at screen coordinates, if inside the window.
    pub fn get(&self, x: i32, y: i32) -> Option<u16> {
        let ly = y - self.y0;
        ((0..W).contains(&x) && ly >= 0 && (ly as usize) < Self::ROWS).then(|| self.px[(ly * W + x) as usize])
    }
}

impl<const PX: usize> OriginDimensions for FrameBuffer<PX> {
    fn size(&self) -> Size {
        Size::new(W as u32, H as u32)
    }
}

impl<const PX: usize> DrawTarget for FrameBuffer<PX> {
    type Color = Rgb565;
    type Error = core::convert::Infallible;

    fn draw_iter<I: IntoIterator<Item = Pixel<Rgb565>>>(&mut self, pixels: I) -> Result<(), Self::Error> {
        let rows = Self::ROWS as i32;
        for Pixel(p, c) in pixels {
            let ly = p.y - self.y0;
            if p.x >= 0 && p.x < W && ly >= 0 && ly < rows {
                self.px[(ly * W + p.x) as usize] = c.into_storage();
            }
        }
        Ok(())
    }

    fn fill_solid(&mut self, area: &Rectangle, c: Rgb565) -> Result<(), Self::Error> {
        let win = Rectangle::new(Point::new(0, self.y0), Size::new(W as u32, Self::ROWS as u32));
        let r = area.intersection(&win);
        if let Some(br) = r.bottom_right() {
            let v = c.into_storage();
            for y in r.top_left.y..=br.y {
                let row = ((y - self.y0) * W) as usize;
                self.px[row + r.top_left.x as usize..=row + br.x as usize].fill(v);
            }
        }
        Ok(())
    }

    fn clear(&mut self, c: Rgb565) -> Result<(), Self::Error> {
        self.px.fill(c.into_storage());
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use embedded_graphics::primitives::PrimitiveStyle;

    #[test]
    fn only_changed_strips_flush() {
        let mut fb: FrameBuffer<FULL> = FrameBuffer::new();
        assert_eq!(fb.flush_dirty(|_, _, _| {}), STRIPS);
        assert_eq!(fb.flush_dirty(|_, _, _| {}), 0);
        let _ = Rectangle::new(Point::new(0, 20), Size::new(10, 5))
            .into_styled(PrimitiveStyle::with_fill(Rgb565::RED))
            .draw(&mut fb);
        let mut got = heapless::Vec::<usize, 32>::new();
        fb.flush_dirty(|y0, _, _| {
            let _ = got.push(y0);
        });
        assert_eq!(got.as_slice(), &[16, 24]);
    }

    #[test]
    fn half_window_matches_full_render() {
        // Draw the same scene into a full buffer and, window by window, into a
        // half buffer: every pixel must agree.
        let scene = |d: &mut dyn FnMut(Rectangle, Rgb565)| {
            d(Rectangle::new(Point::new(5, 100), Size::new(60, 50)), Rgb565::GREEN);
            d(Rectangle::new(Point::new(-10, 230), Size::new(300, 30)), Rgb565::BLUE);
        };
        let mut full: FrameBuffer<FULL> = FrameBuffer::new();
        let _ = full.clear(Rgb565::BLACK);
        scene(&mut |r, c| {
            let _ = r.into_styled(PrimitiveStyle::with_fill(c)).draw(&mut full);
        });
        let mut half: FrameBuffer<HALF> = FrameBuffer::new();
        for w in 0..FrameBuffer::<HALF>::WINDOWS {
            half.set_window(w);
            let _ = half.clear(Rgb565::BLACK);
            scene(&mut |r, c| {
                let _ = r.into_styled(PrimitiveStyle::with_fill(c)).draw(&mut half);
            });
            for y in (w * 120) as i32..((w + 1) * 120) as i32 {
                for x in 0..W {
                    assert_eq!(half.get(x, y), full.get(x, y), "({x},{y})");
                }
            }
        }
    }
}

#[cfg(test)]
mod third_tests {
    use super::*;
    #[test]
    fn third_window_geometry() {
        assert_eq!(FrameBuffer::<THIRD>::ROWS, 80);
        assert_eq!(FrameBuffer::<THIRD>::WINDOWS, 3);
        assert_eq!(FrameBuffer::<THIRD>::ROWS % STRIP_ROWS, 0);
    }
}
