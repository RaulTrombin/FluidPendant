//! MPU6886 accelerometer (I²C 0x68 on G21/G22): orientation for automatic
//! rotation, and tilt angles for tilt-jog while the dead-man is held.

use app::Event;
use defmt::{info, warn};
use embassy_futures::select::{Either, select};
use embassy_sync::{blocking_mutex::raw::CriticalSectionRawMutex, signal::Signal};
use embassy_time::{Duration, Ticker};
use esp_hal::i2c::master::{Config, I2c};

use crate::{EVENTS, board::ImuPeripherals};

pub static TILT_ARMED: Signal<CriticalSectionRawMutex, bool> = Signal::new();

const ADDR: u8 = 0x68;
const WHO_AM_I: u8 = 0x75;
const PWR_MGMT_1: u8 = 0x6B;
const ACCEL_CONFIG: u8 = 0x1C;
const ACCEL_XOUT_H: u8 = 0x3B;
/// LSB per g at ±8 g.
const LSB_G: f32 = 4096.0;

#[embassy_executor::task]
pub async fn imu_task(p: ImuPeripherals) {
    let Ok(i2c) = I2c::new(p.i2c, Config::default()) else {
        warn!("imu: i2c init failed");
        return;
    };
    let mut i2c = i2c.with_sda(p.sda).with_scl(p.scl).into_async();
    let mut id = [0u8];
    if i2c.write_read_async(ADDR, &[WHO_AM_I], &mut id).await.is_err() {
        warn!("imu: MPU6886 not responding");
        return;
    }
    info!("imu: WHO_AM_I 0x{:02x}", id[0]);
    let _ = i2c.write_async(ADDR, &[PWR_MGMT_1, 0x00]).await;
    embassy_time::Timer::after_millis(20).await;
    let _ = i2c.write_async(ADDR, &[ACCEL_CONFIG, 0x10]).await; // ±8 g

    let mut ticker = Ticker::every(Duration::from_millis(100));
    let mut armed = false;
    let mut flipped = false;
    let mut flip_votes: i8 = 0;
    let mut n: u32 = 0;
    loop {
        match select(ticker.next(), TILT_ARMED.wait()).await {
            Either::Second(a) => {
                armed = a;
                continue;
            }
            Either::First(()) => {}
        }
        let mut raw = [0u8; 6];
        if i2c.write_read_async(ADDR, &[ACCEL_XOUT_H], &mut raw).await.is_err() {
            continue;
        }
        let g = |i: usize| i16::from_be_bytes([raw[i], raw[i + 1]]) as f32 / LSB_G;
        let (ax, ay, _az) = (g(0), g(2), g(4));
        n = n.wrapping_add(1);
        if n % 300 == 1 {
            info!("imu: ax {} ay {}", ax, ay);
        }
        // Orientation: the long axis (Y) points along gravity when held
        // upright. Require 1 s of consistent readings beyond 0.6 g to flip.
        let want = if ay > 0.6 {
            Some(false)
        } else if ay < -0.6 {
            Some(true)
        } else {
            None
        };
        match want {
            Some(w) if w != flipped => {
                flip_votes += 1;
                if flip_votes >= 10 {
                    flipped = w;
                    flip_votes = 0;
                    let _ = EVENTS.try_send(Event::Rotated { flipped });
                }
            }
            _ => flip_votes = 0,
        }
        if armed {
            // Small-angle approximation: degrees ≈ 57.3 · a/g.
            let deg = |a: f32| (a.clamp(-1.0, 1.0) * 57.3) as i8;
            let (x, y) = if flipped { (-deg(ax), -deg(ay)) } else { (deg(ax), deg(ay)) };
            let _ = EVENTS.try_send(Event::Tilt { x, y });
        }
    }
}
