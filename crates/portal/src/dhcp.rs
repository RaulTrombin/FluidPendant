//! Minimal DHCP server (RFC 2131) for the provisioning SoftAP.
//!
//! Handles DISCOVER → OFFER and REQUEST → ACK (or NAK), and leases
//! `192.168.4.2..=.11` by client MAC. That covers a phone or two joining a
//! setup hotspot, which is all the portal needs.

use crate::{AP_IP, AP_NETMASK};

pub const SERVER_PORT: u16 = 67;
pub const CLIENT_PORT: u16 = 68;
const POOL_START: u8 = 2;
const POOL_SIZE: usize = 10;
const LEASE_S: u32 = 3600;
const MAGIC: [u8; 4] = [99, 130, 83, 99];

const DISCOVER: u8 = 1;
const OFFER: u8 = 2;
const REQUEST: u8 = 3;
const ACK: u8 = 5;
const NAK: u8 = 6;

#[derive(Default)]
pub struct Server {
    leases: [Option<[u8; 6]>; POOL_SIZE],
}

struct Parsed<'a> {
    xid: [u8; 4],
    flags: [u8; 2],
    chaddr: [u8; 6],
    msg_type: u8,
    requested: Option<[u8; 4]>,
    ciaddr: [u8; 4],
    _raw: &'a [u8],
}

fn parse(p: &[u8]) -> Option<Parsed<'_>> {
    if p.len() < 240 || p[0] != 1 || p[1] != 1 || p[2] != 6 || p[236..240] != MAGIC {
        return None;
    }
    let mut msg_type = 0;
    let mut requested = None;
    let mut i = 240;
    while i < p.len() {
        let code = p[i];
        if code == 255 {
            break;
        }
        if code == 0 {
            i += 1;
            continue;
        }
        let len = *p.get(i + 1)? as usize;
        let val = p.get(i + 2..i + 2 + len)?;
        match code {
            53 if len == 1 => msg_type = val[0],
            50 if len == 4 => requested = Some([val[0], val[1], val[2], val[3]]),
            _ => {}
        }
        i += 2 + len;
    }
    Some(Parsed {
        xid: p[4..8].try_into().ok()?,
        flags: p[10..12].try_into().ok()?,
        chaddr: p[28..34].try_into().ok()?,
        msg_type,
        requested,
        ciaddr: p[12..16].try_into().ok()?,
        _raw: p,
    })
}

impl Server {
    pub fn new() -> Self {
        Self::default()
    }

    fn ip(slot: usize) -> [u8; 4] {
        [AP_IP[0], AP_IP[1], AP_IP[2], POOL_START + slot as u8]
    }

    fn slot_for(&mut self, mac: [u8; 6]) -> usize {
        if let Some(i) = self.leases.iter().position(|l| *l == Some(mac)) {
            return i;
        }
        if let Some(i) = self.leases.iter().position(|l| l.is_none()) {
            self.leases[i] = Some(mac);
            return i;
        }
        // Pool full: recycle slot by MAC hash (old phones drop off anyway).
        let i = mac[5] as usize % POOL_SIZE;
        self.leases[i] = Some(mac);
        i
    }

    /// Handle one request; writes the reply into `out` and returns its length.
    /// Replies always go to the broadcast address (port 68).
    pub fn handle(&mut self, req: &[u8], out: &mut [u8]) -> Option<usize> {
        let p = parse(req)?;
        let (reply_type, yiaddr) = match p.msg_type {
            DISCOVER => (OFFER, Self::ip(self.slot_for(p.chaddr))),
            REQUEST => {
                let slot = self.slot_for(p.chaddr);
                let ours = Self::ip(slot);
                let wanted = p.requested.unwrap_or(p.ciaddr);
                if wanted == ours || wanted == [0; 4] { (ACK, ours) } else { (NAK, [0; 4]) }
            }
            _ => return None,
        };
        if out.len() < 300 {
            return None;
        }
        out[..300].fill(0);
        out[0] = 2; // BOOTREPLY
        out[1] = 1;
        out[2] = 6;
        out[4..8].copy_from_slice(&p.xid);
        out[10..12].copy_from_slice(&p.flags);
        out[16..20].copy_from_slice(&yiaddr);
        out[20..24].copy_from_slice(&AP_IP);
        out[28..34].copy_from_slice(&p.chaddr);
        out[236..240].copy_from_slice(&MAGIC);
        let mut i = 240;
        let mut opt = |code: u8, val: &[u8], i: &mut usize| {
            out[*i] = code;
            out[*i + 1] = val.len() as u8;
            out[*i + 2..*i + 2 + val.len()].copy_from_slice(val);
            *i += 2 + val.len();
        };
        opt(53, &[reply_type], &mut i);
        opt(54, &AP_IP, &mut i);
        if reply_type != NAK {
            opt(51, &LEASE_S.to_be_bytes(), &mut i);
            opt(1, &AP_NETMASK, &mut i);
            opt(3, &AP_IP, &mut i);
            opt(6, &AP_IP, &mut i);
            // RFC 8910 captive-portal URI, honoured by recent Android/iOS.
            opt(114, b"http://192.168.4.1/", &mut i);
        }
        out[i] = 255;
        Some((i + 1).max(300))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn req(msg: u8, mac: [u8; 6], requested: Option<[u8; 4]>) -> [u8; 300] {
        let mut p = [0u8; 300];
        p[0] = 1;
        p[1] = 1;
        p[2] = 6;
        p[4..8].copy_from_slice(&[1, 2, 3, 4]);
        p[28..34].copy_from_slice(&mac);
        p[236..240].copy_from_slice(&MAGIC);
        let mut i = 240;
        p[i..i + 3].copy_from_slice(&[53, 1, msg]);
        i += 3;
        if let Some(r) = requested {
            p[i..i + 6].copy_from_slice(&[50, 4, r[0], r[1], r[2], r[3]]);
            i += 6;
        }
        p[i] = 255;
        p
    }

    fn opt(p: &[u8], code: u8) -> Option<&[u8]> {
        let mut i = 240;
        while p[i] != 255 {
            let l = p[i + 1] as usize;
            if p[i] == code {
                return Some(&p[i + 2..i + 2 + l]);
            }
            i += 2 + l;
        }
        None
    }

    #[test]
    fn discover_request_ack() {
        let mut s = Server::new();
        let mut out = [0u8; 576];
        let mac = [0xaa, 0xbb, 0xcc, 0xdd, 0xee, 0x01];
        let n = s.handle(&req(DISCOVER, mac, None), &mut out).unwrap();
        assert!(n >= 300);
        assert_eq!(out[0], 2);
        assert_eq!(&out[16..20], &[192, 168, 4, 2]);
        assert_eq!(opt(&out, 53), Some(&[OFFER][..]));
        assert_eq!(opt(&out, 6), Some(&AP_IP[..]));
        s.handle(&req(REQUEST, mac, Some([192, 168, 4, 2])), &mut out).unwrap();
        assert_eq!(opt(&out, 53), Some(&[ACK][..]));
        // Second client gets the next address; first keeps its own.
        let mac2 = [0xaa, 0xbb, 0xcc, 0xdd, 0xee, 0x02];
        s.handle(&req(DISCOVER, mac2, None), &mut out).unwrap();
        assert_eq!(&out[16..20], &[192, 168, 4, 3]);
        s.handle(&req(DISCOVER, mac, None), &mut out).unwrap();
        assert_eq!(&out[16..20], &[192, 168, 4, 2]);
    }

    #[test]
    fn wrong_request_is_naked() {
        let mut s = Server::new();
        let mut out = [0u8; 576];
        s.handle(&req(REQUEST, [1; 6], Some([10, 0, 0, 5])), &mut out).unwrap();
        assert_eq!(opt(&out, 53), Some(&[NAK][..]));
    }

    #[test]
    fn garbage_ignored() {
        let mut s = Server::new();
        let mut out = [0u8; 576];
        assert!(s.handle(&[0u8; 100], &mut out).is_none());
        assert!(s.handle(&[1u8; 300], &mut out).is_none());
    }
}
