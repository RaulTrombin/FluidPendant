//! FluidPendant firmware: wires the hardware tasks to the pure `app` state
//! machine. See docs/adr for the architecture.
#![no_main]
#![no_std]

mod app_task;
mod board;
#[cfg(feature = "debug-console")]
mod console;
mod input;
mod outputs;
mod st7789;
mod storage;
mod ui_task;

#[cfg(feature = "radio")]
mod discovery;
mod imu;
#[cfg(feature = "radio")]
mod net;
#[cfg(feature = "radio")]
mod portal_task;
#[cfg(feature = "radio")]
mod session;

#[cfg(not(feature = "debug-console"))]
mod console {
    pub fn shot_begin() {}
    pub fn shot_pixels(_: &[u16]) {}
    pub fn shot_end() {}
}

use ariel_os::{asynch::Spawner, log::info};
use embassy_sync::{blocking_mutex::raw::CriticalSectionRawMutex, channel::Channel};
use esp_hal::{
    dma::{DmaRxBuf, DmaTxBuf},
    gpio::{Level, Output, OutputConfig},
    spi::{
        Mode,
        master::{Config as SpiConfig, Spi},
    },
    time::Rate,
};

pub const VERSION: &str = concat!("v", env!("CARGO_PKG_VERSION"));

/// All events for the app task (inputs, network, session, power).
/// `Event` is ~800 B (file listings, status), so keep the queue short; the
/// input task awaits space, so button presses are never dropped.
pub static EVENTS: Channel<CriticalSectionRawMutex, app::Event, 8> = Channel::new();

ariel_os::hal::group_peripherals!(Peripherals {
    power: board::PowerPeripherals,
    display: board::DisplayPeripherals,
    buttons: board::ButtonPeripherals,
    outputs: board::OutputPeripherals,
    storage: board::StoragePeripherals,
    console: board::ConsolePeripherals,
    imu: board::ImuPeripherals,
    #[cfg(feature = "radio")]
    radio: net::RadioPeripherals,
});

static HEAP_MIN: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(u32::MAX);

pub fn heap_free() -> u32 {
    #[cfg(feature = "radio")]
    let f = esp_alloc::HEAP.free() as u32;
    #[cfg(not(feature = "radio"))]
    let f = 0;
    HEAP_MIN.fetch_min(f, core::sync::atomic::Ordering::Relaxed);
    f
}

// --- executor stack high-water mark -------------------------------------
// `main` runs on the 24 KiB executor stack about 10 KiB below its top
// (measured: sp 0x3ffcfe30 in a stack at 0x3ffcc65c..0x3ffd265d), so roughly
// 14 KiB lie below this frame. Paint the 8 KiB from 1 KiB to 9 KiB below the
// frame; that keeps ~5 KiB clear of the real bottom. (The stack's own symbol
// is internal after LTO and cannot be referenced.) Real headroom is the
// reported value plus ~5 KiB.
const PAINT_LEN: usize = 8 * 1024;
const PAINT: u32 = 0xA5A5_A5A5;
static PAINT_LO: core::sync::atomic::AtomicUsize = core::sync::atomic::AtomicUsize::new(0);

#[inline(never)]
fn paint_stack() {
    let marker = 0u32;
    let sp = core::hint::black_box(&marker) as *const u32 as usize;
    let hi = (sp - 1024) & !3;
    let lo = hi - PAINT_LEN;
    let mut p = lo;
    while p < hi {
        unsafe { (p as *mut u32).write_volatile(PAINT) };
        p += 4;
    }
    PAINT_LO.store(lo, core::sync::atomic::Ordering::Relaxed);
}

/// Untouched bytes at the bottom of the painted window (headroom lower bound,
/// excluding the ~5 KiB below the window).
pub fn stack_headroom() -> Option<usize> {
    let lo = PAINT_LO.load(core::sync::atomic::Ordering::Relaxed);
    if lo == 0 {
        return None;
    }
    let mut p = lo;
    while p < lo + PAINT_LEN && unsafe { (p as *const u32).read_volatile() } == PAINT {
        p += 4;
    }
    Some(p - lo)
}

pub fn heap_min() -> u32 {
    HEAP_MIN.load(core::sync::atomic::Ordering::Relaxed)
}

#[ariel_os::spawner(autostart, peripherals)]
fn main(spawner: Spawner, p: Peripherals) {
    // First thing: latch power, or the stick turns off when PWR is released.
    let hold = Output::new(p.power.hold, Level::High, OutputConfig::default());
    paint_stack();
    info!("FluidPendant {} booting", VERSION);

    // Buttons: sample A now for the factory-reset gesture.
    let (a, b, pwr) = input::pins(p.buttons);
    let factory_hold = input::a_held(&a);

    // Display: SPI2 + DMA at 40 MHz.
    let (rx_buf, rx_desc, tx_buf, tx_desc) = esp_hal::dma_buffers!(32, 4096);
    let rx = DmaRxBuf::new(rx_desc, rx_buf).unwrap();
    let tx = DmaTxBuf::new(tx_desc, tx_buf).unwrap();
    let d = p.display;
    let spi = Spi::new(d.spi, SpiConfig::default().with_frequency(Rate::from_mhz(40)).with_mode(Mode::_0))
        .unwrap()
        .with_sck(d.sclk)
        .with_mosi(d.mosi)
        .with_dma(d.dma)
        .with_buffers(rx, tx)
        .into_async();
    let lcd = st7789::St7789::new(
        spi,
        Output::new(d.dc, Level::Low, OutputConfig::default()),
        Output::new(d.cs, Level::High, OutputConfig::default()),
        Output::new(d.rst, Level::High, OutputConfig::default()),
    );
    let sys = ui::SysInfo { version: VERSION, mac: esp_hal::efuse::Efuse::mac_address(), heap_free: 0, heap_min: 0 };

    spawner.spawn(outputs::outputs_task(p.outputs, hold)).unwrap();
    spawner.spawn(ui_task::ui_task(lcd, sys)).unwrap();
    spawner.spawn(input::input_task(a, b, pwr)).unwrap();
    spawner.spawn(app_task::app_task(storage::Store::new(p.storage.flash), factory_hold)).unwrap();
    #[cfg(feature = "debug-console")]
    spawner.spawn(console::console_task(p.console)).unwrap();
    spawner.spawn(imu::imu_task(p.imu)).unwrap();

    #[cfg(feature = "radio")]
    {
        if let Some(r) = net::init(&spawner, p.radio) {
            spawner.spawn(net::net_task(r.ctrl, r.sta, r.ap)).unwrap();
            spawner.spawn(portal_task::dhcp_task(r.ap)).unwrap();
            spawner.spawn(portal_task::dns_task(r.ap)).unwrap();
            spawner.spawn(portal_task::http_task(0, r.ap)).unwrap();
            spawner.spawn(discovery::discovery_task(r.sta)).unwrap();
            spawner.spawn(session::session_task(r.sta)).unwrap();
        }
    }
    #[cfg(not(feature = "debug-console"))]
    let _ = p.console;
}
