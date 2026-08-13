//! Exact Audio Copy log checksum verification.
//!
//! EAC uses Rijndael with a 256-bit key and a 256-bit block, not AES (whose block is fixed at
//! 128 bits). Its checksum feeds UTF-16LE text with newlines removed through a zero-padded chain.
use regex::Regex;
use std::sync::LazyLock;

const BLOCK_SIZE: usize = 32;
const ROUNDS: usize = 14;
const KEY: [u8; 32] = [
    0x93, 0x78, 0x71, 0x6c, 0xf1, 0x3e, 0x42, 0x65, 0xae, 0x55, 0x33, 0x8e, 0x94, 0x0b, 0x37, 0x61,
    0x84, 0xda, 0x38, 0x9e, 0x50, 0x64, 0x77, 0x26, 0xb3, 0x5f, 0x6f, 0x34, 0x1e, 0xe3, 0xef, 0xd9,
];

static SIGNATURE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"====[^\r\n]* ([0-9A-F]{64}) ====").expect("valid EAC signature regex")
});

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Verification {
    pub stored: Option<String>,
    pub calculated: String,
}

pub fn is_eac(text: &str) -> bool {
    text.trim_start_matches('\u{feff}')
        .starts_with("Exact Audio Copy")
        || SIGNATURE.is_match(text)
}

impl Verification {
    pub fn is_valid(&self) -> bool {
        self.stored
            .as_ref()
            .is_none_or(|stored| stored.eq_ignore_ascii_case(&self.calculated))
    }
}

/// Verify each EAC entry. A log may contain several entries separated by sixty hyphens.
pub fn verify(text: &str) -> Vec<Verification> {
    text.split(&"-".repeat(60))
        .map(|entry| {
            let last = SIGNATURE.captures_iter(entry).last();
            let stored = last.as_ref().map(|captures| captures[1].to_owned());
            let unsigned = last.as_ref().map_or_else(
                || entry.to_owned(),
                |captures| entry.replace(&captures[0], ""),
            );
            Verification {
                stored,
                calculated: checksum(&unsigned),
            }
        })
        .collect()
}

fn checksum(text: &str) -> String {
    let normalized = text.replace(['\r', '\n'], "");
    let mut bytes = Vec::with_capacity(normalized.len() * 2);
    for code_unit in normalized.encode_utf16() {
        bytes.extend_from_slice(&code_unit.to_le_bytes());
    }
    let cipher = Rijndael256::new(KEY);
    let mut signature = [0u8; BLOCK_SIZE];
    for chunk in bytes.chunks(BLOCK_SIZE) {
        let mut block = [0u8; BLOCK_SIZE];
        block[..chunk.len()].copy_from_slice(chunk);
        for (byte, previous) in block.iter_mut().zip(signature) {
            *byte ^= previous;
        }
        signature = cipher.encrypt(block);
    }
    signature.iter().map(|byte| format!("{byte:02X}")).collect()
}

struct Rijndael256 {
    round_keys: [[u8; BLOCK_SIZE]; ROUNDS + 1],
}

impl Rijndael256 {
    fn new(key: [u8; 32]) -> Self {
        let mut words = [[0u8; 4]; (ROUNDS + 1) * 8];
        for (word, chunk) in words.iter_mut().take(8).zip(key.chunks_exact(4)) {
            word.copy_from_slice(chunk);
        }
        let mut rcon = 1u8;
        for index in 8..words.len() {
            let mut temp = words[index - 1];
            if index % 8 == 0 {
                temp.rotate_left(1);
                temp.iter_mut().for_each(|byte| *byte = sbox(*byte));
                temp[0] ^= rcon;
                rcon = xtime(rcon);
            } else if index % 8 == 4 {
                temp.iter_mut().for_each(|byte| *byte = sbox(*byte));
            }
            for byte in 0..4 {
                words[index][byte] = words[index - 8][byte] ^ temp[byte];
            }
        }
        let mut round_keys = [[0u8; BLOCK_SIZE]; ROUNDS + 1];
        for (round, key) in round_keys.iter_mut().enumerate() {
            for column in 0..8 {
                key[column * 4..column * 4 + 4].copy_from_slice(&words[round * 8 + column]);
            }
        }
        Self { round_keys }
    }

    fn encrypt(&self, mut state: [u8; BLOCK_SIZE]) -> [u8; BLOCK_SIZE] {
        add_round_key(&mut state, &self.round_keys[0]);
        for round in 1..ROUNDS {
            sub_bytes(&mut state);
            shift_rows(&mut state);
            mix_columns(&mut state);
            add_round_key(&mut state, &self.round_keys[round]);
        }
        sub_bytes(&mut state);
        shift_rows(&mut state);
        add_round_key(&mut state, &self.round_keys[ROUNDS]);
        state
    }
}

fn add_round_key(state: &mut [u8; BLOCK_SIZE], key: &[u8; BLOCK_SIZE]) {
    for (byte, key_byte) in state.iter_mut().zip(key) {
        *byte ^= key_byte;
    }
}

fn sub_bytes(state: &mut [u8; BLOCK_SIZE]) {
    state.iter_mut().for_each(|byte| *byte = sbox(*byte));
}

fn shift_rows(state: &mut [u8; BLOCK_SIZE]) {
    let original = *state;
    for row in 0..4 {
        let shift = [0, 1, 3, 4][row];
        for column in 0..8 {
            state[column * 4 + row] = original[((column + shift) % 8) * 4 + row];
        }
    }
}

fn mix_columns(state: &mut [u8; BLOCK_SIZE]) {
    for column in state.chunks_exact_mut(4) {
        let [a, b, c, d] = [column[0], column[1], column[2], column[3]];
        column[0] = gmul(a, 2) ^ gmul(b, 3) ^ c ^ d;
        column[1] = a ^ gmul(b, 2) ^ gmul(c, 3) ^ d;
        column[2] = a ^ b ^ gmul(c, 2) ^ gmul(d, 3);
        column[3] = gmul(a, 3) ^ b ^ c ^ gmul(d, 2);
    }
}

fn xtime(value: u8) -> u8 {
    (value << 1) ^ (0x1b & 0u8.wrapping_sub(value >> 7))
}

fn gmul(mut a: u8, mut b: u8) -> u8 {
    let mut result = 0;
    while b != 0 {
        if b & 1 != 0 {
            result ^= a;
        }
        a = xtime(a);
        b >>= 1;
    }
    result
}

fn sbox(value: u8) -> u8 {
    let inverse = if value == 0 { 0 } else { gf_pow(value, 254) };
    inverse
        ^ inverse.rotate_left(1)
        ^ inverse.rotate_left(2)
        ^ inverse.rotate_left(3)
        ^ inverse.rotate_left(4)
        ^ 0x63
}

fn gf_pow(mut base: u8, mut exponent: u8) -> u8 {
    let mut result = 1;
    while exponent != 0 {
        if exponent & 1 != 0 {
            result = gmul(result, base);
        }
        base = gmul(base, base);
        exponent >>= 1;
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_original_checker_vector() {
        assert_eq!(
            checksum("abc"),
            "413ADCD4052F94F4EDF173E77BF4C675FA9ED0EC68529CDA6C0B31D0E98577C8"
        );
    }

    #[test]
    fn verifies_and_removes_signature_line() {
        let text = "Exact Audio Copy V1.0 beta 3 from 29. August 2011\r\n\r\nTest\r\n\r\n==== Log checksum 0000000000000000000000000000000000000000000000000000000000000000 ====";
        let result = verify(text);
        assert_eq!(result.len(), 1);
        assert_eq!(
            result[0].calculated,
            "5C791F4EACFECFA8450AD870A9D75B0A37EDE980A448621022CBAECC4C139E39"
        );
        assert!(!result[0].is_valid());
    }
}
