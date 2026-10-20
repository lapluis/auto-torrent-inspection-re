//! X Lossless Decoder log signature verification.
//!
//! XLD uses SHA-256 with a custom initial state, scrambles the versioned digest, and then
//! encodes it with a custom Base64 alphabet. This is an integrity checksum, not a public-key
//! signature.

use base64::{
    Engine,
    alphabet::Alphabet,
    engine::{GeneralPurpose, general_purpose::NO_PAD},
};
use sha2::{compress256, digest::generic_array::GenericArray};
use std::sync::LazyLock;

const HEADER: &str = "X Lossless Decoder version";
const BEGIN: &str = "-----BEGIN XLD SIGNATURE-----";
const END: &str = "-----END XLD SIGNATURE-----";
const MIN_SIGNED_VERSION: &str = "20121027";

static ENCODING: LazyLock<GeneralPurpose> = LazyLock::new(|| {
    let alphabet =
        Alphabet::new("0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz._")
            .expect("valid XLD Base64 alphabet");
    GeneralPurpose::new(&alphabet, NO_PAD)
});

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Verification {
    Valid,
    Invalid,
    Unsigned,
    UnsupportedVersion,
}

pub fn is_xld(text: &str) -> bool {
    text.trim_start_matches('\u{feff}').starts_with(HEADER)
        || text.contains(BEGIN)
        || text.contains("XLD extraction logfile")
}

pub fn verify(text: &str) -> Verification {
    if !text.contains(BEGIN) {
        return Verification::Unsigned;
    }
    let Some((body, stored)) = extract_signature(text) else {
        return Verification::Invalid;
    };
    if stored != signature_for(body) {
        return Verification::Invalid;
    }
    let version = text
        .trim_start_matches('\u{feff}')
        .lines()
        .next()
        .and_then(|line| line.strip_prefix(HEADER))
        .and_then(|rest| rest.split_whitespace().next());
    if version.is_none_or(|version| version <= MIN_SIGNED_VERSION) {
        Verification::UnsupportedVersion
    } else {
        Verification::Valid
    }
}

fn extract_signature(text: &str) -> Option<(&str, &str)> {
    let begin = text.find(BEGIN)?;
    // XLD hashes everything before the newline that introduces the signature block.
    let body_end = begin
        .checked_sub(1)
        .filter(|&index| text.as_bytes()[index] == b'\n')?;
    let signature_start = begin + BEGIN.len();
    let signature_tail = &text[signature_start..];
    let signature_end = signature_tail.find(END)?;
    let stored = signature_tail[..signature_end].trim();
    (!stored.is_empty()).then_some((&text[..body_end], stored))
}

fn signature_for(body: &str) -> String {
    let digest = custom_sha256(body.as_bytes());
    let mut payload = String::with_capacity(77);
    for word in digest {
        use std::fmt::Write;
        write!(payload, "{word:08x}").expect("writing to String cannot fail");
    }
    payload.push_str("\nVersion=0001");
    ENCODING.encode(scramble(payload.as_bytes()))
}

fn custom_sha256(data: &[u8]) -> [u32; 8] {
    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut padded = Vec::with_capacity((data.len() + 72) & !63);
    padded.extend_from_slice(data);
    padded.push(0x80);
    while padded.len() % 64 != 56 {
        padded.push(0);
    }
    padded.extend_from_slice(&bit_len.to_be_bytes());

    let mut state = [
        0x1D95_E3A4,
        0x0652_0EF5,
        0x3A9C_FB75,
        0x6104_BCAE,
        0x09CE_DA82,
        0xBA55_E60B,
        0xEAEC_16C6,
        0xEB19_AF15,
    ];
    for block in padded.as_chunks::<64>().0 {
        compress256(&mut state, &[GenericArray::clone_from_slice(block)]);
    }
    state
}

fn scramble(data: &[u8]) -> Vec<u8> {
    const MAGIC: [u32; 8] = [
        0x9903_6946,
        0xE99D_B8E7,
        0xE3AE_2FA7,
        0x0A33_9740,
        0xF06E_B6A9,
        0x92FF_9B65,
        0x028F_7873,
        0x9070_E316,
    ];
    let aligned = data.len() / 8 * 8;
    let mut input = data[..aligned].to_vec();
    if aligned != data.len() {
        input.extend_from_slice(&[0; 8]);
    }

    let mut x = 0x6479_B873u32;
    let mut y = 0x4885_3AFCu32;
    let mut output = Vec::with_capacity(data.len().next_multiple_of(8));
    for block in input.as_chunks::<8>().0 {
        x ^= u32::from_be_bytes([block[0], block[1], block[2], block[3]]);
        y ^= u32::from_be_bytes([block[4], block[5], block[6], block[7]]);
        for _ in 0..4 {
            for i in 0..2 {
                y ^= x;
                let a = MAGIC[4 * i].wrapping_add(y);
                let b = a.wrapping_sub(1).wrapping_add(a.rotate_left(1));
                x ^= b ^ b.rotate_left(4);
                let c = MAGIC[4 * i + 1].wrapping_add(x);
                let d = c.wrapping_add(1).wrapping_add(c.rotate_left(2));
                let e = MAGIC[4 * i + 2].wrapping_add(d ^ d.rotate_left(8));
                let f = e.rotate_left(1).wrapping_sub(e);
                y ^= (x | f) ^ f.rotate_left(16);
                let g = MAGIC[4 * i + 3].wrapping_add(y);
                x ^= g.wrapping_add(1).wrapping_add(g.rotate_left(2));
            }
        }
        output.extend_from_slice(&x.to_be_bytes());
        output.extend_from_slice(&y.to_be_bytes());
    }
    if aligned != data.len() {
        let tail = &data[aligned..];
        let last = output.len() - 8;
        for (target, source) in output[last..].iter_mut().zip(tail) {
            *target ^= source;
        }
        output.truncate(last + tail.len());
    }
    output
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn custom_sha256_matches_reference_vector() {
        let digest = custom_sha256(b"hello");
        assert_eq!(
            digest.map(|word| format!("{word:08x}")).concat(),
            "a89021968e621062b267c46c968865794dd5c131cfd0c6db16a5991fe710efde"
        );
    }

    #[test]
    fn rejects_a_modified_signature() {
        let body = "X Lossless Decoder version 20240310 (157.0)\n\nTest";
        let signature = signature_for(body);
        assert_eq!(
            signature,
            "P06l0LZ3S8B6ypyc.hpqZ1IHtJfYOH.kBKSQai5jg.4C7a2or0qx9Pf4HdmfGDDmqrTZ91YU1ekJnjA4vDONLyG6gM1pZTZbPtWjEHi"
        );
        let valid = format!("{body}\n{BEGIN}\n{signature}\n{END}\n");
        assert_eq!(verify(&valid), Verification::Valid);
        let mut bad_signature = signature.clone();
        bad_signature.replace_range(..1, "_");
        let modified = valid.replace(&signature, &bad_signature);
        assert_eq!(verify(&modified), Verification::Invalid);
        assert_eq!(verify(&valid.replace(END, "")), Verification::Invalid);
    }
}
