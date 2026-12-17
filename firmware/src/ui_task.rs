//! Display task: renders the latest model into a frame buffer and sends only
//! the strips that changed. Animations run at ~30 fps.

use app::{Model, records::Rotation};
use defmt::{debug, info};
use embassy_futures::select::{Either, select};
use embassy_sync::{blocking_mutex::raw::CriticalSectionRawMutex, signal::Signal, watch::Watch};
use embassy_time::{Duration, Instant, Timer};
use static_cell::ConstStaticCell;
use ui::{
    SysInfo,
    fb::{FrameBuffer, THIRD},
    theme::W,
};

use crate::st7789::St7789;

pub static MODEL: Watch<CriticalSectionRawMutex, Model, 2> = Watch::new();
/// Debug: dump the next frame over the log.
pub static SCREENSHOT: Signal<CriticalSectionRawMutex, ()> = Signal::new();

// One-third-screen window (21.6 KB, 3 render passes): DRAM cannot hold a
// full frame next to the Wi-Fi heap and a 24 KiB executor stack.
// Const-initialised so it is never built on the executor stack.
type Fb = FrameBuffer<THIRD>;
static FB: ConstStaticCell<Fb> = ConstStaticCell::new(Fb::new());
static SCRATCH: ConstStaticCell<[u8; 4096]> = ConstStaticCell::new([0; 4096]);

fn want_flip(m: &Model) -> bool {
    match m.settings.rotation {
        Rotation::Auto => m.flipped,
        Rotation::Normal => false,
        Rotation::Flipped => true,
    }
}

#[embassy_executor::task]
pub async fn ui_task(mut lcd: St7789, sys: SysInfo) {
    let fb = FB.take();
    let scratch = SCRATCH.take();
    lcd.init().await;
    info!("display ready");
    let mut rx = MODEL.receiver().unwrap();
    let mut model = rx.get().await;
    let mut frames: u32 = 0;
    loop {
        frames += 1;
        if frames % 900 == 1 {
            debug!("ui: frame {}", frames);
        }
        let flip = want_flip(&model);
        if flip != lcd.flipped() {
            lcd.set_flipped(flip).await;
            fb.invalidate();
        }
        let now = Instant::now().as_millis();
        let mut sys_now = sys.clone();
        sys_now.heap_free = crate::heap_free();
        sys_now.heap_min = crate::heap_min();
        let shot = SCREENSHOT.signaled();
        if shot {
            SCREENSHOT.reset();
            crate::console::shot_begin();
        }
        let t0 = Instant::now();
        let mut animating = false;
        let mut n = 0;
        for w in 0..Fb::WINDOWS {
            fb.set_window(w);
            animating |= ui::render(fb, &model, &sys_now, now);
            let mut jobs: heapless::Vec<usize, 32> = heapless::Vec::new();
            fb.flush_dirty(|y0, _, _| {
                let _ = jobs.push(y0);
            });
            let rows = ui::fb::STRIP_ROWS;
            for y0 in jobs.iter() {
                let start = (y0 - fb.window_y0()) * W as usize;
                lcd.write_rows(*y0 as u16, rows as u16, &fb.px[start..start + rows * W as usize], scratch).await;
            }
            n += jobs.len();
            if shot {
                crate::console::shot_pixels(&fb.px);
            }
        }
        if shot {
            crate::console::shot_end();
        }
        if n > 0 {
            debug!("ui: {} strips in {} us", n, t0.elapsed().as_micros());
        }
        if animating {
            match select(rx.changed(), Timer::after(Duration::from_millis(33))).await {
                Either::First(m) => model = m,
                Either::Second(()) => {}
            }
        } else {
            match select(rx.changed(), SCREENSHOT.wait()).await {
                Either::First(m) => model = m,
                Either::Second(()) => SCREENSHOT.signal(()),
            }
        }
    }
}
