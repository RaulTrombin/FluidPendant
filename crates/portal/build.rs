//! Gzip the portal page into OUT_DIR so it ships compressed in flash.
fn main() {
    let html = std::fs::read("web/index.html").expect("web/index.html");
    let deflated = miniz_oxide::deflate::compress_to_vec(&html, 10);
    // Minimal gzip wrapper (RFC 1952): header, raw deflate, CRC32, ISIZE.
    let mut gz = vec![0x1f, 0x8b, 8, 0, 0, 0, 0, 0, 2, 255];
    gz.extend_from_slice(&deflated);
    gz.extend_from_slice(&crc32(&html).to_le_bytes());
    gz.extend_from_slice(&(html.len() as u32).to_le_bytes());
    assert!(gz.len() <= 20 * 1024, "portal page must be <= 20 KB gzipped, is {}", gz.len());
    let out = std::path::PathBuf::from(std::env::var("OUT_DIR").unwrap()).join("index.html.gz");
    std::fs::write(out, gz).unwrap();
    println!("cargo:rerun-if-changed=web/index.html");
}

fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &b in data {
        crc ^= b as u32;
        for _ in 0..8 {
            crc = if crc & 1 != 0 { (crc >> 1) ^ 0xEDB8_8320 } else { crc >> 1 };
        }
    }
    !crc
}
