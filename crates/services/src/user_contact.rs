use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use pgb_domain::format::conversions::ascii_digit;
use pgb_domain::repo::user::read_user;
use tokio::sync::Semaphore;

use crate::Ctx;

const LOOKUP_TIMEOUT: Duration = Duration::from_secs(2);
const CACHE_TTL: Duration = Duration::from_secs(300);
const PHONE_START: usize = 5;
const PHONE_END: usize = 4;
static LOOKUPS: Semaphore = Semaphore::const_new(4);

type ContactCache = Mutex<HashMap<i64, (Instant, Option<String>)>>;

fn cache() -> &'static ContactCache {
    static CACHE: OnceLock<ContactCache> = OnceLock::new();
    CACHE.get_or_init(Default::default)
}

fn cached(user_id: i64) -> Option<Option<String>> {
    let cache = cache().lock().ok()?;
    let (at, contact) = cache.get(&user_id)?;
    (at.elapsed() <= CACHE_TTL).then(|| contact.clone())
}

fn remember(user_id: i64, contact: Option<String>) {
    if let Ok(mut cache) = cache().lock() {
        cache.retain(|_, (at, _)| at.elapsed() <= CACHE_TTL);
        cache.insert(user_id, (Instant::now(), contact));
    }
}

fn username_label(username: &str) -> Option<String> {
    (!username.is_empty()).then(|| format!("@{username}"))
}

fn phone_label(phone: &str) -> Option<String> {
    let digits: String = phone
        .chars()
        .map(ascii_digit)
        .filter(char::is_ascii_digit)
        .collect();
    if digits.len() <= PHONE_START + PHONE_END {
        return None;
    }
    let (start, end) = (&digits[..PHONE_START], &digits[digits.len() - PHONE_END..]);
    Some(format!("+{start}•••{end}"))
}

impl Ctx {
    pub(crate) async fn user_contact(&self, user_id: i64) -> Option<String> {
        if let Some(contact) = cached(user_id) {
            return contact;
        }
        let lookup = async {
            let _permit = LOOKUPS.acquire().await.ok()?;
            self.tg.get_user(user_id).await.ok()
        };
        let telegram_user = tokio::time::timeout(LOOKUP_TIMEOUT, lookup).await.ok().flatten();
        let answered = telegram_user.is_some();
        let username = telegram_user.and_then(|user| user.username);
        let contact = match username.as_deref().and_then(username_label) {
            Some(label) => Some(label),
            None => {
                let user = read_user(&self.app.db, user_id).await.ok().flatten();
                user.and_then(|user| user.number).as_deref().and_then(phone_label)
            }
        };
        if answered {
            remember(user_id, contact.clone());
        }
        contact
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn username_is_shown_with_an_at_sign() {
        assert_eq!(username_label("sara_k").as_deref(), Some("@sara_k"));
        assert_eq!(username_label(""), None);
    }

    #[test]
    fn only_the_ends_of_a_phone_are_shown() {
        assert_eq!(phone_label("+98 912 345 6789").as_deref(), Some("+98912•••6789"));
        assert_eq!(phone_label("+۹۸۹۱۲۳۴۵۶۷۸۹").as_deref(), Some("+98912•••6789"));
        assert_eq!(phone_label("123456789"), None);
        assert_eq!(phone_label("-"), None);
    }

    #[test]
    fn a_contact_is_remembered_even_when_there_is_none() {
        assert_eq!(cached(-1), None);
        remember(-1, None);
        assert_eq!(cached(-1), Some(None));
        remember(-1, Some("@sara_k".into()));
        assert_eq!(cached(-1), Some(Some("@sara_k".into())));
    }
}
