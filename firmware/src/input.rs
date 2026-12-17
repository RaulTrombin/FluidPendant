//! Button polling (5 ms), debounce and gesture classification.
//!
//! Emits `Down` on press, `Long` once at the threshold while held, `Short`
//! on release before the threshold and `Up` on every release.

use app::{Button, Event, Press};
use ariel_os::gpio::{Input, Level, Pull};
use embassy_time::{Duration, Instant, Ticker};

use crate::{EVENTS, board::ButtonPeripherals};

const LONG_AB: Duration = Duration::from_millis(700);
const LONG_PWR: Duration = Duration::from_millis(2000);
const DEBOUNCE: u8 = 3; // samples (15 ms)

struct Btn {
    which: Button,
    pin: Input<'static>,
    pressed: bool,
    count: u8,
    since: Instant,
    long_sent: bool,
    /// Held when the task started (power-on press / factory reset hold):
    /// ignore until released, then report only `Up`.
    held_at_boot: bool,
}

impl Btn {
    fn poll(&mut self, now: Instant) -> heapless::Vec<Press, 2> {
        let mut out = heapless::Vec::new();
        let raw = self.pin.get_level() == Level::Low;
        if raw != self.pressed {
            self.count += 1;
            if self.count >= DEBOUNCE {
                self.count = 0;
                self.pressed = raw;
                if raw {
                    self.since = now;
                    self.long_sent = false;
                    let _ = out.push(Press::Down);
                } else {
                    if self.held_at_boot {
                        self.held_at_boot = false;
                    } else if !self.long_sent {
                        let _ = out.push(Press::Short);
                    }
                    let _ = out.push(Press::Up);
                }
            }
        } else {
            self.count = 0;
            let long = if self.which == Button::Pwr { LONG_PWR } else { LONG_AB };
            if self.pressed && !self.long_sent && !self.held_at_boot && now - self.since >= long {
                self.long_sent = true;
                let _ = out.push(Press::Long);
            }
        }
        out
    }
}

/// True if button A is held right now (sampled once at boot).
pub fn a_held(pin: &Input<'static>) -> bool {
    pin.get_level() == Level::Low
}

pub fn pins(p: ButtonPeripherals) -> (Input<'static>, Input<'static>, Input<'static>) {
    (Input::new(p.a, Pull::None), Input::new(p.b, Pull::None), Input::new(p.pwr, Pull::None))
}

#[embassy_executor::task]
pub async fn input_task(a: Input<'static>, b: Input<'static>, pwr: Input<'static>) {
    let now = Instant::now();
    let mk = |which, pin: Input<'static>| {
        let held = pin.get_level() == Level::Low;
        Btn { which, pin, pressed: held, count: 0, since: now, long_sent: false, held_at_boot: held }
    };
    let mut btns = [mk(Button::A, a), mk(Button::B, b), mk(Button::Pwr, pwr)];
    let mut t = Ticker::every(Duration::from_millis(5));
    loop {
        t.next().await;
        let now = Instant::now();
        for btn in btns.iter_mut() {
            for p in btn.poll(now) {
                // The panic button must never be dropped: block if the queue is full.
                EVENTS.send(Event::Input(btn.which, p)).await;
            }
        }
    }
}
