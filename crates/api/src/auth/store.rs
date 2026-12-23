use std::collections::HashMap;

use parking_lot::Mutex;

use super::now;

const PRUNE_INTERVAL_SEC: f64 = 60.0;
const REVOKED_TOKEN_TTL_SEC: f64 = 86400.0;
const API_KEY_LOGIN_WINDOW_SEC: f64 = 300.0;
const API_KEY_LOGIN_MAX_ATTEMPTS: usize = 10;
pub const OTP_START_WINDOW_SEC: f64 = 900.0;
pub const OTP_MAX_STARTS_PER_PHONE: usize = 3;
pub const OTP_MAX_STARTS_PER_IP: usize = 10;
pub const OTP_FAILURE_WINDOW_SEC: f64 = 3600.0;
pub const OTP_MAX_FAILURES_PER_PHONE: usize = 10;

#[derive(Debug, Clone)]
pub struct OtpSession {
    pub code: String,
    pub user_id: i64,
    pub exp: i64,
    pub attempts: i64,
}

#[derive(Default)]
struct State {
    otp_sessions: HashMap<String, OtpSession>,
    revoked_tokens: HashMap<String, f64>,
    api_key_login_failures: HashMap<String, Vec<f64>>,
    otp_start_history: HashMap<String, Vec<f64>>,
    otp_failure_history: HashMap<String, Vec<f64>>,
    last_prune: f64,
}

#[derive(Default)]
pub struct AuthStore {
    state: Mutex<State>,
}

pub fn otp_key(phone: &str) -> String {
    format!("otp:{phone}")
}

fn recent<'a>(
    history: &'a mut HashMap<String, Vec<f64>>,
    key: &str,
    window: f64,
    now: f64,
) -> &'a mut Vec<f64> {
    let stamps = history.entry(key.to_string()).or_default();
    stamps.retain(|stamp| now - stamp < window);
    stamps
}

fn prune_history(history: &mut HashMap<String, Vec<f64>>, window: f64, now: f64) {
    history.retain(|_, stamps| {
        stamps
            .iter()
            .copied()
            .reduce(f64::max)
            .is_some_and(|newest| now - newest <= window)
    });
}

impl State {
    fn prune(&mut self, now: f64) {
        if now - self.last_prune < PRUNE_INTERVAL_SEC {
            return;
        }
        self.last_prune = now;
        self.otp_sessions.retain(|_, session| session.exp as f64 > now);
        self.revoked_tokens.retain(|_, until| *until > now);
        prune_history(&mut self.api_key_login_failures, API_KEY_LOGIN_WINDOW_SEC, now);
        prune_history(&mut self.otp_start_history, OTP_START_WINDOW_SEC, now);
        prune_history(&mut self.otp_failure_history, OTP_FAILURE_WINDOW_SEC, now);
    }

    fn is_otp_locked(&mut self, phone_key: &str, now: f64) -> bool {
        recent(
            &mut self.otp_failure_history,
            phone_key,
            OTP_FAILURE_WINDOW_SEC,
            now,
        )
        .len()
            >= OTP_MAX_FAILURES_PER_PHONE
    }
}

impl AuthStore {
    pub fn prune(&self) {
        self.state.lock().prune(now());
    }

    pub fn is_revoked(&self, token: &str) -> bool {
        self.state.lock().revoked_tokens.contains_key(token)
    }

    pub fn revoke_session_token(&self, token: &str) {
        let now = now();
        let mut state = self.state.lock();
        state.prune(now);
        state
            .revoked_tokens
            .insert(token.to_string(), now + REVOKED_TOKEN_TTL_SEC);
    }

    pub fn is_otp_locked(&self, phone_key: &str) -> bool {
        self.state.lock().is_otp_locked(phone_key, now())
    }

    pub fn try_register_otp_start(&self, phone_key: &str, ip_key: &str) -> bool {
        let now = now();
        let mut state = self.state.lock();
        if state.is_otp_locked(phone_key, now) {
            return false;
        }
        let phone_count = recent(&mut state.otp_start_history, phone_key, OTP_START_WINDOW_SEC, now).len();
        let ip_count = recent(&mut state.otp_start_history, ip_key, OTP_START_WINDOW_SEC, now).len();
        if phone_count >= OTP_MAX_STARTS_PER_PHONE || ip_count >= OTP_MAX_STARTS_PER_IP {
            return false;
        }
        recent(&mut state.otp_start_history, phone_key, OTP_START_WINDOW_SEC, now).push(now);
        recent(&mut state.otp_start_history, ip_key, OTP_START_WINDOW_SEC, now).push(now);
        true
    }

    pub fn record_otp_failure(&self, phone_key: &str) {
        let now = now();
        let mut state = self.state.lock();
        recent(
            &mut state.otp_failure_history,
            phone_key,
            OTP_FAILURE_WINDOW_SEC,
            now,
        )
        .push(now);
    }

    pub fn clear_otp_failures(&self, phone_key: &str) {
        self.state.lock().otp_failure_history.remove(phone_key);
    }

    pub fn otp_session(&self, key: &str) -> Option<OtpSession> {
        self.state.lock().otp_sessions.get(key).cloned()
    }

    pub fn set_otp_session(&self, key: &str, session: OtpSession) {
        self.state.lock().otp_sessions.insert(key.to_string(), session);
    }

    pub fn remove_otp_session(&self, key: &str) -> Option<OtpSession> {
        self.state.lock().otp_sessions.remove(key)
    }

    pub fn bump_otp_attempts(&self, key: &str) {
        if let Some(session) = self.state.lock().otp_sessions.get_mut(key) {
            session.attempts += 1;
        }
    }

    pub fn record_api_key_login_failure(&self, client_ip: &str) {
        let now = now();
        let mut state = self.state.lock();
        recent(
            &mut state.api_key_login_failures,
            client_ip,
            API_KEY_LOGIN_WINDOW_SEC,
            now,
        )
        .push(now);
    }

    pub fn is_api_key_login_blocked(&self, client_ip: &str) -> bool {
        let now = now();
        let mut state = self.state.lock();
        recent(
            &mut state.api_key_login_failures,
            client_ip,
            API_KEY_LOGIN_WINDOW_SEC,
            now,
        )
        .len()
            >= API_KEY_LOGIN_MAX_ATTEMPTS
    }
}
