//! Grbl/FluidNC realtime command bytes. These are executed immediately by the
//! controller, bypass the line buffer, and must never be queued behind lines.

pub const STATUS_QUERY: u8 = b'?';
pub const FEED_HOLD: u8 = b'!';
pub const CYCLE_START: u8 = b'~';
pub const SOFT_RESET: u8 = 0x18;
pub const SAFETY_DOOR: u8 = 0x84;
pub const JOG_CANCEL: u8 = 0x85;

pub const FEED_OV_RESET: u8 = 0x90;
pub const FEED_OV_COARSE_PLUS: u8 = 0x91;
pub const FEED_OV_COARSE_MINUS: u8 = 0x92;
pub const FEED_OV_FINE_PLUS: u8 = 0x93;
pub const FEED_OV_FINE_MINUS: u8 = 0x94;
pub const RAPID_OV_RESET: u8 = 0x95;
pub const RAPID_OV_MEDIUM: u8 = 0x96;
pub const RAPID_OV_LOW: u8 = 0x97;
pub const SPINDLE_OV_RESET: u8 = 0x99;
pub const SPINDLE_OV_COARSE_PLUS: u8 = 0x9A;
pub const SPINDLE_OV_COARSE_MINUS: u8 = 0x9B;
pub const SPINDLE_OV_FINE_PLUS: u8 = 0x9C;
pub const SPINDLE_OV_FINE_MINUS: u8 = 0x9D;
pub const SPINDLE_STOP: u8 = 0x9E;

/// Override groups the UI can adjust.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum Override {
    Feed,
    Rapid,
    Spindle,
}

/// Override adjustments.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum OverrideStep {
    Reset,
    Plus10,
    Minus10,
    Plus1,
    Minus1,
}

/// Map an override action to its realtime byte. Rapid only has 100/50/25 %:
/// `Plus*` maps to reset (100 %), `Minus10` to 50 %, `Minus1` to 25 %.
pub const fn override_byte(o: Override, s: OverrideStep) -> u8 {
    match (o, s) {
        (Override::Feed, OverrideStep::Reset) => FEED_OV_RESET,
        (Override::Feed, OverrideStep::Plus10) => FEED_OV_COARSE_PLUS,
        (Override::Feed, OverrideStep::Minus10) => FEED_OV_COARSE_MINUS,
        (Override::Feed, OverrideStep::Plus1) => FEED_OV_FINE_PLUS,
        (Override::Feed, OverrideStep::Minus1) => FEED_OV_FINE_MINUS,
        (Override::Rapid, OverrideStep::Minus10) => RAPID_OV_MEDIUM,
        (Override::Rapid, OverrideStep::Minus1) => RAPID_OV_LOW,
        (Override::Rapid, _) => RAPID_OV_RESET,
        (Override::Spindle, OverrideStep::Reset) => SPINDLE_OV_RESET,
        (Override::Spindle, OverrideStep::Plus10) => SPINDLE_OV_COARSE_PLUS,
        (Override::Spindle, OverrideStep::Minus10) => SPINDLE_OV_COARSE_MINUS,
        (Override::Spindle, OverrideStep::Plus1) => SPINDLE_OV_FINE_PLUS,
        (Override::Spindle, OverrideStep::Minus1) => SPINDLE_OV_FINE_MINUS,
    }
}

/// True for bytes the controller treats as realtime (never part of a line).
pub const fn is_realtime(b: u8) -> bool {
    matches!(b, b'?' | b'!' | b'~' | 0x18) || b >= 0x80
}
