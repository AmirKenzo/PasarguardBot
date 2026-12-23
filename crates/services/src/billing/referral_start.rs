use hmac::digest::InvalidLength;
use hmac::{Hmac, Mac};
use sha2::Sha256;
use subtle::ConstantTimeEq;

const SIGNATURE_LENGTH: usize = 12;
const PREFIX: &str = "ref_";

fn compute_signature(bot_token: &str, payload: &str) -> Result<String, InvalidLength> {
    let mut mac = Hmac::<Sha256>::new_from_slice(bot_token.as_bytes())?;
    mac.update(payload.as_bytes());
    let digest = hex::encode(mac.finalize().into_bytes());
    Ok(digest[..SIGNATURE_LENGTH].to_string())
}

pub fn build_referral_start_param(bot_token: &str, user_id: i64) -> Result<String, InvalidLength> {
    let payload = user_id.to_string();
    let signature = compute_signature(bot_token, &payload)?;
    Ok(format!("{PREFIX}{payload}-{signature}"))
}

pub fn parse_referral_start_param(bot_token: &str, param: &str) -> Option<i64> {
    let normalized = param.trim();
    let raw_payload = normalized.strip_prefix(PREFIX)?;
    let (user_part, signature) = raw_payload.split_once('-')?;
    if user_part.is_empty() || !user_part.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let expected = compute_signature(bot_token, user_part).ok()?;
    let given = signature.to_ascii_lowercase();
    if expected.as_bytes().ct_eq(given.as_bytes()).unwrap_u8() != 1 {
        return None;
    }
    user_part.parse().ok()
}
