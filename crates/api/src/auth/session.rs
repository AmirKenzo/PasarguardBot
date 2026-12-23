use pgb_core::i18n::fa;
use std::sync::OnceLock;

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use hmac::{Hmac, Mac};
use rand::RngCore;
use sha2::{Digest, Sha256};

use super::{compare_digest_str, now};

pub const SESSION_TOKEN_TTL_MINUTES: i64 = 60 * 24 * 14;
const SESSION_RENEW_AFTER_SECONDS: f64 = 3600.0;
pub const API_KEY_PREFIX: &str = "ak_";

fn signing_key() -> anyhow::Result<&'static [u8; 32]> {
    static KEY: OnceLock<[u8; 32]> = OnceLock::new();
    if let Some(key) = KEY.get() {
        return Ok(key);
    }
    let crypto_key = pgb_domain::repo::secrets::get_crypto_key()?;
    let digest: [u8; 32] = Sha256::digest(crypto_key.as_bytes()).into();
    Ok(KEY.get_or_init(|| digest))
}

fn sign(body: &str) -> anyhow::Result<String> {
    let mut mac = <Hmac<Sha256> as Mac>::new_from_slice(signing_key()?).expect("HMAC accepts any key length");
    mac.update(body.as_bytes());
    Ok(hex::encode(mac.finalize().into_bytes()))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SessionPayload {
    pub uid: i64,
    pub exp: i64,
    pub ver: i64,
}

pub fn create_session_token(user_id: i64, session_version: i64) -> anyhow::Result<String> {
    create_session_token_for(user_id, SESSION_TOKEN_TTL_MINUTES, session_version)
}

pub fn create_session_token_for(user_id: i64, minutes: i64, session_version: i64) -> anyhow::Result<String> {
    let exp = now() as i64 + minutes * 60;
    let body = format!("{user_id}.{exp}.{session_version}");
    let sig = sign(&body)?;
    Ok(format!("{body}.{sig}"))
}

fn is_digits(text: &str) -> bool {
    !text.is_empty() && text.chars().all(char::is_numeric)
}

fn parse_hmac(token: &str) -> anyhow::Result<Option<Result<SessionPayload, &'static str>>> {
    let parts: Vec<&str> = token.split('.').collect();
    let [uid_s, exp_s, ver_s, sig] = parts.as_slice() else {
        return Ok(None);
    };
    if !(is_digits(uid_s) && is_digits(exp_s) && is_digits(ver_s) && sig.chars().count() == 64) {
        return Ok(None);
    }
    let expected = sign(&format!("{uid_s}.{exp_s}.{ver_s}"))?;
    if !compare_digest_str(&expected, sig)? {
        return Ok(Some(Err(fa("errors.token_invalid"))));
    }
    let (Ok(uid), Ok(exp), Ok(ver)) = (uid_s.parse::<i64>(), exp_s.parse::<i64>(), ver_s.parse::<i64>())
    else {
        anyhow::bail!("invalid literal for int() in session token");
    };
    if uid == 0 {
        return Ok(Some(Err(fa("errors.token_invalid"))));
    }
    if exp < now() as i64 {
        return Ok(Some(Err(fa("errors.session_expired"))));
    }
    Ok(Some(Ok(SessionPayload { uid, exp, ver })))
}

pub fn parse_session_token(token: &str) -> anyhow::Result<Result<SessionPayload, &'static str>> {
    let token = token.trim();
    if token.is_empty() {
        return Ok(Err(fa("errors.token_invalid")));
    }
    Ok(parse_hmac(token)?.unwrap_or(Err(fa("errors.token_invalid"))))
}

pub fn maybe_renew_session_token(token: &str) -> Option<String> {
    let Ok(Some(Ok(payload))) = parse_hmac(token) else {
        return None;
    };
    let issued_at = payload.exp - SESSION_TOKEN_TTL_MINUTES * 60;
    if now() - (issued_at as f64) < SESSION_RENEW_AFTER_SECONDS {
        return None;
    }
    create_session_token(payload.uid, payload.ver).ok()
}

pub fn generate_api_key() -> String {
    let mut bytes = [0u8; 32];
    rand::rng().fill_bytes(&mut bytes);
    format!("{API_KEY_PREFIX}{}", URL_SAFE_NO_PAD.encode(bytes))
}

pub fn hash_api_key(raw_key: &str) -> String {
    hex::encode(Sha256::digest(raw_key.trim().as_bytes()))
}
