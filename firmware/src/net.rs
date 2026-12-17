//! Wi-Fi manager: owns the esp-radio controller and the two embassy-net
//! stacks (station + SoftAP). See ADR 3 for runtime provisioning.
//!
//! - `Connect`: station mode from stored credentials, DHCP or static IP,
//!   reconnects with exponential backoff and reports RSSI.
//! - `StartAp`: scan, then start the `FluidPendant-XXXX` WPA2 hotspot with a
//!   fresh random password; the portal tasks serve it.
//! - Portal submissions are tested in AP+STA mode; only a working network is
//!   reported (and then saved by the app task).

use core::net::Ipv4Addr;

use app::{Event, records::WifiCreds};
use defmt::{info, warn};
use embassy_futures::select::{Either, Either3, select, select3};
use embassy_net::{ConfigV4, DhcpConfig, Ipv4Cidr, Runner, Stack, StackResources, StaticConfigV4};
use embassy_sync::{blocking_mutex::raw::CriticalSectionRawMutex, channel::Channel, watch::Watch};
use embassy_time::{Duration, Instant, Timer, with_timeout};
use esp_radio::wifi::{
    AuthMethod, ModeConfig, ScanConfig, WifiController, WifiDevice, WifiEvent, ap::AccessPointConfig,
    sta::StationConfig,
};
use heapless::{String, Vec};
use static_cell::StaticCell;

use crate::EVENTS;

#[derive(Clone)]
pub enum NetCmd {
    Connect(WifiCreds, String<24>),
    StartAp,
    StopAp,
}

// Hand-written so credentials can never reach the log.
impl defmt::Format for NetCmd {
    fn format(&self, f: defmt::Formatter) {
        match self {
            NetCmd::Connect(c, _) => defmt::write!(f, "Connect({=str})", c.ssid.as_str()),
            NetCmd::StartAp => defmt::write!(f, "StartAp"),
            NetCmd::StopAp => defmt::write!(f, "StopAp"),
        }
    }
}

pub static NET: Channel<CriticalSectionRawMutex, NetCmd, 4> = Channel::new();
/// Portal form submissions (parsed and validated by the portal task).
pub static SUBMIT: Channel<CriticalSectionRawMutex, portal::form::Submission, 1> = Channel::new();

#[derive(Clone, Debug)]
pub struct ScanEntry {
    pub ssid: String<32>,
    pub rssi: i8,
    pub secure: bool,
}
pub type ScanList = Vec<ScanEntry, 16>;
pub static SCAN: Watch<CriticalSectionRawMutex, ScanList, 2> = Watch::new();

#[derive(Clone, Debug, PartialEq)]
pub enum ProvState {
    Idle,
    Testing,
    Ok([u8; 4]),
    Fail(&'static str),
}
pub static PROV: Watch<CriticalSectionRawMutex, ProvState, 2> = Watch::new();

ariel_os::hal::define_peripherals!(RadioPeripherals { wifi: WIFI });

// 16 sweep probes + session + mDNS + DHCP client + DNS.
static STA_RES: StaticCell<StackResources<20>> = StaticCell::new();
static AP_RES: StaticCell<StackResources<6>> = StaticCell::new();

#[embassy_executor::task(pool_size = 2)]
async fn runner_task(mut r: Runner<'static, WifiDevice<'static>>) {
    r.run().await
}

fn random_u64() -> u64 {
    let rng = esp_hal::rng::Rng::new();
    ((rng.random() as u64) << 32) | rng.random() as u64
}

pub struct Radio {
    pub ctrl: WifiController<'static>,
    pub sta: Stack<'static>,
    pub ap: Stack<'static>,
}

/// Create the controller and stacks; spawns the stack runners.
pub fn init(spawner: &ariel_os::asynch::Spawner, p: RadioPeripherals) -> Option<Radio> {
    let (ctrl, ifaces) = match esp_radio::wifi::new(p.wifi, Default::default()) {
        Ok(v) => v,
        Err(_) => {
            warn!("esp-radio init failed");
            return None;
        }
    };
    let (sta, sta_runner) = embassy_net::new(
        ifaces.station,
        embassy_net::Config::dhcpv4(Default::default()),
        STA_RES.init(StackResources::new()),
        random_u64(),
    );
    let ap_cfg = embassy_net::Config::ipv4_static(StaticConfigV4 {
        address: Ipv4Cidr::new(Ipv4Addr::from(portal::AP_IP), 24),
        gateway: Some(Ipv4Addr::from(portal::AP_IP)),
        dns_servers: Default::default(),
    });
    let (ap, ap_runner) =
        embassy_net::new(ifaces.access_point, ap_cfg, AP_RES.init(StackResources::new()), random_u64());
    spawner.spawn(runner_task(sta_runner)).unwrap();
    spawner.spawn(runner_task(ap_runner)).unwrap();
    Some(Radio { ctrl, sta, ap })
}

fn prefix_len(mask: [u8; 4]) -> u8 {
    u32::from_be_bytes(mask).count_ones() as u8
}

fn apply_ip_config(sta: Stack<'static>, creds: &WifiCreds, hostname: &str) {
    match &creds.static_ip {
        Some(s) => {
            let mut cfg = StaticConfigV4 {
                address: Ipv4Cidr::new(Ipv4Addr::from(s.ip), prefix_len(s.netmask)),
                gateway: Some(Ipv4Addr::from(s.gateway)),
                dns_servers: Default::default(),
            };
            let _ = cfg.dns_servers.push(Ipv4Addr::from(s.dns));
            sta.set_config_v4(ConfigV4::Static(cfg));
        }
        None => {
            let mut c = DhcpConfig::default();
            c.hostname = hostname.try_into().ok();
            sta.set_config_v4(ConfigV4::Dhcp(c));
        }
    }
}

fn sta_config(c: &WifiCreds) -> StationConfig {
    let mut s = StationConfig::default().with_ssid(c.ssid.as_str().into()).with_password(c.password.as_str().into());
    if c.password.is_empty() {
        s = s.with_auth_method(AuthMethod::None);
    }
    s
}

pub fn hostname(device_name: &str) -> String<32> {
    use core::fmt::Write;
    let mut h = String::new();
    if device_name.is_empty() {
        let mac = esp_radio::wifi::station_mac();
        let _ = write!(h, "fluidpendant-{:02x}{:02x}", mac[4], mac[5]);
    } else {
        let _ = h.push_str(device_name);
    }
    h
}

/// Wait until the station stack has an address (DHCP) or `timeout`.
async fn wait_ip(sta: Stack<'static>, timeout: Duration) -> Option<[u8; 4]> {
    with_timeout(timeout, sta.wait_config_up()).await.ok()?;
    sta.config_v4().map(|c| c.address.address().octets())
}

fn ev(e: Event) {
    // Network events are informational; dropping one under load is harmless.
    let _ = EVENTS.try_send(e);
}

#[embassy_executor::task]
pub async fn net_task(mut ctrl: WifiController<'static>, sta: Stack<'static>, ap: Stack<'static>) {
    PROV.sender().send(ProvState::Idle);
    SCAN.sender().send(Vec::new());
    let mut next: Option<NetCmd> = None;
    loop {
        let cmd = match next.take() {
            Some(c) => c,
            None => NET.receive().await,
        };
        info!("net: {}", cmd);
        next = match cmd {
            NetCmd::Connect(creds, name) => run_sta(&mut ctrl, sta, &creds, &name).await,
            NetCmd::StartAp => run_ap(&mut ctrl, sta, ap).await,
            NetCmd::StopAp => None,
        };
    }
}

async fn stop(ctrl: &mut WifiController<'static>) {
    if ctrl.is_started().unwrap_or(false) {
        let _ = ctrl.stop_async().await;
    }
}

/// Station mode until another command arrives (which is returned).
async fn run_sta(
    ctrl: &mut WifiController<'static>,
    sta: Stack<'static>,
    creds: &WifiCreds,
    name: &str,
) -> Option<NetCmd> {
    stop(ctrl).await;
    if ctrl.set_config(&ModeConfig::Station(sta_config(creds))).is_err() {
        warn!("net: bad station config");
    }
    apply_ip_config(sta, creds, &hostname(name));
    if ctrl.start_async().await.is_err() {
        warn!("net: start failed");
    }
    // No modem sleep: with PowerSaveMode::Minimum the station stopped
    // receiving unicast (no ping replies, every TCP connect timed out) on a
    // real network. Responsiveness matters more than battery here (the feed
    // hold must reach the controller at once).
    let _ = ctrl.set_power_saving(esp_radio::wifi::PowerSaveMode::None);
    let mut attempt: u8 = 0;
    let mut ever_connected = false;
    loop {
        ev(Event::WifiConnecting { attempt });
        let connected = match select(with_timeout(Duration::from_secs(20), ctrl.connect_async()), NET.receive()).await {
            Either::Second(cmd) => return Some(cmd),
            Either::First(Ok(Ok(()))) => true,
            Either::First(_) => false,
        };
        let ip = if connected { wait_ip(sta, Duration::from_secs(15)).await } else { None };
        match ip {
            Some(ip) => {
                attempt = 0;
                ever_connected = true;
                let rssi = ctrl.rssi().unwrap_or(-100) as i8;
                info!(
                    "net: connected {}.{}.{}.{} rssi {} heap free {}",
                    ip[0],
                    ip[1],
                    ip[2],
                    ip[3],
                    rssi,
                    crate::heap_free()
                );
                ev(Event::WifiConnected { ip, rssi });
                // Monitor: RSSI every 10 s, until disconnect or a new command.
                loop {
                    match select3(
                        ctrl.wait_for_event(WifiEvent::StationDisconnected),
                        NET.receive(),
                        Timer::after_secs(10),
                    )
                    .await
                    {
                        Either3::First(()) => break,
                        Either3::Second(cmd) => {
                            let _ = ctrl.disconnect_async().await;
                            return Some(cmd);
                        }
                        Either3::Third(()) => ev(Event::WifiRssi(ctrl.rssi().unwrap_or(-100) as i8)),
                    }
                }
                warn!("net: link lost");
                ev(Event::WifiLost);
            }
            None => {
                let _ = ctrl.disconnect_async().await;
                attempt = attempt.saturating_add(1);
                warn!("net: connect attempt {} failed", attempt);
                if !ever_connected {
                    ev(Event::WifiFailed { attempts: attempt });
                }
            }
        }
        // Exponential backoff 2, 4, 8, 16, 30 s; a new command interrupts it.
        let backoff = Duration::from_secs((2u64 << attempt.min(4)).min(30));
        if let Either::Second(cmd) = select(Timer::after(backoff), NET.receive()).await {
            return Some(cmd);
        }
    }
}

async fn scan(ctrl: &mut WifiController<'static>) -> ScanList {
    let mut out = ScanList::new();
    if let Ok(list) = ctrl.scan_with_config_async(ScanConfig::default().with_max(24)).await {
        for n in list.iter() {
            if n.ssid.is_empty() || out.iter().any(|e: &ScanEntry| e.ssid.as_str() == n.ssid.as_str()) {
                continue;
            }
            let _ = out.push(ScanEntry {
                ssid: fluidnc_proto::trunc(&n.ssid),
                rssi: n.signal_strength,
                secure: !matches!(n.auth_method, None | Some(AuthMethod::None)),
            });
        }
        out.sort_unstable_by(|a, b| b.rssi.cmp(&a.rssi));
    }
    out
}

/// Provisioning hotspot until `StopAp` (returns `None`) or another command.
async fn run_ap(ctrl: &mut WifiController<'static>, sta: Stack<'static>, _ap: Stack<'static>) -> Option<NetCmd> {
    stop(ctrl).await;
    // The station interface is down in AP mode: stop its DHCP client.
    sta.set_config_v4(ConfigV4::None);
    // Scan first in plain station mode (scanning with the AP up hops channels).
    let _ = ctrl.set_config(&ModeConfig::Station(StationConfig::default()));
    if ctrl.start_async().await.is_ok() {
        let list = scan(ctrl).await;
        info!("net: scan found {} networks", list.len());
        SCAN.sender().send(list);
    }
    stop(ctrl).await;

    let ssid = portal::ap_ssid(esp_radio::wifi::access_point_mac());
    let mut rnd = [0u8; 8];
    let rng = esp_hal::rng::Rng::new();
    for b in rnd.iter_mut() {
        *b = rng.random() as u8;
    }
    let password = portal::ap_password(rnd);
    let ap_cfg = AccessPointConfig::default()
        .with_ssid(ssid.as_str().into())
        .with_password(password.as_str().into())
        .with_auth_method(AuthMethod::Wpa2Personal)
        .with_channel(6);
    if ctrl.set_config(&ModeConfig::AccessPoint(ap_cfg.clone())).is_err() || ctrl.start_async().await.is_err() {
        warn!("net: AP start failed");
    }
    info!("net: AP {} up, heap free {} (min {})", ssid.as_str(), crate::heap_free(), crate::heap_min());
    PROV.sender().send(ProvState::Idle);
    ev(Event::ApStarted { ssid: ssid.clone(), password });
    let mut success_at: Option<Instant> = None;
    loop {
        match select3(ctrl.wait_for_event(WifiEvent::AccessPointStationConnected), SUBMIT.receive(), NET.receive())
            .await
        {
            Either3::First(()) => {
                info!("net: client joined AP");
                ev(Event::ApClientJoined);
            }
            Either3::Second(sub) => {
                info!("net: testing {}", sub.creds.ssid.as_str());
                PROV.sender().send(ProvState::Testing);
                ev(Event::ProvisionTesting { ssid: sub.creds.ssid.clone() });
                stop(ctrl).await;
                let _ = ctrl.set_config(&ModeConfig::AccessPointStation(sta_config(&sub.creds), ap_cfg.clone()));
                apply_ip_config(sta, &sub.creds, &hostname(&sub.device_name));
                let _ = ctrl.start_async().await;
                let ok = matches!(with_timeout(Duration::from_secs(20), ctrl.connect_async()).await, Ok(Ok(())));
                let ip = if ok { wait_ip(sta, Duration::from_secs(15)).await } else { None };
                match ip {
                    Some(ip) => {
                        info!("net: test OK");
                        PROV.sender().send(ProvState::Ok(ip));
                        success_at = Some(Instant::now());
                        ev(Event::ProvisionResult {
                            creds: Some(sub.creds),
                            device_name: sub.device_name,
                            hosts: sub.hosts,
                        });
                    }
                    None => {
                        let why = if ok {
                            "no IP address (DHCP)"
                        } else {
                            "could not join (wrong password or out of range?)"
                        };
                        warn!("net: test failed: {}", why);
                        let _ = ctrl.disconnect_async().await;
                        PROV.sender().send(ProvState::Fail(why));
                        ev(Event::ProvisionResult { creds: None, device_name: String::new(), hosts: Vec::new() });
                    }
                }
            }
            Either3::Third(cmd) => {
                // Keep the hotspot up a few seconds after success so the
                // browser can read the final status.
                if let Some(t) = success_at {
                    let left = Duration::from_secs(6).checked_sub(t.elapsed()).unwrap_or(Duration::from_ticks(0));
                    Timer::after(left).await;
                }
                stop(ctrl).await;
                PROV.sender().send(ProvState::Idle);
                return match cmd {
                    NetCmd::StopAp => None,
                    other => Some(other),
                };
            }
        }
    }
}
