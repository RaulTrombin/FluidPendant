//! Persistent records (postcard-encoded by the firmware storage layer).
//! Every record carries a version; on mismatch the firmware resets it to
//! defaults (`Settings`, `KnownMachines`) or drops it (`WifiCreds`).

use heapless::{String, Vec};
use serde::{Deserialize, Serialize};

pub const SETTINGS_VERSION: u8 = 1;
pub const WIFI_VERSION: u8 = 1;
pub const MACHINES_VERSION: u8 = 1;
pub const MAX_KNOWN: usize = 8;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StaticIp {
    pub ip: [u8; 4],
    pub gateway: [u8; 4],
    pub netmask: [u8; 4],
    pub dns: [u8; 4],
}

/// Station credentials. The SoftAP password is never stored.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WifiCreds {
    pub version: u8,
    pub ssid: String<32>,
    pub password: String<64>,
    pub static_ip: Option<StaticIp>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum Rotation {
    /// Follow the IMU (portrait, buttons down / up).
    Auto,
    Normal,
    Flipped,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Settings {
    pub version: u8,
    /// 1..=5
    pub brightness: u8,
    /// Index into [`DIM_TIMEOUTS_S`].
    pub dim_timeout: u8,
    pub sound: bool,
    /// 1..=3
    pub volume: u8,
    /// Index into [`crate::rtttl::TUNES`].
    pub tune: u8,
    pub rotation: Rotation,
    pub tilt_jog: bool,
    /// Also the mDNS hostname. Empty = `fluidpendant-xxxx`.
    pub device_name: String<24>,
}

/// Seconds; 0 = never.
pub const DIM_TIMEOUTS_S: [u16; 5] = [15, 30, 60, 300, 0];

impl Default for Settings {
    fn default() -> Self {
        Self {
            version: SETTINGS_VERSION,
            brightness: 4,
            dim_timeout: 1,
            sound: true,
            volume: 2,
            tune: 0,
            // Auto follows the IMU; opt-in until the axis sign is confirmed on a device.
            rotation: Rotation::Normal,
            tilt_jog: false,
            device_name: String::new(),
        }
    }
}

/// A FluidNC controller we have seen or the user entered.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MachineAddr {
    /// IPv4 address (resolved). Manual hostnames are resolved before storing.
    pub ip: [u8; 4],
    pub telnet_port: u16,
    pub http_port: u16,
    pub name: String<24>,
    pub version: String<16>,
}

impl MachineAddr {
    pub fn new(ip: [u8; 4]) -> Self {
        Self { ip, telnet_port: 23, http_port: 80, name: String::new(), version: String::new() }
    }
    pub fn same_endpoint(&self, o: &MachineAddr) -> bool {
        self.ip == o.ip && self.telnet_port == o.telnet_port
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct KnownMachines {
    pub version: u8,
    /// Most recently used first.
    pub list: Vec<MachineAddr, MAX_KNOWN>,
}

impl KnownMachines {
    pub fn new() -> Self {
        Self { version: MACHINES_VERSION, list: Vec::new() }
    }
    /// Insert or move to front (MRU); drops the oldest when full.
    pub fn touch(&mut self, m: &MachineAddr) {
        if let Some(i) = self.list.iter().position(|k| k.same_endpoint(m)) {
            self.list.remove(i);
        }
        if self.list.is_full() {
            self.list.pop();
        }
        let _ = self.list.insert(0, m.clone());
    }
}

/// Parse `a.b.c.d` or `a.b.c.d:port`.
pub fn parse_ip_port(s: &str, default_port: u16) -> Option<([u8; 4], u16)> {
    let (ip_s, port) = match s.trim().rsplit_once(':') {
        Some((i, p)) => (i, p.parse().ok()?),
        None => (s.trim(), default_port),
    };
    Some((parse_ip(ip_s)?, port))
}

pub fn parse_ip(s: &str) -> Option<[u8; 4]> {
    let mut out = [0u8; 4];
    let mut it = s.trim().split('.');
    for o in out.iter_mut() {
        *o = it.next()?.parse().ok()?;
    }
    it.next().is_none().then_some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mru_known_machines() {
        let mut k = KnownMachines::new();
        for i in 0..10u8 {
            k.touch(&MachineAddr::new([10, 0, 0, i]));
        }
        assert_eq!(k.list.len(), MAX_KNOWN);
        assert_eq!(k.list[0].ip, [10, 0, 0, 9]);
        k.touch(&MachineAddr::new([10, 0, 0, 5]));
        assert_eq!(k.list[0].ip, [10, 0, 0, 5]);
        assert_eq!(k.list.len(), MAX_KNOWN);
    }

    #[test]
    fn postcard_roundtrip() {
        let s = Settings::default();
        let mut buf = [0u8; 128];
        let b = postcard::to_slice(&s, &mut buf).unwrap();
        assert_eq!(postcard::from_bytes::<Settings>(b).unwrap(), s);
        let mut k = KnownMachines::new();
        k.touch(&MachineAddr::new([192, 168, 1, 50]));
        let mut buf = [0u8; 512];
        let b = postcard::to_slice(&k, &mut buf).unwrap();
        assert_eq!(postcard::from_bytes::<KnownMachines>(b).unwrap(), k);
    }

    #[test]
    fn ip_parse() {
        assert_eq!(parse_ip_port("192.168.1.5", 23), Some(([192, 168, 1, 5], 23)));
        assert_eq!(parse_ip_port("10.0.0.2:2424", 23), Some(([10, 0, 0, 2], 2424)));
        assert_eq!(parse_ip("1.2.3"), None);
        assert_eq!(parse_ip("1.2.3.4.5"), None);
        assert_eq!(parse_ip("256.1.1.1"), None);
    }
}
