//! Debug console on the USB serial (UART0 RX). Lets the host drive the UI
//! without touching the device and grab screenshots:
//!
//! `a`/`b`/`p` short press, `A`/`B`/`P` long press, `H` hold A for 2.5 s,
//! `D` hold A for 6 s, `s` screenshot (RLE frames in the log), `?` help.

use app::{Button, Event, Press};
use defmt::info;
use embassy_time::Timer;
use esp_hal::uart::{Config, UartRx};

use crate::{EVENTS, board::ConsolePeripherals, ui_task::SCREENSHOT};

async fn press(b: Button, hold_ms: u64) {
    EVENTS.send(Event::Input(b, Press::Down)).await;
    let long = if b == Button::Pwr { 2000 } else { 700 };
    if hold_ms >= long {
        Timer::after_millis(long).await;
        EVENTS.send(Event::Input(b, Press::Long)).await;
        Timer::after_millis(hold_ms - long).await;
    } else {
        Timer::after_millis(hold_ms).await;
        EVENTS.send(Event::Input(b, Press::Short)).await;
    }
    EVENTS.send(Event::Input(b, Press::Up)).await;
}

#[embassy_executor::task]
pub async fn console_task(p: ConsolePeripherals) {
    let Ok(rx) = UartRx::new(p.uart, Config::default()) else {
        info!("console: UART init failed");
        return;
    };
    let mut rx = rx.with_rx(p.rx).into_async();
    info!("console ready: a b p (short) A B P (long) H (hold A 2.5s) s (screenshot)");
    let mut buf = [0u8; 16];
    // `@a.b.c.d:port\n` adds a machine to the list (debugging reachability).
    let mut addr_line: Option<heapless::String<24>> = None;
    loop {
        let n = match rx.read_async(&mut buf).await {
            Ok(n) => n,
            Err(e) => {
                // Never spin: a persistent error would starve the executor.
                defmt::warn!("console: rx error {}", defmt::Debug2Format(&e));
                Timer::after_millis(50).await;
                continue;
            }
        };
        for &c in &buf[..n] {
            if let Some(l) = addr_line.as_mut() {
                if c == b'\n' || c == b'\r' {
                    if let Some((ip, port)) = app::records::parse_ip_port(l, 23) {
                        let mut m = app::records::MachineAddr::new(ip);
                        m.telnet_port = port;
                        m.name = fluidnc_proto::trunc("console");
                        info!("console: adding machine {}", l.as_str());
                        EVENTS.send(Event::MachineFound(m)).await;
                    }
                    addr_line = None;
                } else {
                    let _ = l.push(c as char);
                }
                continue;
            }
            match c {
                b'@' => addr_line = Some(heapless::String::new()),
                b'a' => press(Button::A, 80).await,
                b'b' => press(Button::B, 80).await,
                b'p' => press(Button::Pwr, 80).await,
                b'A' => press(Button::A, 900).await,
                b'B' => press(Button::B, 900).await,
                b'P' => press(Button::Pwr, 2200).await,
                b'H' => press(Button::A, 2500).await,
                b'D' => press(Button::A, 6000).await,
                b's' => SCREENSHOT.signal(()),
                b'?' => info!("console: a b p A B P H D s"),
                _ => {}
            }
        }
    }
}

/// Screenshot dump: run-length encoded (count, hi, lo) triples logged in
/// chunks between `SHOT begin`/`SHOT end`; `tools/devctl.py` rebuilds a PNG.
pub fn shot_begin() {
    info!("SHOT begin {}x{}", ui::theme::W, ui::theme::H);
}

pub fn shot_pixels(px: &[u16]) {
    let mut chunk: heapless::Vec<u8, 252> = heapless::Vec::new();
    let mut i = 0;
    while i < px.len() {
        let c = px[i];
        let mut n = 1;
        while i + n < px.len() && px[i + n] == c && n < 255 {
            n += 1;
        }
        if chunk.len() + 3 > chunk.capacity() {
            defmt::info!("SHOT 0 {=[u8]}", chunk.as_slice());
            chunk.clear();
        }
        let _ = chunk.extend_from_slice(&[n as u8, (c >> 8) as u8, c as u8]);
        i += n;
    }
    if !chunk.is_empty() {
        defmt::info!("SHOT 0 {=[u8]}", chunk.as_slice());
    }
}

pub fn shot_end() {
    info!("SHOT end");
}
