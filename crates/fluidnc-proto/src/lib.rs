//! FluidNC protocol helpers: `no_std`, allocation-free and host-testable.
//!
//! - [`realtime`]: realtime command bytes
//! - [`status`]: `<...>` status report parser and a merging [`status::MachineStatus`]
//! - [`line`]: classifier for every other line (ok / error / ALARM / MSG / banner ...)
//! - [`files`]: `$SD/List` and JSON file-list parsers with paging
//! - [`jog`]: safe jog / manual command builders
//! - [`eta`]: progress-rate ETA estimator
//! - [`job`]: job lifecycle tracker (start / done / failed detection)
#![no_std]

pub mod eta;
pub mod files;
pub mod job;
pub mod jog;
pub mod line;
pub mod realtime;
pub mod status;
pub mod url;

/// Maximum number of axes FluidNC reports.
pub const MAX_AXES: usize = 6;

/// Short, fixed-capacity string used for names and paths.
pub type Name = heapless::String<64>;
/// Path string (FluidNC paths are short; 96 is generous for nested dirs).
pub type PathBuf = heapless::String<96>;

/// Copy `s` into a fixed-capacity string, truncating on a char boundary.
pub fn trunc<const N: usize>(s: &str) -> heapless::String<N> {
    let mut out = heapless::String::new();
    for c in s.chars() {
        if out.push(c).is_err() {
            break;
        }
    }
    out
}
