use std::{
    fs::File,
    io::{self, Read},
    path::Path,
};

pub fn human_size(n: u64) -> String {
    let units = ["B", "KB", "MB", "GB", "TB", "PB"];
    if n == 0 {
        return "0.000B".into();
    }
    let i = ((n as f64).log(1024.0).floor() as usize).min(units.len() - 1);
    format!("{:.3}{}", n as f64 / 1024f64.powi(i as i32), units[i])
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02X}")).collect()
}

pub fn sha1(data: &[u8]) -> [u8; 20] {
    let mut msg = data.to_vec();
    let bit_len = (msg.len() as u64) * 8;
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_be_bytes());
    let (mut h0, mut h1, mut h2, mut h3, mut h4) = (
        0x67452301u32,
        0xEFCDAB89u32,
        0x98BADCFEu32,
        0x10325476u32,
        0xC3D2E1F0u32,
    );
    for chunk in msg.chunks_exact(64) {
        let mut w = [0u32; 80];
        for (i, x) in chunk.chunks_exact(4).enumerate() {
            w[i] = u32::from_be_bytes(x.try_into().unwrap());
        }
        for i in 16..80 {
            w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
        }
        let (mut a, mut b, mut c, mut d, mut e) = (h0, h1, h2, h3, h4);
        for (i, wi) in w.iter().enumerate() {
            let (f, k) = match i {
                0..=19 => ((b & c) | ((!b) & d), 0x5A827999),
                20..=39 => (b ^ c ^ d, 0x6ED9EBA1),
                40..=59 => ((b & c) | (b & d) | (c & d), 0x8F1BBCDC),
                _ => (b ^ c ^ d, 0xCA62C1D6),
            };
            let t = a
                .rotate_left(5)
                .wrapping_add(f)
                .wrapping_add(e)
                .wrapping_add(k)
                .wrapping_add(*wi);
            e = d;
            d = c;
            c = b.rotate_left(30);
            b = a;
            a = t;
        }
        h0 = h0.wrapping_add(a);
        h1 = h1.wrapping_add(b);
        h2 = h2.wrapping_add(c);
        h3 = h3.wrapping_add(d);
        h4 = h4.wrapping_add(e);
    }
    let mut out = [0; 20];
    for (i, n) in [h0, h1, h2, h3, h4].iter().enumerate() {
        out[i * 4..i * 4 + 4].copy_from_slice(&n.to_be_bytes());
    }
    out
}

pub fn crc32c_file(path: &Path) -> io::Result<u32> {
    let mut f = File::open(path)?;
    let mut crc = !0u32;
    let mut buf = [0u8; 65536];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        for &b in &buf[..n] {
            crc ^= b as u32;
            for _ in 0..8 {
                crc = (crc >> 1) ^ (0x82F63B78u32 & (0u32.wrapping_sub(crc & 1)));
            }
        }
    }
    Ok(!crc)
}

pub fn url_encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
            out.push(b as char)
        } else {
            out.push_str(&format!("%{b:02X}"))
        }
    }
    out
}

#[cfg(windows)]
pub fn decode_legacy(bytes: &[u8], codepage: u32) -> String {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn MultiByteToWideChar(
            cp: u32,
            flags: u32,
            src: *const u8,
            src_len: i32,
            dst: *mut u16,
            dst_len: i32,
        ) -> i32;
    }
    unsafe {
        let n = MultiByteToWideChar(
            codepage,
            0,
            bytes.as_ptr(),
            bytes.len() as i32,
            std::ptr::null_mut(),
            0,
        );
        if n <= 0 {
            return String::from_utf8_lossy(bytes).into_owned();
        }
        let mut v = vec![0u16; n as usize];
        MultiByteToWideChar(
            codepage,
            0,
            bytes.as_ptr(),
            bytes.len() as i32,
            v.as_mut_ptr(),
            n,
        );
        String::from_utf16_lossy(&v)
    }
}
#[cfg(not(windows))]
pub fn decode_legacy(bytes: &[u8], _codepage: u32) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

pub fn decode_text(bytes: &[u8], declared: Option<&str>) -> String {
    if bytes.starts_with(&[0xEF, 0xBB, 0xBF]) {
        return String::from_utf8_lossy(&bytes[3..]).into_owned();
    }
    if bytes.starts_with(&[0xFF, 0xFE]) {
        return String::from_utf16_lossy(
            &bytes[2..]
                .chunks_exact(2)
                .map(|x| u16::from_le_bytes([x[0], x[1]]))
                .collect::<Vec<_>>(),
        );
    }
    if bytes.starts_with(&[0xFE, 0xFF]) {
        return String::from_utf16_lossy(
            &bytes[2..]
                .chunks_exact(2)
                .map(|x| u16::from_be_bytes([x[0], x[1]]))
                .collect::<Vec<_>>(),
        );
    }
    if let Ok(s) = std::str::from_utf8(bytes) {
        return s.to_owned();
    }
    let cp = match declared.unwrap_or("").to_ascii_lowercase().as_str() {
        "big5" => 950,
        "shift-jis" | "shift_jis" | "sjis" => 932,
        _ => 936,
    };
    decode_legacy(bytes, cp)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn sha1_vector() {
        assert_eq!(
            hex(&sha1(b"abc")),
            "A9993E364706816ABA3E25717850C26C9CD0D89D"
        );
    }
    #[test]
    fn crc32c_vector() {
        let mut crc = !0u32;
        for b in b"123456789" {
            crc ^= *b as u32;
            for _ in 0..8 {
                crc = (crc >> 1) ^ (0x82F63B78 & 0u32.wrapping_sub(crc & 1));
            }
        }
        assert_eq!(!crc, 0xE3069283);
    }
}
