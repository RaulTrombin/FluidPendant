//! Catch-all DNS: answer every A query with the portal address so phones
//! detect the captive portal. Other types get an empty NOERROR answer.

pub const PORT: u16 = 53;

/// Build a response to `q` in `out`. Returns its length.
pub fn answer(q: &[u8], ip: [u8; 4], out: &mut [u8]) -> Option<usize> {
    if q.len() < 12 || q[2] & 0x80 != 0 {
        return None; // not a query
    }
    let qd = u16::from_be_bytes([q[4], q[5]]);
    if qd != 1 {
        return None;
    }
    // Walk the question name.
    let mut i = 12;
    loop {
        let l = *q.get(i)? as usize;
        if l == 0 {
            i += 1;
            break;
        }
        if l & 0xC0 != 0 {
            return None; // no compression in questions
        }
        i += 1 + l;
    }
    let qtype = u16::from_be_bytes([*q.get(i)?, *q.get(i + 1)?]);
    let qend = i + 4;
    if qend > q.len() || out.len() < qend + 16 {
        return None;
    }
    out[..qend].copy_from_slice(&q[..qend]);
    out[2] = 0x84 | (q[2] & 0x01); // QR, AA, keep RD
    out[3] = 0x80; // RA, NOERROR
    out[6..12].fill(0);
    if qtype != 1 {
        return Some(qend);
    }
    out[7] = 1; // ANCOUNT
    let a = [0xC0, 0x0C, 0, 1, 0, 1, 0, 0, 0, 60, 0, 4, ip[0], ip[1], ip[2], ip[3]];
    out[qend..qend + 16].copy_from_slice(&a);
    Some(qend + 16)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn query(name: &str, qtype: u16) -> heapless::Vec<u8, 128> {
        let mut v = heapless::Vec::new();
        v.extend_from_slice(&[0x12, 0x34, 0x01, 0x00, 0, 1, 0, 0, 0, 0, 0, 0]).unwrap();
        for part in name.split('.') {
            v.push(part.len() as u8).unwrap();
            v.extend_from_slice(part.as_bytes()).unwrap();
        }
        v.push(0).unwrap();
        v.extend_from_slice(&qtype.to_be_bytes()).unwrap();
        v.extend_from_slice(&[0, 1]).unwrap();
        v
    }

    #[test]
    fn answers_a_with_portal_ip() {
        let q = query("connectivitycheck.gstatic.com", 1);
        let mut out = [0u8; 256];
        let n = answer(&q, [192, 168, 4, 1], &mut out).unwrap();
        assert_eq!(&out[..2], &[0x12, 0x34]);
        assert_eq!(out[2] & 0x80, 0x80);
        assert_eq!(out[7], 1);
        assert_eq!(&out[n - 4..n], &[192, 168, 4, 1]);
    }

    #[test]
    fn aaaa_gets_empty_answer() {
        let q = query("captive.apple.com", 28);
        let mut out = [0u8; 256];
        let n = answer(&q, [192, 168, 4, 1], &mut out).unwrap();
        assert_eq!(n, q.len());
        assert_eq!(out[7], 0);
    }

    #[test]
    fn rejects_garbage() {
        let mut out = [0u8; 256];
        assert!(answer(&[0u8; 5], [1, 2, 3, 4], &mut out).is_none());
        assert!(answer(&[0, 0, 0x80, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 1], [1, 2, 3, 4], &mut out).is_none());
        let mut bad = [0u8; 40];
        bad[5] = 1;
        bad[12] = 50; // label runs past the end
        assert!(answer(&bad, [1, 2, 3, 4], &mut out).is_none());
    }
}
