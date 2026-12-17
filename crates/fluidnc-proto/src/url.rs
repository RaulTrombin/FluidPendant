//! Minimal percent-encoding for `GET /command?plain=` and `/upload?path=`.

/// Percent-encode `s` (RFC 3986 unreserved characters pass through).
pub fn encode<const N: usize>(s: &str, out: &mut heapless::String<N>) -> Result<(), ()> {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    for &b in s.as_bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~' | b'/') {
            out.push(b as char).map_err(|_| ())?;
        } else {
            out.push('%').map_err(|_| ())?;
            out.push(HEX[(b >> 4) as usize] as char).map_err(|_| ())?;
            out.push(HEX[(b & 15) as usize] as char).map_err(|_| ())?;
        }
    }
    Ok(())
}

/// Decode `application/x-www-form-urlencoded` (`+` = space) into `out`.
pub fn decode_form<const N: usize>(s: &str, out: &mut heapless::String<N>) -> Result<(), ()> {
    let b = s.as_bytes();
    let mut bytes: heapless::Vec<u8, N> = heapless::Vec::new();
    let mut i = 0;
    while i < b.len() {
        let c = match b[i] {
            b'+' => b' ',
            b'%' if i + 2 < b.len() => {
                let h = core::str::from_utf8(&b[i + 1..i + 3]).map_err(|_| ())?;
                i += 2;
                u8::from_str_radix(h, 16).map_err(|_| ())?
            }
            b'%' => return Err(()),
            c => c,
        };
        bytes.push(c).map_err(|_| ())?;
        i += 1;
    }
    out.push_str(core::str::from_utf8(&bytes).map_err(|_| ())?).map_err(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn roundtrip() {
        let mut s: heapless::String<64> = heapless::String::new();
        encode("$SD/Run=/a b&c.nc", &mut s).unwrap();
        assert_eq!(s.as_str(), "%24SD/Run%3D/a%20b%26c.nc");
        let mut d: heapless::String<64> = heapless::String::new();
        decode_form("My+Wifi%21%3D", &mut d).unwrap();
        assert_eq!(d.as_str(), "My Wifi!=");
        let mut e: heapless::String<8> = heapless::String::new();
        assert!(decode_form("%4", &mut e).is_err());
        assert!(decode_form("%zz", &mut e).is_err());
    }
}
