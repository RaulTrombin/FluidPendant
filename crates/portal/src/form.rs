//! Parse and validate the setup form.

use app::records::{MachineAddr, StaticIp, WIFI_VERSION, WifiCreds, parse_ip, parse_ip_port};
use fluidnc_proto::url::decode_form;
use heapless::{String, Vec};

#[derive(Debug, PartialEq, Eq)]
pub struct Submission {
    pub creds: WifiCreds,
    pub device_name: String<24>,
    pub hosts: Vec<MachineAddr, 4>,
}

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum FormError {
    MissingSsid,
    TooLong,
    BadIp,
    BadName,
    BadEncoding,
    ShortPassword,
}

impl FormError {
    pub fn text(self) -> &'static str {
        match self {
            FormError::MissingSsid => "network name is required",
            FormError::TooLong => "a field is too long",
            FormError::BadIp => "invalid IP address",
            FormError::BadName => "device name: use letters, digits and '-'",
            FormError::BadEncoding => "bad form encoding",
            FormError::ShortPassword => "WPA passwords need at least 8 characters",
        }
    }
}

fn field<const N: usize>(v: &str) -> Result<String<N>, FormError> {
    let mut s: String<N> = String::new();
    // decode_form reports both bad encoding and overflow as Err.
    if v.len() > 3 * N {
        return Err(FormError::TooLong);
    }
    decode_form(v, &mut s).map_err(|_| FormError::BadEncoding)?;
    Ok(s)
}

pub fn parse(body: &str) -> Result<Submission, FormError> {
    let (mut ssid, mut pw) = (String::<32>::new(), String::<64>::new());
    let (mut ip, mut gw, mut mask, mut dns) =
        (String::<16>::new(), String::<16>::new(), String::<16>::new(), String::<16>::new());
    let mut name = String::<24>::new();
    let mut hosts_s = String::<96>::new();
    for kv in body.split('&') {
        let (k, v) = kv.split_once('=').unwrap_or((kv, ""));
        match k {
            "ssid" => ssid = field(v)?,
            "pw" => pw = field(v)?,
            "ip" => ip = field(v)?,
            "gw" => gw = field(v)?,
            "mask" => mask = field(v)?,
            "dns" => dns = field(v)?,
            "name" => name = field(v)?,
            "hosts" => hosts_s = field(v)?,
            _ => {}
        }
    }
    if ssid.is_empty() {
        return Err(FormError::MissingSsid);
    }
    if !pw.is_empty() && pw.len() < 8 {
        return Err(FormError::ShortPassword);
    }
    let static_ip = if ip.trim().is_empty() {
        None
    } else {
        let ipa = parse_ip(&ip).ok_or(FormError::BadIp)?;
        let maskv =
            if mask.trim().is_empty() { [255, 255, 255, 0] } else { parse_ip(&mask).ok_or(FormError::BadIp)? };
        let gwv =
            if gw.trim().is_empty() { [ipa[0], ipa[1], ipa[2], 1] } else { parse_ip(&gw).ok_or(FormError::BadIp)? };
        let dnsv = if dns.trim().is_empty() { gwv } else { parse_ip(&dns).ok_or(FormError::BadIp)? };
        Some(StaticIp { ip: ipa, gateway: gwv, netmask: maskv, dns: dnsv })
    };
    let name_t = name.trim();
    if !name_t.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') || name_t.starts_with('-') {
        return Err(FormError::BadName);
    }
    let mut hosts = Vec::new();
    for h in hosts_s.split([',', ' ']).map(str::trim).filter(|h| !h.is_empty()) {
        let (ip, port) = parse_ip_port(h, 23).ok_or(FormError::BadIp)?;
        let mut m = MachineAddr::new(ip);
        m.telnet_port = port;
        let _ = hosts.push(m);
    }
    Ok(Submission {
        creds: WifiCreds { version: WIFI_VERSION, ssid, password: pw, static_ip },
        device_name: fluidnc_proto::trunc(name_t),
        hosts,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn minimal() {
        let s = parse("ssid=My+Shop&pw=s3cret%21%21").unwrap();
        assert_eq!(s.creds.ssid.as_str(), "My Shop");
        assert_eq!(s.creds.password.as_str(), "s3cret!!");
        assert!(s.creds.static_ip.is_none());
        assert!(s.hosts.is_empty());
    }

    #[test]
    fn full() {
        let s = parse("ssid=shop&pw=12345678&ip=192.168.1.50&gw=&mask=&dns=1.1.1.1&name=laser-pendant&hosts=192.168.1.60%2C+192.168.1.61%3A2424").unwrap();
        let st = s.creds.static_ip.unwrap();
        assert_eq!(st.ip, [192, 168, 1, 50]);
        assert_eq!(st.gateway, [192, 168, 1, 1]);
        assert_eq!(st.netmask, [255, 255, 255, 0]);
        assert_eq!(st.dns, [1, 1, 1, 1]);
        assert_eq!(s.device_name.as_str(), "laser-pendant");
        assert_eq!(s.hosts.len(), 2);
        assert_eq!(s.hosts[1].telnet_port, 2424);
    }

    #[test]
    fn errors() {
        assert_eq!(parse("pw=x"), Err(FormError::MissingSsid));
        assert_eq!(parse("ssid=a&pw=short"), Err(FormError::ShortPassword));
        assert_eq!(parse("ssid=a&ip=300.1.1.1"), Err(FormError::BadIp));
        assert_eq!(parse("ssid=a&name=bad+name"), Err(FormError::BadName));
        assert_eq!(parse("ssid=a&hosts=foo"), Err(FormError::BadIp));
        assert_eq!(parse("ssid=%zz"), Err(FormError::BadEncoding));
        assert!(parse("ssid=aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa").is_err());
        // Open network: empty password is fine.
        assert!(parse("ssid=guest&pw=").is_ok());
    }
}
