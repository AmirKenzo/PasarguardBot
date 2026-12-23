use aes::Aes256;
use aes::cipher::{BlockEncrypt, KeyInit, generic_array::GenericArray};
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use hmac::{Hmac, Mac};
use rand::RngCore;
use sha2::Sha256;

const ITERATIONS: u32 = 100_000;

#[derive(Debug, thiserror::Error)]
pub enum CryptoError {
    #[error("invalid base64 data")]
    Base64,
    #[error("decrypted data is not valid UTF-8")]
    Utf8,
}

pub fn generate_key(password: &str, salt: &[u8]) -> [u8; 32] {
    let mac = <Hmac<Sha256> as Mac>::new_from_slice(password.as_bytes()).expect("HMAC accepts any key");
    let mut block = mac.clone();
    block.update(salt);
    block.update(&1u32.to_be_bytes());
    let mut u = block.finalize().into_bytes();
    let mut out = [0u8; 32];
    out.copy_from_slice(&u);
    for _ in 1..ITERATIONS {
        let mut next = mac.clone();
        next.update(&u);
        u = next.finalize().into_bytes();
        for (acc, byte) in out.iter_mut().zip(u.iter()) {
            *acc ^= byte;
        }
    }
    out
}

fn cfb_apply(key: &[u8; 32], iv: &[u8], data: &mut [u8], decrypt: bool) {
    let cipher = Aes256::new(GenericArray::from_slice(key));
    let mut register = [0u8; 16];
    register.copy_from_slice(iv);
    for chunk in data.chunks_mut(16) {
        let mut keystream = GenericArray::clone_from_slice(&register);
        cipher.encrypt_block(&mut keystream);
        let mut next = [0u8; 16];
        for (index, byte) in chunk.iter_mut().enumerate() {
            let input = *byte;
            *byte ^= keystream[index];
            next[index] = if decrypt { input } else { *byte };
        }
        if chunk.len() == 16 {
            register = next;
        }
    }
}

pub fn encrypt_data(data: &str, crypto_key: &str) -> String {
    let mut salt = [0u8; 16];
    let mut iv = [0u8; 16];
    rand::rng().fill_bytes(&mut salt);
    rand::rng().fill_bytes(&mut iv);
    encrypt_with(data, crypto_key, &salt, &iv)
}

pub fn encrypt_with(data: &str, crypto_key: &str, salt: &[u8; 16], iv: &[u8; 16]) -> String {
    let key = generate_key(crypto_key, salt);
    let mut body = data.as_bytes().to_vec();
    cfb_apply(&key, iv, &mut body, false);
    let mut out = Vec::with_capacity(32 + body.len());
    out.extend_from_slice(salt);
    out.extend_from_slice(iv);
    out.extend_from_slice(&body);
    STANDARD.encode(out)
}

fn lenient_b64decode(text: &str) -> Result<Vec<u8>, CryptoError> {
    let cleaned: String = text
        .chars()
        .filter(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '+' | '/' | '='))
        .collect();
    STANDARD.decode(cleaned).map_err(|_| CryptoError::Base64)
}

pub fn decrypt_data(encrypted: &str, crypto_key: &str) -> Result<String, CryptoError> {
    let bytes = lenient_b64decode(encrypted)?;
    let salt = &bytes[..bytes.len().min(16)];
    let iv = bytes.get(16..32).unwrap_or(&[]);
    let mut body = bytes.get(32..).unwrap_or(&[]).to_vec();
    if iv.len() != 16 {
        return Err(CryptoError::Base64);
    }
    let key = generate_key(crypto_key, salt);
    cfb_apply(&key, iv, &mut body, true);
    String::from_utf8(body).map_err(|_| CryptoError::Utf8)
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: &str = "dummy-crypto-key";
    const TEXT: &str =
        "p@ss-\u{e9}\u{fc} \u{631}\u{645}\u{632} \u{639}\u{628}\u{648}\u{631} \u{67e}\u{646}\u{644}";
    const PYTHON: &str =
        "AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh9wRSNPzNzxVzaawQaymGRhIg62K+qROPqnerd1UtUraw==";

    #[test]
    fn reads_and_writes_what_python_does() {
        let bytes: [u8; 32] = std::array::from_fn(|index| index as u8);
        let (salt, iv) = (bytes[..16].try_into().unwrap(), bytes[16..].try_into().unwrap());
        assert_eq!(encrypt_with(TEXT, KEY, salt, iv), PYTHON);
        assert_eq!(decrypt_data(PYTHON, KEY).unwrap(), TEXT);
    }

    #[test]
    fn round_trips_any_length() {
        for text in ["", "a", "sixteen bytes ok", "a little over sixteen bytes"] {
            assert_eq!(decrypt_data(&encrypt_data(text, KEY), KEY).unwrap(), text);
        }
        assert!(decrypt_data("AAEC", KEY).is_err());
    }
}
