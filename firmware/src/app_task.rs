//! The app task: owns the [`app::Model`] and the persistent store, feeds
//! events into `app::update`, executes effects and publishes the model.

use app::{Effect, Event, Model};
use defmt::{debug, info, warn};
use embassy_futures::select::{Either, select};
use embassy_time::{Duration, Instant, Ticker};

use crate::{
    EVENTS,
    outputs::{OUT, OutCmd},
    storage::Store,
    ui_task::MODEL,
};

#[cfg(feature = "radio")]
use crate::net::{NET, NetCmd};
#[cfg(feature = "radio")]
use crate::session::{SESSION, SessionCmd};

#[embassy_executor::task]
pub async fn app_task(mut store: Store, factory_hold: bool) {
    let (settings, mut creds, known) = (store.settings().await, store.wifi().await, store.machines().await);
    info!("storage: creds={} known={} factory_hold={}", creds.is_some(), known.list.len(), factory_hold);
    let mut m = Model::new();
    let tx = MODEL.sender();
    let now = || Instant::now().as_millis();
    let boot = Event::Boot { settings, has_creds: creds.is_some(), known, factory_hold };
    let mut pending: Option<Event> = Some(boot);
    let mut tick = Ticker::every(Duration::from_millis(100));
    let mut stats_ticks: u32 = 0;
    let mut last_screen = core::mem::discriminant(&m.screen);
    let mut last_visible = (m.screen.clone(), m.overlay.clone(), m.dim);
    loop {
        let ev = match pending.take() {
            Some(e) => e,
            None => match select(EVENTS.receive(), tick.next()).await {
                Either::First(e) => e,
                Either::Second(()) => Event::Tick,
            },
        };
        let is_tick = matches!(ev, Event::Tick);
        if is_tick {
            stats_ticks += 1;
            if stats_ticks % 300 == 50 {
                info!(
                    "stats: executor stack headroom >= {} B (+~5 KiB unpainted), heap free {} (min {})",
                    crate::stack_headroom().unwrap_or(0),
                    crate::heap_free(),
                    crate::heap_min()
                );
            }
        }
        if let Event::Input(b, p) = &ev {
            debug!("input {} {}", b, p);
        } else if !is_tick {
            debug!("event {}", defmt::Debug2Format(&ev));
        }
        let fx = app::update(&mut m, ev, now());
        for e in fx {
            debug!("effect {}", defmt::Debug2Format(&e));
            match e {
                Effect::Backlight(l) => OUT.send(OutCmd::Backlight(l)).await,
                Effect::Play(s) => {
                    let _ = OUT.try_send(OutCmd::Play(s, m.settings.volume));
                }
                Effect::Led(n) => {
                    let _ = OUT.try_send(OutCmd::Led(n));
                }
                Effect::PowerOff => OUT.send(OutCmd::PowerOff).await,
                Effect::SaveSettings(s) => store.save_settings(&s).await,
                Effect::SaveKnown(k) => store.save_machines(&k).await,
                Effect::SaveWifi(w) => {
                    store.save_wifi(&w).await;
                    #[allow(unused_assignments)]
                    {
                        creds = Some(w);
                    }
                }
                Effect::FactoryReset => {
                    warn!("FACTORY RESET");
                    store.wipe().await;
                    embassy_time::Timer::after_millis(200).await;
                    esp_hal::system::software_reset();
                }
                Effect::ArmTilt(on) => crate::imu::TILT_ARMED.signal(on),
                Effect::SetRotation(_) => {} // the UI task follows settings + IMU from the model
                #[cfg(feature = "radio")]
                Effect::ConnectWifi => match &creds {
                    Some(c) => NET.send(NetCmd::Connect(c.clone(), m.settings.device_name.clone())).await,
                    None => warn!("ConnectWifi without creds"),
                },
                #[cfg(feature = "radio")]
                Effect::StartProvisioning => NET.send(NetCmd::StartAp).await,
                #[cfg(feature = "radio")]
                Effect::StopProvisioning => NET.send(NetCmd::StopAp).await,
                #[cfg(feature = "radio")]
                Effect::StartDiscovery => {
                    crate::discovery::DISCOVERY.signal(m.known.clone());
                }
                #[cfg(feature = "radio")]
                Effect::Connect(a) => SESSION.send(SessionCmd::Connect(a)).await,
                #[cfg(feature = "radio")]
                Effect::Disconnect => SESSION.send(SessionCmd::Disconnect).await,
                #[cfg(feature = "radio")]
                Effect::Realtime(b) => crate::session::send_realtime(b),
                #[cfg(feature = "radio")]
                Effect::Send(line) => SESSION.send(SessionCmd::Line(line)).await,
                #[cfg(feature = "radio")]
                Effect::ListFiles { path, offset } => SESSION.send(SessionCmd::List { path, offset }).await,
                #[cfg(not(feature = "radio"))]
                other => debug!("effect not wired: {}", defmt::Debug2Format(&other)),
            }
        }
        let d = core::mem::discriminant(&m.screen);
        if d != last_screen {
            info!("screen -> {}", defmt::Debug2Format(&m.screen));
            last_screen = d;
        }
        // Ticks can change the screen too (timeouts): publish on any visible change.
        let visible = (m.screen.clone(), m.overlay.clone(), m.dim);
        if !is_tick || needs_frame(&m) || visible != last_visible {
            tx.send(m.clone());
        }
        last_visible = visible;
    }
}

/// Ticks only change the picture on screens with time-driven state.
fn needs_frame(m: &Model) -> bool {
    use app::Screen;
    matches!(
        m.screen,
        Screen::Boot { .. }
            | Screen::FactoryHold { .. }
            | Screen::Confirm { hold_since: Some(_), .. }
            | Screen::Dashboard { .. }
    ) || matches!(m.overlay, Some(app::Overlay::PowerOffPrompt { hold_since: Some(_) }))
}
