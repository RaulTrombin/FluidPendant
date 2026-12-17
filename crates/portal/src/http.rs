//! HTTP/1.1 request parsing and the portal's routes.

/// What the portal should do with a request.
#[derive(Debug, PartialEq, Eq)]
pub enum Route<'a> {
    /// The setup page (gzip).
    Index,
    /// JSON list of scanned networks.
    Scan,
    /// JSON provisioning state.
    Status,
    /// Form submission (body is `application/x-www-form-urlencoded`).
    Connect(&'a str),
    /// OS connectivity probes and any unknown URL: redirect to `/`.
    Redirect,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Parse<'a> {
    /// Need more bytes.
    Incomplete,
    Bad,
    Done {
        route: Route<'a>,
        consumed: usize,
    },
}

/// Captive-portal probe paths of common OSes (all redirect to the portal).
pub const PROBES: &[&str] = &[
    "/generate_204",
    "/gen_204",
    "/hotspot-detect.html",
    "/library/test/success.html",
    "/connecttest.txt",
    "/ncsi.txt",
    "/redirect",
    "/canonical.html",
    "/success.txt",
];

/// Parse one request from `buf` (which may hold a partial request).
pub fn parse(buf: &[u8]) -> Parse<'_> {
    let Some(hend) = find(buf, b"\r\n\r\n") else {
        return if buf.len() > 2048 { Parse::Bad } else { Parse::Incomplete };
    };
    let Ok(head) = core::str::from_utf8(&buf[..hend]) else { return Parse::Bad };
    let mut lines = head.split("\r\n");
    let mut req = lines.next().unwrap_or("").split(' ');
    let (Some(method), Some(target)) = (req.next(), req.next()) else { return Parse::Bad };
    let mut content_len = 0usize;
    for l in lines {
        if let Some((k, v)) = l.split_once(':')
            && k.trim().eq_ignore_ascii_case("content-length")
        {
            content_len = match v.trim().parse() {
                Ok(n) if n <= 2048 => n,
                _ => return Parse::Bad,
            };
        }
    }
    let body_start = hend + 4;
    if buf.len() < body_start + content_len {
        return Parse::Incomplete;
    }
    let path = target.split('?').next().unwrap_or("/");
    let route = match (method, path) {
        ("GET", "/") | ("GET", "/index.html") => Route::Index,
        ("GET", "/scan") => Route::Scan,
        ("GET", "/status") => Route::Status,
        ("POST", "/connect") => match core::str::from_utf8(&buf[body_start..body_start + content_len]) {
            Ok(b) => Route::Connect(b),
            Err(_) => return Parse::Bad,
        },
        _ => Route::Redirect,
    };
    Parse::Done { route, consumed: body_start + content_len }
}

fn find(h: &[u8], n: &[u8]) -> Option<usize> {
    h.windows(n.len()).position(|w| w == n)
}

/// Response header for a body of `len` bytes.
pub fn header(out: &mut heapless::String<256>, status: &str, ctype: &str, len: usize, gzip: bool) {
    use core::fmt::Write;
    let _ = write!(
        out,
        "HTTP/1.1 {status}\r\nContent-Type: {ctype}\r\nContent-Length: {len}\r\n{}Cache-Control: no-store\r\nConnection: close\r\n\r\n",
        if gzip { "Content-Encoding: gzip\r\n" } else { "" }
    );
}

pub const REDIRECT: &str = "HTTP/1.1 302 Found\r\nLocation: http://192.168.4.1/\r\nContent-Length: 0\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n";

/// Escape a string for a JSON string literal.
pub fn json_str<const N: usize>(out: &mut heapless::String<N>, s: &str) -> Result<(), ()> {
    out.push('"').map_err(|_| ())?;
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\"").map_err(|_| ())?,
            '\\' => out.push_str("\\\\").map_err(|_| ())?,
            c if (c as u32) < 0x20 => {
                use core::fmt::Write;
                write!(out, "\\u{:04x}", c as u32).map_err(|_| ())?
            }
            c => out.push(c).map_err(|_| ())?,
        }
    }
    out.push('"').map_err(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn routes() {
        fn r(s: &str) -> Route<'_> {
            match parse(s.as_bytes()) {
                Parse::Done { route, .. } => route,
                other => panic!("{other:?}"),
            }
        }
        assert_eq!(r("GET / HTTP/1.1\r\nHost: x\r\n\r\n"), Route::Index);
        assert_eq!(r("GET /scan HTTP/1.1\r\n\r\n"), Route::Scan);
        assert_eq!(r("GET /status?x=1 HTTP/1.1\r\n\r\n"), Route::Status);
        for p in PROBES {
            let req = heapless::String::<128>::try_from(*p).unwrap();
            let mut s: heapless::String<160> = heapless::String::new();
            let _ = core::fmt::Write::write_fmt(&mut s, format_args!("GET {} HTTP/1.1\r\n\r\n", req));
            assert_eq!(r(&s), Route::Redirect);
        }
        let body = "ssid=a&pw=b";
        let req = "POST /connect HTTP/1.1\r\nContent-Type: application/x-www-form-urlencoded\r\nContent-Length: 11\r\n\r\nssid=a&pw=b";
        assert_eq!(parse(req.as_bytes()), Parse::Done { route: Route::Connect(body), consumed: req.len() });
    }

    #[test]
    fn incomplete_and_bad() {
        assert_eq!(parse(b"GET / HTTP/1.1\r\nHost"), Parse::Incomplete);
        assert_eq!(parse(b"POST /connect HTTP/1.1\r\nContent-Length: 20\r\n\r\nssid=a"), Parse::Incomplete);
        assert_eq!(parse(b"POST /connect HTTP/1.1\r\nContent-Length: 99999\r\n\r\n"), Parse::Bad);
        assert_eq!(parse(b"\r\n\r\n"), Parse::Bad);
        assert_eq!(parse(&[b'x'; 3000]), Parse::Bad);
    }

    #[test]
    fn json_escaping() {
        let mut s: heapless::String<32> = heapless::String::new();
        json_str(&mut s, "a\"b\\c\n").unwrap();
        assert_eq!(s.as_str(), r#""a\"b\\c\u000a""#);
    }
}
