//! One place for colours, fonts and spacing.

use embedded_graphics::{
    mono_font::{MonoFont, ascii},
    pixelcolor::Rgb565,
    prelude::*,
};
use fluidnc_proto::status::State;

pub const W: i32 = 135;
pub const H: i32 = 240;
pub const HEADER_H: i32 = 14;
pub const HINT_H: i32 = 12;
pub const PAD: i32 = 4;
pub const ROW_H: i32 = 18;

pub const fn rgb(r: u8, g: u8, b: u8) -> Rgb565 {
    Rgb565::new(r >> 3, g >> 2, b >> 3)
}

pub struct Theme;
impl Theme {
    pub const BG: Rgb565 = rgb(8, 10, 14);
    pub const PANEL: Rgb565 = rgb(28, 32, 40);
    /// Unfilled part of progress rings (visible on both BG and PANEL).
    pub const TRACK: Rgb565 = rgb(60, 66, 78);
    pub const FG: Rgb565 = rgb(235, 238, 242);
    pub const DIM: Rgb565 = rgb(130, 138, 150);
    pub const ACCENT: Rgb565 = rgb(255, 140, 0);
    pub const SEL_BG: Rgb565 = rgb(255, 140, 0);
    pub const SEL_FG: Rgb565 = rgb(10, 10, 10);
    pub const OK: Rgb565 = rgb(40, 200, 90);
    pub const WARN: Rgb565 = rgb(250, 200, 30);
    pub const BAD: Rgb565 = rgb(230, 45, 45);
    pub const INFO: Rgb565 = rgb(40, 150, 255);
    pub const LASER: Rgb565 = rgb(255, 40, 80);
}

pub const SMALL: &MonoFont<'static> = &ascii::FONT_6X10;
pub const BODY: &MonoFont<'static> = &ascii::FONT_7X13_BOLD;
pub const BIG: &MonoFont<'static> = &ascii::FONT_10X20;
pub const MID: &MonoFont<'static> = &ascii::FONT_9X15_BOLD;

/// Badge colours per machine state: (background, text).
pub fn state_colors(s: State) -> (Rgb565, Rgb565) {
    match s {
        State::Idle => (Theme::OK, Rgb565::BLACK),
        State::Run => (Theme::INFO, Rgb565::WHITE),
        State::Hold(_) => (Theme::WARN, Rgb565::BLACK),
        State::Jog => (rgb(150, 90, 255), Rgb565::WHITE),
        State::Home => (rgb(0, 190, 190), Rgb565::BLACK),
        State::Alarm => (Theme::BAD, Rgb565::WHITE),
        State::Door(_) => (rgb(255, 110, 0), Rgb565::BLACK),
        _ => (Theme::PANEL, Theme::FG),
    }
}
