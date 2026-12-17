//! Outputs task: backlight (LEDC ch0 on G27), buzzer (LEDC ch1 on G2, RTTTL),
//! red LED (G19), battery ADC (G38) and the power latch (G4).

use app::{Sound, rtttl};
use defmt::{debug, info};
use embassy_futures::select::{Either, select};
use embassy_sync::{blocking_mutex::raw::CriticalSectionRawMutex, channel::Channel};
use embassy_time::{Duration, Instant, Timer};
use esp_hal::{
    analog::adc::{Adc, AdcConfig, Attenuation},
    gpio::{Level, Output, OutputConfig},
    ledc::{
        LSGlobalClkSource, Ledc, LowSpeed,
        channel::{self, ChannelIFace},
        timer::{self, TimerIFace},
    },
    time::Rate,
};

use crate::{EVENTS, board::OutputPeripherals};

#[derive(Clone, Copy, Debug, PartialEq, Eq, defmt::Format)]
pub enum OutCmd {
    Backlight(u8),
    Play(Sound, u8 /* volume 1..=3 */),
    Led(u8),
    PowerOff,
}

pub static OUT: Channel<CriticalSectionRawMutex, OutCmd, 8> = Channel::new();

const BACKLIGHT_PCT: [u8; 6] = [0, 8, 25, 45, 70, 100];

fn duty_for_volume(v: u8) -> u8 {
    match v {
        1 => 3,
        2 => 12,
        _ => 50,
    }
}

/// Li-ion voltage → percent (rough curve, mV of the cell).
fn battery_pct(mv: u32) -> u8 {
    const CURVE: [(u32, u8); 8] =
        [(3300, 0), (3500, 5), (3600, 10), (3700, 30), (3800, 50), (3900, 65), (4000, 80), (4150, 100)];
    if mv <= CURVE[0].0 {
        return 0;
    }
    for w in CURVE.windows(2) {
        let ((v0, p0), (v1, p1)) = (w[0], w[1]);
        if mv <= v1 {
            return p0 + ((mv - v0) * (p1 - p0) as u32 / (v1 - v0)) as u8;
        }
    }
    100
}

#[embassy_executor::task]
pub async fn outputs_task(p: OutputPeripherals, mut hold: Output<'static>) {
    let mut ledc = Ledc::new(p.ledc);
    ledc.set_global_slow_clock(LSGlobalClkSource::APBClk);
    let mut bl_timer = ledc.timer::<LowSpeed>(timer::Number::Timer0);
    let r_timer = bl_timer.configure(timer::config::Config {
        duty: timer::config::Duty::Duty10Bit,
        clock_source: timer::LSClockSource::APBClk,
        // The panel's backlight driver ignores fast PWM: at 5 kHz the pin
        // toggled correctly but the LEDs stayed dark. 256 Hz (as M5GFX uses)
        // gives pulses long enough for the driver to switch on.
        frequency: Rate::from_hz(256),
    });
    let mut bl = ledc.channel(channel::Number::Channel0, p.backlight);
    let r_ch = bl.configure(channel::config::Config {
        timer: &bl_timer,
        duty_pct: 0,
        drive_mode: esp_hal::gpio::DriveMode::PushPull,
    });
    info!("backlight: timer ok={} channel ok={}", r_timer.is_ok(), r_ch.is_ok());
    let mut buz_timer = ledc.timer::<LowSpeed>(timer::Number::Timer1);
    let mut buz_pin = p.buzzer;
    let mut led = Output::new(p.led, Level::Low, OutputConfig::default());

    let mut adc_cfg = AdcConfig::new();
    let mut bat_pin = adc_cfg.enable_pin(p.bat, Attenuation::_11dB);
    let mut adc = Adc::new(p.adc, adc_cfg);

    let mut next_bat = Instant::now();
    loop {
        let wait = next_bat.saturating_duration_since(Instant::now());
        match select(OUT.receive(), Timer::after(wait)).await {
            Either::First(cmd) => match cmd {
                OutCmd::Backlight(level) => {
                    let pct = BACKLIGHT_PCT[(level as usize).min(5)];
                    let r = bl.set_duty(pct);
                    debug!("backlight {}% ok={}", pct, r.is_ok());
                }
                OutCmd::Led(n) => {
                    for _ in 0..n {
                        led.set_high();
                        Timer::after_millis(120).await;
                        led.set_low();
                        Timer::after_millis(120).await;
                    }
                }
                OutCmd::Play(s, vol) => {
                    let tune = match s {
                        Sound::Click => rtttl::CLICK,
                        Sound::Confirm => rtttl::CONFIRM,
                        Sound::Error => rtttl::ERROR_TUNE,
                        Sound::Alarm => rtttl::ALARM_TUNE,
                        Sound::Done(i) => rtttl::TUNES[i as usize % rtttl::TUNES.len()].1,
                    };
                    for n in rtttl::parse(tune) {
                        if n.hz >= 100 {
                            let ok = buz_timer
                                .configure(timer::config::Config {
                                    duty: timer::config::Duty::Duty10Bit,
                                    clock_source: timer::LSClockSource::APBClk,
                                    frequency: Rate::from_hz(n.hz as u32),
                                })
                                .is_ok();
                            if ok {
                                let mut ch = ledc.channel(channel::Number::Channel1, buz_pin.reborrow());
                                let _ = ch.configure(channel::config::Config {
                                    timer: &buz_timer,
                                    duty_pct: duty_for_volume(vol),
                                    drive_mode: esp_hal::gpio::DriveMode::PushPull,
                                });
                                Timer::after(Duration::from_millis(n.ms as u64 * 9 / 10)).await;
                                let _ = ch.set_duty(0);
                                Timer::after(Duration::from_millis(n.ms as u64 / 10)).await;
                                continue;
                            }
                        }
                        Timer::after(Duration::from_millis(n.ms as u64)).await;
                    }
                }
                OutCmd::PowerOff => {
                    info!("power off: releasing HOLD");
                    let _ = bl.set_duty(0);
                    Timer::after_millis(50).await;
                    hold.set_low();
                    // On USB power the board stays up: show nothing and idle.
                    loop {
                        Timer::after_secs(3600).await;
                    }
                }
            },
            Either::Second(()) => {
                next_bat = Instant::now() + Duration::from_secs(15);
                let mut acc = 0u32;
                for _ in 0..8 {
                    acc += nb_read(&mut adc, &mut bat_pin) as u32;
                }
                let raw = acc / 8;
                // ~3.3 V full scale at 11 dB, ×2 divider.
                let mv = raw * 3300 / 4095 * 2;
                let pct = battery_pct(mv);
                debug!("battery raw {} ~{} mV {}%", raw, mv, pct);
                let _ = EVENTS.try_send(app::Event::Battery { percent: pct, charging: mv > 4250 });
            }
        }
    }
}

fn nb_read<'a, P>(
    adc: &mut Adc<'a, esp_hal::peripherals::ADC1<'a>, esp_hal::Blocking>,
    pin: &mut esp_hal::analog::adc::AdcPin<P, esp_hal::peripherals::ADC1<'a>>,
) -> u16
where
    P: esp_hal::analog::adc::AdcChannel,
{
    loop {
        match adc.read_oneshot(pin) {
            Ok(v) => return v,
            Err(nb::Error::WouldBlock) => continue,
            Err(_) => return 0,
        }
    }
}

#[cfg(test)]
mod tests {}
