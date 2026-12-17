//! Minimal async ST7789V2 driver for the 135×240 panel (DMA SPI).

use embassy_time::Timer;
use esp_hal::{Async, gpio::Output, spi::master::SpiDmaBus};

use ui::theme::{H, W};

// Panel RAM is 240×320; the visible 135×240 window sits at these offsets.
const X_OFF: u16 = 52;
const Y_OFF: u16 = 40;
const X_OFF_FLIPPED: u16 = 53;
const Y_OFF_FLIPPED: u16 = 40;

pub struct St7789 {
    spi: SpiDmaBus<'static, Async>,
    dc: Output<'static>,
    cs: Output<'static>,
    rst: Output<'static>,
    flipped: bool,
}

impl St7789 {
    pub fn new(spi: SpiDmaBus<'static, Async>, dc: Output<'static>, cs: Output<'static>, rst: Output<'static>) -> Self {
        Self { spi, dc, cs, rst, flipped: false }
    }

    async fn cmd(&mut self, c: u8, data: &[u8]) {
        self.cs.set_low();
        self.dc.set_low();
        let _ = embedded_hal_async::spi::SpiBus::write(&mut self.spi, &[c]).await;
        if !data.is_empty() {
            self.dc.set_high();
            let _ = embedded_hal_async::spi::SpiBus::write(&mut self.spi, data).await;
        }
        let _ = embedded_hal_async::spi::SpiBus::flush(&mut self.spi).await;
        self.cs.set_high();
    }

    pub async fn init(&mut self) {
        self.cs.set_high();
        self.rst.set_high();
        Timer::after_millis(5).await;
        self.rst.set_low();
        Timer::after_millis(20).await;
        self.rst.set_high();
        Timer::after_millis(120).await;
        self.cmd(0x01, &[]).await; // SWRESET
        Timer::after_millis(150).await;
        self.cmd(0x11, &[]).await; // SLPOUT
        Timer::after_millis(120).await;
        self.cmd(0x3A, &[0x55]).await; // COLMOD 16 bit
        self.cmd(0xB2, &[0x0C, 0x0C, 0x00, 0x33, 0x33]).await; // PORCTRL
        self.cmd(0xB7, &[0x35]).await; // GCTRL
        self.cmd(0xBB, &[0x19]).await; // VCOMS
        self.cmd(0xC0, &[0x2C]).await; // LCMCTRL
        self.cmd(0xC2, &[0x01]).await; // VDVVRHEN
        self.cmd(0xC3, &[0x12]).await; // VRHS
        self.cmd(0xC4, &[0x20]).await; // VDVS
        self.cmd(0xC6, &[0x0F]).await; // FRCTRL2 60 Hz
        self.cmd(0xD0, &[0xA4, 0xA1]).await; // PWCTRL1
        self.cmd(0xE0, &[0xD0, 0x04, 0x0D, 0x11, 0x13, 0x2B, 0x3F, 0x54, 0x4C, 0x18, 0x0D, 0x0B, 0x1F, 0x23]).await;
        self.cmd(0xE1, &[0xD0, 0x04, 0x0C, 0x11, 0x13, 0x2C, 0x3F, 0x44, 0x51, 0x2F, 0x1F, 0x1F, 0x20, 0x23]).await;
        self.cmd(0x21, &[]).await; // INVON (this panel needs inversion)
        self.set_flipped(false).await;
        self.cmd(0x13, &[]).await; // NORON
        self.cmd(0x29, &[]).await; // DISPON
        Timer::after_millis(20).await;
    }

    /// Portrait, buttons at the bottom (normal) or rotated 180°.
    pub async fn set_flipped(&mut self, flipped: bool) {
        self.flipped = flipped;
        // MADCTL: MY|MX for 180°, RGB order.
        self.cmd(0x36, &[if flipped { 0xC0 } else { 0x00 }]).await;
    }

    pub fn flipped(&self) -> bool {
        self.flipped
    }

    /// Write `rows` full-width rows starting at `y0` (RGB565 big-endian on the wire).
    pub async fn write_rows(&mut self, y0: u16, rows: u16, px: &[u16], scratch: &mut [u8]) {
        let (xo, yo) = if self.flipped { (X_OFF_FLIPPED, Y_OFF_FLIPPED) } else { (X_OFF, Y_OFF) };
        let x0 = xo;
        let x1 = xo + W as u16 - 1;
        let ys = yo + y0;
        let ye = ys + rows - 1;
        self.cmd(0x2A, &[(x0 >> 8) as u8, x0 as u8, (x1 >> 8) as u8, x1 as u8]).await;
        self.cmd(0x2B, &[(ys >> 8) as u8, ys as u8, (ye >> 8) as u8, ye as u8]).await;
        self.cs.set_low();
        self.dc.set_low();
        let _ = embedded_hal_async::spi::SpiBus::write(&mut self.spi, &[0x2C]).await;
        self.dc.set_high();
        // Convert in chunks into the byte scratch buffer.
        let per = scratch.len() / 2;
        for chunk in px.chunks(per) {
            for (i, p) in chunk.iter().enumerate() {
                scratch[2 * i] = (p >> 8) as u8;
                scratch[2 * i + 1] = *p as u8;
            }
            let _ = embedded_hal_async::spi::SpiBus::write(&mut self.spi, &scratch[..chunk.len() * 2]).await;
        }
        let _ = embedded_hal_async::spi::SpiBus::flush(&mut self.spi).await;
        self.cs.set_high();
        let _ = H;
    }
}
