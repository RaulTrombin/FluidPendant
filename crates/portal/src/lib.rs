//! Captive portal building blocks (`no_std`, host-tested):
//! - [`dhcp`]: a tiny DHCP server for the SoftAP (esp-radio ships none)
//! - [`dns`]: answers every A query with the portal address
//! - [`http`]: request parsing and the portal routes
//! - [`form`]: parsing the setup form
#![no_std]

pub mod dhcp;
pub mod dns;
pub mod form;
pub mod http;

/// SoftAP address; phones are told to use it as router and DNS.
pub const AP_IP: [u8; 4] = [192, 168, 4, 1];
pub const AP_NETMASK: [u8; 4] = [255, 255, 255, 0];

/// The setup page, gzip-compressed at build time.
pub static INDEX_HTML_GZ: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/index.html.gz"));

/// Generate the 8-character SoftAP password from random bytes. Avoids
/// look-alike characters (0/O, 1/l/I) because it is typed from the screen.
pub fn ap_password(random: [u8; 8]) -> heapless::String<16> {
    const ALPHABET: &[u8] = b"abcdefghjkmnpqrstuvwxyz23456789";
    random.iter().map(|b| ALPHABET[*b as usize % ALPHABET.len()] as char).collect()
}

/// `FluidPendant-XXXX` from the last two MAC bytes.
pub fn ap_ssid(mac: [u8; 6]) -> heapless::String<32> {
    use core::fmt::Write;
    let mut s = heapless::String::new();
    let _ = write!(s, "FluidPendant-{:02X}{:02X}", mac[4], mac[5]);
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn page_is_gzipped_and_small() {
        assert_eq!(&INDEX_HTML_GZ[..2], &[0x1f, 0x8b]);
        assert!(INDEX_HTML_GZ.len() <= 20 * 1024);
    }

    #[test]
    fn ssid_and_password() {
        assert_eq!(ap_ssid([0x02, 0x00, 0x00, 0x00, 0x1a, 0x2b]).as_str(), "FluidPendant-1A2B");
        let p = ap_password([0, 1, 2, 3, 250, 251, 252, 253]);
        assert_eq!(p.len(), 8);
        assert!(p.chars().all(|c| c.is_ascii_alphanumeric() && !"01lIO".contains(c)));
    }
}
