use std::collections::{HashMap, HashSet};
use std::sync::{Arc, LazyLock, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use base64::Engine;
use base64::engine::general_purpose::{STANDARD as BASE64, URL_SAFE_NO_PAD as BASE64_URL};
use futures_util::future::join_all;
use pasarguard_api::client::{GetUsersParams, PageParams, UsageParams};
use pasarguard_api::enums::{DataLimitResetStrategy, UserStatus};
use pasarguard_api::models::{
    AnyPayload, ConfigFormat, Extra, SystemStats, UserCreate, UserModify, UserResponse,
    UserSubscriptionUpdateList, UserSubscriptionUpdateSchema, UserUsageStatsList, UsersResponse,
};
use pasarguard_api::{Credential, PanelDateTime, PanelError, PanelResult, Secret};
use pgb_core::panel_type::PanelType;
use serde_json::json;
use xui_rs::{
    Client, ClientConfig, ClientCreateRequest, ClientPatch, ClientRecord, ClientTraffic, Error, ErrorKind,
    InboundOption, InboundProtocol, TrafficPolicy, TrafficReset,
};

use super::secrets::{new_uuid, random_bytes};
use super::{PanelBackend, PanelContact, status_error, unsupported};

const PARALLEL_READS: usize = 8;
const LINK_BASE_TTL: Duration = Duration::from_secs(300);
const LISTING_TTL: Duration = Duration::from_secs(60);
const API_ROOT: &str = "/panel/api";

static SESSIONS: LazyLock<Mutex<HashMap<String, Arc<Session>>>> = LazyLock::new(Mutex::default);

struct Session {
    token: Secret,
    client: Client,
    names: Mutex<HashMap<i64, String>>,
    link_base: Mutex<Option<(Instant, Option<String>)>>,
    listing: Mutex<Option<(Instant, Arc<Vec<Found>>)>>,
}

#[derive(Clone, Debug)]
pub(super) struct XuiPanel {
    base_url: String,
    token: Secret,
}

#[derive(Clone)]
struct Found {
    record: ClientRecord,
    inbounds: Vec<i64>,
    used: i64,
    traffic: Option<ClientTraffic>,
}

fn locked<T>(value: &Mutex<T>) -> MutexGuard<'_, T> {
    value.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn not_found(user: &str) -> PanelError {
    status_error(
        404,
        "GET".into(),
        format!("{API_ROOT}/clients/get/{user}"),
        "User not found",
    )
}

fn failure(status: u16, detail: &str) -> PanelError {
    status_error(status, String::new(), API_ROOT.into(), detail)
}

fn api_failure(message: &str) -> PanelError {
    let text = message.to_lowercase();
    let status = if text.contains("record not found") {
        404
    } else if text.contains("already in use") || text.contains("duplicate email") {
        409
    } else {
        500
    };
    failure(status, message)
}

fn convert_error(err: Error) -> PanelError {
    match err {
        Error::Unauthorized { .. } => failure(401, "the API token was rejected"),
        Error::Forbidden { .. } => failure(403, "the API token is not allowed to do this"),
        Error::HttpStatus { status, .. } if status.as_u16() == 404 => failure(
            502,
            "the panel API was not found; check the address and the panel version",
        ),
        Error::HttpStatus { status, .. } => failure(status.as_u16(), "the panel answered an error"),
        Error::Api { message, .. } => api_failure(&message),
        Error::Transport { source, .. } if source.is_timeout() => {
            failure(504, "the panel did not answer in time")
        }
        Error::Transport { .. } => failure(503, "could not connect to the panel"),
        Error::Configuration(reason) => PanelError::InvalidUrl(reason),
        Error::Decode { source, .. } => PanelError::Decode {
            url: API_ROOT.into(),
            source,
            body: String::new(),
        },
        other => failure(500, other.kind().as_str()),
    }
}

fn list_or_empty<T>(answer: Result<Vec<T>, Error>) -> PanelResult<Vec<T>> {
    match answer {
        Err(err) if err.kind() == ErrorKind::MissingObject => Ok(Vec::new()),
        answer => answer.map_err(convert_error),
    }
}

fn from_millis(millis: i64) -> PanelDateTime {
    PanelDateTime::from_unix_utc(millis / 1000)
        .unwrap_or_else(|| PanelDateTime::aware(chrono::DateTime::UNIX_EPOCH))
}

fn positive(value: i64) -> Option<i64> {
    (value > 0).then_some(value)
}

fn millis(secs: i64) -> i64 {
    secs.max(0).saturating_mul(1000)
}

fn status(record: &ClientRecord, used: i64, now: i64) -> UserStatus {
    if record.expiry_time > 0 && record.expiry_time <= now {
        UserStatus::Expired
    } else if record.total_gb > 0 && used >= record.total_gb {
        UserStatus::Limited
    } else if !record.enable {
        UserStatus::Disabled
    } else if record.expiry_time < 0 {
        UserStatus::OnHold
    } else {
        UserStatus::Active
    }
}

fn user_response(found: Found, link_base: Option<&str>) -> UserResponse {
    let Found {
        record,
        inbounds,
        used,
        traffic,
    } = found;
    let seen = traffic.and_then(|traffic| positive(traffic.last_online));
    UserResponse {
        proxy_settings: None,
        expire: positive(record.expiry_time).map(|at| from_millis(at).into()),
        data_limit: Some(record.total_gb),
        data_limit_reset_strategy: Some(reset_strategy(&record.traffic_reset)),
        used_traffic: used,
        lifetime_used_traffic: Some(used),
        on_hold_expire_duration: positive(record.expiry_time.saturating_neg() / 1000),
        on_hold_timeout: None,
        group_ids: Some(inbounds),
        auto_delete_in_days: None,
        hwid_limit: Some(i64::from(record.limit_hwid)),
        hwid_count: None,
        next_plan: None,
        id: record.id,
        status: status(&record, used, chrono::Utc::now().timestamp_millis()),
        created_at: from_millis(record.created_at),
        edit_at: positive(record.updated_at).map(from_millis),
        online_at: seen.map(from_millis),
        subscription_url: link_base.map(|base| format!("{base}{}", record.sub_id)),
        note: Some(record.comment),
        username: record.email,
        admin: None,
        extra: Extra::new(),
    }
}

fn reset_strategy(cycle: &str) -> DataLimitResetStrategy {
    match cycle {
        "daily" => DataLimitResetStrategy::Day,
        "weekly" => DataLimitResetStrategy::Week,
        "monthly" => DataLimitResetStrategy::Month,
        _ => DataLimitResetStrategy::NoReset,
    }
}

fn traffic_reset(strategy: DataLimitResetStrategy) -> PanelResult<TrafficReset> {
    match strategy {
        DataLimitResetStrategy::NoReset => Ok(TrafficReset::Never),
        DataLimitResetStrategy::Day => Ok(TrafficReset::Daily),
        DataLimitResetStrategy::Week => Ok(TrafficReset::Weekly),
        DataLimitResetStrategy::Month => Ok(TrafficReset::Monthly),
        DataLimitResetStrategy::Year => Err(failure(501, "3x-ui has no yearly traffic reset for users")),
    }
}

fn device_limit(limit: i64) -> i32 {
    limit.clamp(0, i64::from(i32::MAX)) as i32
}

fn new_sub_id() -> String {
    hex::encode(random_bytes::<16>())
}

fn new_client(user: &UserCreate) -> PanelResult<ClientConfig> {
    let mut client = ClientConfig::new(user.username.clone());
    client.sub_id = new_sub_id();
    client.enable = user.status != Some(UserStatus::Disabled);
    client.comment = user.note.clone().unwrap_or_default();
    client.total_gb = user.data_limit.unwrap_or(0).max(0);
    client.limit_hwid = device_limit(user.hwid_limit.unwrap_or(0));
    client.expiry_time = if user.status == Some(UserStatus::OnHold) {
        -millis(user.on_hold_expire_duration.unwrap_or(0))
    } else {
        user.expire.as_ref().map_or(0, |at| millis(at.timestamp()))
    };
    client.traffic_reset = user
        .data_limit_reset_strategy
        .map(traffic_reset)
        .transpose()?
        .filter(|cycle| *cycle != TrafficReset::Never);
    Ok(client)
}

fn new_password(current: &str) -> String {
    match BASE64.decode(current).map(|key| key.len()) {
        Ok(16) => BASE64.encode(random_bytes::<16>()),
        Ok(32) => BASE64.encode(random_bytes::<32>()),
        _ => hex::encode(random_bytes::<16>()),
    }
}

fn new_mtproto_secret(current: &str) -> String {
    let random = hex::encode(random_bytes::<16>());
    match (current.get(..2), current.get(34..)) {
        (Some(kind @ ("ee" | "dd")), Some(domain)) => format!("{kind}{random}{domain}"),
        _ => random,
    }
}

fn renewed_credentials(record: &ClientRecord) -> ClientPatch {
    let renew = |current: &str, new: fn(&str) -> String| (!current.is_empty()).then(|| new(current));
    ClientPatch {
        protocol_id: renew(&record.uuid, |_| new_uuid()),
        password: renew(&record.password, new_password),
        auth: renew(&record.auth, |_| hex::encode(random_bytes::<16>())),
        secret: renew(&record.secret, new_mtproto_secret),
        ..ClientPatch::default()
    }
}

fn wireguard_key(key: &str) -> PanelResult<String> {
    BASE64_URL
        .decode(key.trim_end_matches('='))
        .or_else(|_| BASE64.decode(key))
        .map(|bytes| BASE64.encode(bytes))
        .map_err(|_| failure(500, "the panel made an unreadable key"))
}

fn client_patch(change: &UserModify) -> PanelResult<ClientPatch> {
    let mut patch = ClientPatch {
        comment: change.note.clone(),
        total_gb: change.data_limit.map(|limit| limit.max(0)),
        expiry_time: change.expire.as_ref().map(|at| millis(at.timestamp())),
        limit_hwid: change.hwid_limit.map(device_limit),
        traffic_reset: change
            .data_limit_reset_strategy
            .map(traffic_reset)
            .transpose()?
            .map(Some),
        ..ClientPatch::default()
    };
    match change.status {
        Some(UserStatus::Disabled) => patch.enable = Some(false),
        Some(UserStatus::Active) => patch.enable = Some(true),
        Some(UserStatus::OnHold) => {
            patch.expiry_time = change.on_hold_expire_duration.map(|secs| -millis(secs));
        }
        _ => {}
    }
    Ok(patch)
}

fn has_clients(inbound: &InboundOption) -> bool {
    !matches!(
        inbound.protocol,
        InboundProtocol::Http | InboundProtocol::Mixed | InboundProtocol::Tunnel | InboundProtocol::Tun
    )
}

fn inbound_label(inbound: &InboundOption) -> String {
    let address = format!("{} {}", inbound.protocol.as_str(), inbound.port);
    match inbound.remark.trim() {
        "" => address,
        remark => format!("{remark} ({address})"),
    }
}

fn contact(found: Found, link_base: Option<&str>) -> PanelContact {
    PanelContact {
        telegram_id: positive(found.record.tg_id).map(|id| id.to_string()),
        user: user_response(found, link_base),
    }
}

impl Session {
    async fn link_base(&self) -> PanelResult<Option<String>> {
        if let Some((at, base)) = &*locked(&self.link_base)
            && at.elapsed() < LINK_BASE_TTL
        {
            return Ok(base.clone());
        }
        let settings = self.client.settings().defaults().await.map_err(convert_error)?;
        let base = (settings.sub_enable && !settings.sub_uri.is_empty()).then_some(settings.sub_uri);
        *locked(&self.link_base) = Some((Instant::now(), base.clone()));
        Ok(base)
    }

    async fn list(&self) -> PanelResult<Vec<Found>> {
        let clients = list_or_empty(self.client.clients().list().await)?;
        let found: Vec<Found> = clients
            .into_iter()
            .map(|row| Found {
                used: row
                    .traffic
                    .as_ref()
                    .map_or(0, |traffic| traffic.up.saturating_add(traffic.down)),
                record: row.client,
                inbounds: row.inbound_ids,
                traffic: row.traffic,
            })
            .collect();
        *locked(&self.names) = found
            .iter()
            .map(|row| (row.record.id, row.record.email.clone()))
            .collect();
        Ok(found)
    }

    async fn listing(&self, offset: usize) -> PanelResult<Arc<Vec<Found>>> {
        if offset > 0
            && let Some((at, rows)) = &*locked(&self.listing)
            && at.elapsed() < LISTING_TTL
        {
            return Ok(rows.clone());
        }
        let mut rows = self.list().await?;
        rows.sort_by_key(|row| row.record.id);
        let rows = Arc::new(rows);
        *locked(&self.listing) = Some((Instant::now(), rows.clone()));
        Ok(rows)
    }

    async fn read(&self, email: &str) -> PanelResult<Found> {
        let (details, traffic) = tokio::join!(
            self.client.clients().get(email),
            self.client.clients().traffic(email)
        );
        let details = details.map_err(convert_error)?;
        locked(&self.names).insert(details.client.id, details.client.email.clone());
        Ok(Found {
            record: details.client,
            inbounds: details.inbound_ids,
            used: details.used_traffic,
            traffic: traffic.ok(),
        })
    }

    async fn find(&self, user_id: i64) -> PanelResult<Found> {
        let known = locked(&self.names).get(&user_id).cloned();
        if let Some(email) = known {
            match self.read(&email).await {
                Ok(found) if found.record.id == user_id => return Ok(found),
                Err(err) if !err.is_not_found() => return Err(err),
                _ => {}
            }
        }
        self.list()
            .await?
            .into_iter()
            .find(|found| found.record.id == user_id)
            .ok_or_else(|| not_found(&user_id.to_string()))
    }

    async fn respond(&self, found: Found) -> PanelResult<UserResponse> {
        let base = self.link_base().await?;
        Ok(user_response(found, base.as_deref()))
    }

    async fn reread(&self, found: &Found) -> PanelResult<UserResponse> {
        self.respond(self.read(&found.record.email).await?).await
    }

    async fn patch(&self, found: &Found, patch: &ClientPatch) -> PanelResult<()> {
        if *patch == ClientPatch::default() {
            return Ok(());
        }
        self.client
            .clients()
            .patch(&found.record.email, patch)
            .await
            .map_err(convert_error)?;
        Ok(())
    }

    async fn move_to_inbounds(&self, found: &Found, wanted: &[i64]) -> PanelResult<()> {
        let missing = |from: &[i64], other: &[i64]| -> Vec<i64> {
            from.iter().copied().filter(|id| !other.contains(id)).collect()
        };
        let email = &found.record.email;
        let added = missing(wanted, &found.inbounds);
        if !added.is_empty() {
            self.client
                .clients()
                .attach(email, &added)
                .await
                .map_err(convert_error)?;
        }
        let removed = missing(&found.inbounds, wanted);
        if !removed.is_empty() && !wanted.is_empty() {
            self.client
                .clients()
                .detach(email, &removed)
                .await
                .map_err(convert_error)?;
        }
        Ok(())
    }

    async fn inbounds(&self) -> PanelResult<Vec<InboundOption>> {
        let mut inbounds = list_or_empty(self.client.inbounds().options().await)?;
        inbounds.retain(has_clients);
        Ok(inbounds)
    }

    async fn new_credentials(&self, record: &ClientRecord) -> PanelResult<ClientPatch> {
        let mut patch = renewed_credentials(record);
        if !record.private_key.is_empty() {
            let keys = self
                .client
                .server()
                .generate_x25519()
                .await
                .map_err(convert_error)?;
            patch.private_key = Some(wireguard_key(&keys.private_key)?);
            patch.public_key = Some(wireguard_key(&keys.public_key)?);
        }
        Ok(patch)
    }

    async fn create(&self, client: ClientConfig, inbounds: Vec<i64>) -> PanelResult<UserResponse> {
        let email = client.email.clone();
        let sub_id = client.sub_id.clone();
        let request = ClientCreateRequest::new(client, inbounds);
        if let Err(err) = self.client.clients().create(&request).await {
            self.undo_create(&email, &sub_id).await;
            return Err(convert_error(err));
        }
        let created = match self.read(&email).await {
            Ok(created) => self.respond(created).await,
            Err(err) => Err(err),
        };
        if created.is_err() {
            self.undo_create(&email, &sub_id).await;
        }
        created
    }

    async fn undo_create(&self, email: &str, sub_id: &str) {
        let Ok(details) = self.client.clients().get(email).await else {
            return;
        };
        if details.client.sub_id != sub_id {
            return;
        }
        let deleted = self
            .client
            .clients()
            .delete_with_policy(email, TrafficPolicy::Delete)
            .await;
        if let Err(err) = deleted {
            tracing::error!("half-created 3x-ui user {email} was not removed: {}", err.kind());
        }
    }

    async fn revoke(&self, found: &Found) -> PanelResult<UserResponse> {
        let mut patch = self.new_credentials(&found.record).await?;
        patch.sub_id = Some(new_sub_id());
        self.patch(found, &patch).await?;
        self.reread(found).await
    }

    async fn chosen(&self, params: &GetUsersParams) -> PanelResult<Vec<Found>> {
        let ids = params.ids.clone().unwrap_or_default();
        let names = params.usernames.clone().unwrap_or_default();
        if ids.len() + names.len() > PARALLEL_READS {
            let ids: HashSet<i64> = ids.into_iter().collect();
            let names: HashSet<String> = names.into_iter().collect();
            let mut rows = self.list().await?;
            rows.retain(|row| ids.contains(&row.record.id) || names.contains(&row.record.email));
            return Ok(rows);
        }
        let mut rows = Vec::new();
        let by_id = join_all(ids.iter().map(|id| self.find(*id))).await;
        let by_name = join_all(names.iter().map(|name| self.read(name))).await;
        for result in by_id.into_iter().chain(by_name) {
            match result {
                Ok(found) => rows.push(found),
                Err(err) if err.is_not_found() => {}
                Err(err) => return Err(err),
            }
        }
        Ok(rows)
    }
}

impl XuiPanel {
    pub(super) fn new(base_url: &str, credential: Credential) -> Self {
        let token = match credential {
            Credential::Bearer(token) | Credential::ApiKey(token) => token,
            Credential::Anonymous => Secret::new(String::new()),
        };
        Self {
            base_url: base_url.to_owned(),
            token,
        }
    }

    fn session(&self) -> PanelResult<Arc<Session>> {
        let mut sessions = locked(&SESSIONS);
        if let Some(session) = sessions.get(&self.base_url)
            && session.token.expose() == self.token.expose()
        {
            return Ok(session.clone());
        }
        let client = Client::builder(&self.base_url)
            .and_then(|builder| {
                builder
                    .bearer_token(self.token.expose().to_owned())
                    .danger_accept_invalid_certs(true)
                    .build()
            })
            .map_err(convert_error)?;
        let session = Arc::new(Session {
            token: self.token.clone(),
            client,
            names: Mutex::default(),
            link_base: Mutex::default(),
            listing: Mutex::default(),
        });
        sessions.insert(self.base_url.clone(), session.clone());
        Ok(session)
    }
}

#[async_trait]
impl PanelBackend for XuiPanel {
    async fn missing_permissions(&self) -> PanelResult<Vec<&'static str>> {
        let session = self.session()?;
        match session.client.settings().defaults().await {
            Ok(_) => Ok(Vec::new()),
            Err(err) if err.kind() == ErrorKind::Forbidden => {
                Ok(PanelType::Xui.required_permissions().to_vec())
            }
            Err(err) => Err(convert_error(err)),
        }
    }

    async fn list_contacts(&self) -> PanelResult<Vec<PanelContact>> {
        let session = self.session()?;
        let base = session.link_base().await?;
        Ok(session
            .list()
            .await?
            .into_iter()
            .map(|found| contact(found, base.as_deref()))
            .collect())
    }

    async fn get_contact(&self, user_id: i64) -> PanelResult<PanelContact> {
        let session = self.session()?;
        let found = session.find(user_id).await?;
        let base = session.link_base().await?;
        Ok(contact(found, base.as_deref()))
    }

    async fn add_user(&self, user: &UserCreate) -> PanelResult<UserResponse> {
        self.add_user_for(0, user).await
    }

    async fn add_user_for(&self, telegram_id: i64, user: &UserCreate) -> PanelResult<UserResponse> {
        let session = self.session()?;
        let mut client = new_client(user)?;
        client.tg_id = telegram_id;
        let inbounds = match &user.group_ids {
            Some(ids) => ids.clone(),
            None => session.inbounds().await?.iter().map(|row| row.id).collect(),
        };
        session.create(client, inbounds).await
    }

    async fn set_owner(&self, user_id: i64, telegram_id: i64) -> PanelResult<UserResponse> {
        let session = self.session()?;
        let found = session.find(user_id).await?;
        let patch = ClientPatch {
            comment: Some(telegram_id.to_string()),
            tg_id: Some(telegram_id),
            ..ClientPatch::default()
        };
        session.patch(&found, &patch).await?;
        session.reread(&found).await
    }

    async fn get_user_by_id(&self, user_id: i64) -> PanelResult<UserResponse> {
        let session = self.session()?;
        session.respond(session.find(user_id).await?).await
    }

    async fn get_user_by_username(&self, username: &str) -> PanelResult<UserResponse> {
        let session = self.session()?;
        session.respond(session.read(username).await?).await
    }

    async fn get_users(&self, params: &GetUsersParams) -> PanelResult<UsersResponse> {
        let session = self.session()?;
        let base = session.link_base().await?;
        let respond = |found: Found| user_response(found, base.as_deref());
        if params.ids.is_some() || params.usernames.is_some() {
            let users: Vec<UserResponse> = session.chosen(params).await?.into_iter().map(respond).collect();
            return Ok(UsersResponse {
                total: users.len() as i64,
                users,
                extra: Extra::new(),
            });
        }
        let number = |value: Option<i64>| value.and_then(|value| usize::try_from(value).ok());
        let offset = number(params.offset).unwrap_or(0);
        let search = params.search.as_deref().unwrap_or_default().to_lowercase();
        let rows = session.listing(offset).await?;
        let rows: Vec<&Found> = rows
            .iter()
            .filter(|row| row.record.email.to_lowercase().contains(&search))
            .collect();
        Ok(UsersResponse {
            total: rows.len() as i64,
            users: rows
                .into_iter()
                .skip(offset)
                .take(number(params.limit).unwrap_or(usize::MAX))
                .cloned()
                .map(respond)
                .collect(),
            extra: Extra::new(),
        })
    }

    async fn modify_user_by_id(&self, user_id: i64, change: &UserModify) -> PanelResult<UserResponse> {
        let session = self.session()?;
        let found = session.find(user_id).await?;
        let mut patch = client_patch(change)?;
        if change.proxy_settings.is_some() {
            let new = session.new_credentials(&found.record).await?;
            patch.protocol_id = new.protocol_id;
            patch.password = new.password;
            patch.auth = new.auth;
            patch.secret = new.secret;
            patch.private_key = new.private_key;
            patch.public_key = new.public_key;
        }
        if let Some(wanted) = &change.group_ids {
            session.move_to_inbounds(&found, wanted).await?;
        }
        session.patch(&found, &patch).await?;
        session.reread(&found).await
    }

    async fn remove_user_by_id(&self, user_id: i64) -> PanelResult<()> {
        let session = self.session()?;
        let found = session.find(user_id).await?;
        session
            .client
            .clients()
            .delete_with_policy(&found.record.email, TrafficPolicy::Delete)
            .await
            .map_err(convert_error)?;
        locked(&session.names).remove(&user_id);
        Ok(())
    }

    async fn reset_user_data_usage_by_id(&self, user_id: i64) -> PanelResult<UserResponse> {
        let session = self.session()?;
        let found = session.find(user_id).await?;
        session
            .client
            .clients()
            .reset_traffic(&found.record.email)
            .await
            .map_err(convert_error)?;
        session.reread(&found).await
    }

    async fn revoke_user_subscription_by_id(&self, user_id: i64) -> PanelResult<UserResponse> {
        let session = self.session()?;
        let found = session.find(user_id).await?;
        session.revoke(&found).await
    }

    async fn revoke_user_subscription_by_username(&self, username: &str) -> PanelResult<UserResponse> {
        let session = self.session()?;
        let found = session.read(username).await?;
        session.revoke(&found).await
    }

    async fn get_user_subscription_by_id(
        &self,
        user_id: i64,
        format: ConfigFormat,
    ) -> PanelResult<AnyPayload> {
        if format != ConfigFormat::Links {
            return Err(unsupported());
        }
        let session = self.session()?;
        let found = session.find(user_id).await?;
        let links = list_or_empty(session.client.clients().links(&found.record.email).await)?;
        Ok(AnyPayload::Json(json!(links)))
    }

    async fn get_user_sub_update_list_by_username(
        &self,
        username: &str,
        _params: &PageParams,
    ) -> PanelResult<UserSubscriptionUpdateList> {
        let session = self.session()?;
        let (found, devices) = tokio::join!(
            session.read(username),
            session.client.clients().hwid_devices(username)
        );
        let found = found?;
        let mut updates: Vec<UserSubscriptionUpdateSchema> = list_or_empty(devices)?
            .into_iter()
            .map(|device| UserSubscriptionUpdateSchema {
                created_at: from_millis(device.last_seen),
                user_agent: device.user_agent,
                ip: None,
                hwid: Some(device.fingerprint),
                extra: Extra::new(),
            })
            .collect();
        let fetched = found.traffic.and_then(|traffic| positive(traffic.last_sub_fetch));
        if let (true, Some(at)) = (updates.is_empty(), fetched) {
            updates.push(UserSubscriptionUpdateSchema {
                created_at: from_millis(at),
                user_agent: String::new(),
                ip: None,
                hwid: None,
                extra: Extra::new(),
            });
        }
        Ok(UserSubscriptionUpdateList {
            count: updates.len() as i64,
            updates: Some(updates),
            extra: Extra::new(),
        })
    }

    async fn get_user_usage_by_id(
        &self,
        _user_id: i64,
        _params: &UsageParams,
    ) -> PanelResult<UserUsageStatsList> {
        Err(unsupported())
    }

    async fn get_system_stats(&self, _admin: Option<&str>) -> PanelResult<SystemStats> {
        let session = self.session()?;
        let (server, users, online) = tokio::join!(
            session.client.server().status(),
            session.list(),
            session.client.clients().onlines()
        );
        let server = server.map_err(convert_error)?;
        let users = users?;
        let now = chrono::Utc::now().timestamp_millis();
        let count = |wanted: UserStatus| {
            let same = |row: &&Found| status(&row.record, row.used, now) == wanted;
            users.iter().filter(same).count() as i64
        };
        let bytes = |value: u64| i64::try_from(value).unwrap_or(i64::MAX);
        Ok(SystemStats {
            version: server.panel_version,
            uptime_seconds: bytes(server.uptime),
            mem_total: Some(bytes(server.mem.total)),
            mem_used: Some(bytes(server.mem.current)),
            disk_total: Some(bytes(server.disk.total)),
            disk_used: Some(bytes(server.disk.current)),
            cpu_cores: Some(i64::from(server.cpu_cores)),
            cpu_usage: Some(server.cpu),
            total_user: users.len() as i64,
            online_users: list_or_empty(online)?.len() as i64,
            active_users: count(UserStatus::Active),
            on_hold_users: count(UserStatus::OnHold),
            disabled_users: count(UserStatus::Disabled),
            expired_users: count(UserStatus::Expired),
            limited_users: count(UserStatus::Limited),
            incoming_bandwidth: bytes(server.net_traffic.recv),
            outgoing_bandwidth: bytes(server.net_traffic.sent),
            extra: Extra::new(),
        })
    }

    async fn list_groups(&self) -> PanelResult<Vec<(i64, String)>> {
        let inbounds = self.session()?.inbounds().await?;
        Ok(inbounds
            .iter()
            .map(|inbound| (inbound.id, inbound_label(inbound)))
            .collect())
    }

    async fn list_nodes(&self) -> PanelResult<Vec<(i64, String)>> {
        let nodes = self.session()?.client.nodes().list().await;
        Ok(list_or_empty(nodes)?
            .into_iter()
            .map(|node| (node.id, node.name))
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_800_000_000_000;

    fn record(changes: serde_json::Value) -> ClientRecord {
        let mut fields = json!({
            "id": 7, "email": "ali", "subId": "s", "uuid": "u", "enable": true, "comment": "42",
        });
        for (key, value) in changes.as_object().unwrap() {
            fields[key] = value.clone();
        }
        serde_json::from_value(fields).unwrap()
    }

    #[test]
    fn users_read_like_pasarguard_users() {
        for (changes, used, expected) in [
            (json!({}), 5, UserStatus::Active),
            (json!({"expiryTime": NOW + 1}), 0, UserStatus::Active),
            (json!({"expiryTime": NOW}), 0, UserStatus::Expired),
            (json!({"expiryTime": -5000}), 0, UserStatus::OnHold),
            (json!({"totalGB": 10}), 10, UserStatus::Limited),
            (json!({"totalGB": 10, "enable": false}), 9, UserStatus::Disabled),
            (json!({"totalGB": 10, "enable": false}), 10, UserStatus::Limited),
        ] {
            assert_eq!(status(&record(changes.clone()), used, NOW), expected, "{changes}");
        }
        let found = Found {
            record: record(json!({"expiryTime": -5000, "trafficReset": "weekly"})),
            inbounds: vec![3],
            used: 9,
            traffic: None,
        };
        let user = user_response(found, Some("https://p/sub/"));
        assert_eq!(user.subscription_url.as_deref(), Some("https://p/sub/s"));
        assert_eq!(
            (
                user.expire.is_none(),
                user.on_hold_expire_duration,
                user.data_limit_reset_strategy
            ),
            (true, Some(5), Some(DataLimitResetStrategy::Week))
        );
    }

    #[test]
    fn a_change_sends_only_its_own_fields() {
        let change = UserModify {
            expire: Some(99.into()),
            ..UserModify::default()
        };
        assert_eq!(
            serde_json::to_value(client_patch(&change).unwrap()).unwrap(),
            json!({"expiryTime": 99_000})
        );
        let yearly = UserModify {
            data_limit_reset_strategy: Some(DataLimitResetStrategy::Year),
            ..UserModify::default()
        };
        assert!(client_patch(&yearly).is_err());
    }

    #[test]
    fn a_list_without_a_body_is_empty() {
        let answer: Result<Vec<i64>, Error> = Err(Error::MissingObject {
            method: pasarguard_api::reqwest::Method::GET,
            url: Box::new("https://p/".parse().unwrap()),
        });
        assert!(list_or_empty(answer).unwrap().is_empty());
    }

    #[test]
    fn a_wrong_address_is_not_a_missing_user() {
        assert!(api_failure("Obtain (record not found)").is_not_found());
        assert_eq!(api_failure("email already in use: ali").status(), Some(409));
        assert_eq!(api_failure("inbound 3: failed").status(), Some(500));
    }

    #[test]
    fn a_new_link_keeps_the_shape_of_each_secret() {
        let key = BASE64.encode([1; 32]);
        let domain = hex::encode("example.com");
        let secret = format!("ee{}{domain}", "0".repeat(32));
        let current = record(json!({"password": key, "secret": secret}));
        let patch = renewed_credentials(&current);
        let password = patch.password.unwrap();
        assert_ne!(password, key);
        assert_eq!(BASE64.decode(&password).unwrap().len(), 32);
        let renewed = patch.secret.unwrap();
        assert_ne!(renewed, secret);
        assert!(renewed.starts_with("ee") && renewed.ends_with(&domain));
        assert_eq!(renewed.len(), secret.len());
        assert_eq!(patch.protocol_id.unwrap().len(), 36);
        assert!(patch.auth.is_none());
    }
}
