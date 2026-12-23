use async_trait::async_trait;
use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use futures_util::future::join_all;
use nx_panel_api::client::{GetUsersParams as NxUsersParams, ListParams, MAX_PAGE_SIZE, Window};
use nx_panel_api::models as nx;
use nx_panel_api::{NxClient, NxError, NxResult};
use pasarguard_api::client::{GetUsersParams, PageParams, UsageParams};
use pasarguard_api::enums::{DataLimitResetStrategy, UserStatus};
use pasarguard_api::models::{
    AnyPayload, ConfigFormat, Extra, SystemStats, UserCreate, UserModify, UserResponse,
    UserSubscriptionUpdateList, UserSubscriptionUpdateSchema, UserUsageStat, UserUsageStatsList,
    UsersResponse,
};
use pasarguard_api::{Credential, DateTimeOrInt, PanelDateTime, PanelError, PanelResult};
use pasarguard_api::{Secret, reqwest};
use pgb_core::panel_type::PanelType;
use rand::RngCore;
use serde_json::{Value, json};

use super::{PanelBackend, PanelContact, status_error, unsupported};

const PARALLEL_READS: usize = 8;
const NODE_TOTALS_HOURS: i64 = 30 * 24;

#[derive(Clone, Debug)]
pub(super) struct NxPanel {
    http: reqwest::Client,
    base_url: String,
    token: Secret,
}

fn not_found(name: &str) -> PanelError {
    status_error(
        404,
        "GET".into(),
        format!("/api/v1/users?q={name}"),
        "User not found",
    )
}

fn convert_error(err: NxError) -> PanelError {
    match err {
        NxError::Status(err) => {
            let detail = err.message().unwrap_or_else(|| err.body.clone());
            status_error(err.status, err.method, err.path, &detail)
        }
        NxError::Transport(err) => PanelError::Transport(err),
        NxError::Decode { path, source, body } => PanelError::Decode {
            url: path,
            source,
            body: body.expose().to_owned(),
        },
        NxError::InvalidUrl(reason) => PanelError::InvalidUrl(reason),
        NxError::InvalidHeader(name) => PanelError::InvalidHeader(name.to_owned()),
        other => PanelError::Auth(Box::new(other)),
    }
}

fn from_unix(secs: i64) -> PanelDateTime {
    PanelDateTime::from_unix_utc(secs).unwrap_or_else(|| PanelDateTime::aware(chrono::DateTime::UNIX_EPOCH))
}

fn positive(value: i64) -> Option<i64> {
    (value > 0).then_some(value)
}

fn user_response(user: nx::User) -> UserResponse {
    let status = match user.status() {
        nx::UserStatus::Active => UserStatus::Active,
        nx::UserStatus::Disabled => UserStatus::Disabled,
        nx::UserStatus::Pending => UserStatus::OnHold,
        nx::UserStatus::Expired => UserStatus::Expired,
        nx::UserStatus::Limited => UserStatus::Limited,
    };
    let pending = user.is_pending();
    UserResponse {
        proxy_settings: None,
        expire: positive(user.expiry).filter(|_| !pending).map(Into::into),
        data_limit: Some(user.volume),
        data_limit_reset_strategy: Some(reset_strategy(&user)),
        used_traffic: user.used_traffic(),
        lifetime_used_traffic: Some(user.total_up.saturating_add(user.total_down)),
        note: Some(user.desc),
        on_hold_expire_duration: positive(user.duration).filter(|_| pending),
        on_hold_timeout: None,
        group_ids: (!user.all_templates).then_some(user.template_ids),
        auto_delete_in_days: None,
        hwid_limit: Some(user.device_limit),
        hwid_count: None,
        next_plan: None,
        id: user.id,
        username: user.name,
        status,
        created_at: from_unix(user.created_at),
        edit_at: positive(user.updated_at).map(from_unix),
        online_at: positive(user.online_at).map(from_unix),
        subscription_url: Some(user.sub_url),
        admin: None,
        extra: Extra::new(),
    }
}

const TELEGRAM_ID: &str = "telegram_id";

fn contact(mut user: nx::User) -> PanelContact {
    PanelContact {
        telegram_id: user.contact.remove(TELEGRAM_ID).filter(|id| !id.is_empty()),
        user: user_response(user),
    }
}

fn reset_strategy(user: &nx::User) -> DataLimitResetStrategy {
    if !user.auto_reset {
        return DataLimitResetStrategy::NoReset;
    }
    match (user.reset_period.as_str(), user.reset_days) {
        ("weekly", _) | ("", 7) => DataLimitResetStrategy::Week,
        ("monthly", _) | ("", 30) => DataLimitResetStrategy::Month,
        ("yearly", _) | ("", 365) => DataLimitResetStrategy::Year,
        ("", 1) => DataLimitResetStrategy::Day,
        _ => DataLimitResetStrategy::NoReset,
    }
}

fn reset_days(strategy: DataLimitResetStrategy) -> i64 {
    match strategy {
        DataLimitResetStrategy::NoReset => 0,
        DataLimitResetStrategy::Day => 1,
        DataLimitResetStrategy::Week => 7,
        DataLimitResetStrategy::Month => 30,
        DataLimitResetStrategy::Year => 365,
    }
}

fn unix(value: &DateTimeOrInt) -> i64 {
    value.timestamp().max(0)
}

fn new_user(user: &UserCreate) -> nx::UserCreate {
    let mut out = nx::UserCreate::new(user.username.clone());
    out.enable = Some(user.status != Some(UserStatus::Disabled));
    out.desc = user.note.clone();
    out.volume = Some(user.data_limit.unwrap_or(0));
    out.device_limit = Some(user.hwid_limit.unwrap_or(0));
    if user.status == Some(UserStatus::OnHold) {
        out.duration = user.on_hold_expire_duration;
    } else {
        out.expiry = user.expire.as_ref().map(unix);
    }
    if let Some(days) = user
        .data_limit_reset_strategy
        .map(reset_days)
        .filter(|days| *days > 0)
    {
        out.auto_reset = Some(true);
        out.reset_days = Some(days);
    }
    match &user.group_ids {
        Some(ids) => out.with_templates(ids.clone()),
        None => {
            out.all_templates = Some(true);
            out
        }
    }
}

fn random_bytes<const N: usize>() -> [u8; N] {
    let mut bytes = [0; N];
    rand::rng().fill_bytes(&mut bytes);
    bytes
}

fn new_uuid() -> String {
    let mut bytes = random_bytes::<16>();
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    let text = hex::encode(bytes);
    format!(
        "{}-{}-{}-{}-{}",
        &text[..8],
        &text[8..12],
        &text[12..16],
        &text[16..20],
        &text[20..]
    )
}

fn new_wireguard_key() -> String {
    let mut key = random_bytes::<32>();
    key[0] &= 248;
    key[31] = (key[31] & 127) | 64;
    BASE64.encode(key)
}
fn renewed_credentials(current: &Value) -> Value {
    let mut config = current.as_object().cloned().unwrap_or_default();
    config.insert("uuid".into(), new_uuid().into());
    config.insert("password".into(), hex::encode(random_bytes::<16>()).into());
    config.insert("ss16".into(), BASE64.encode(random_bytes::<16>()).into());
    config.insert("ss32".into(), BASE64.encode(random_bytes::<32>()).into());
    if config.contains_key("wgPrivateKey") {
        config.insert("wgPrivateKey".into(), new_wireguard_key().into());
    }
    Value::Object(config)
}

fn user_patch(current: &nx::User, change: &UserModify) -> nx::UserPatch {
    let mut patch = nx::UserPatch {
        desc: change.note.clone(),
        volume: change.data_limit,
        expiry: change.expire.as_ref().map(unix),
        device_limit: change.hwid_limit,
        config: change
            .proxy_settings
            .is_some()
            .then(|| renewed_credentials(&current.config)),
        ..nx::UserPatch::default()
    };
    if let Some(days) = change.data_limit_reset_strategy.map(reset_days) {
        patch.auto_reset = Some(days > 0);
        if days > 0 {
            patch.reset_days = Some(days);
            patch.reset_period = Some(String::new());
        }
    }
    if patch.expiry.is_some() && current.is_pending() {
        patch.duration = Some(0);
    }
    if let Some(ids) = &change.group_ids {
        patch = patch.with_templates(ids.clone());
    }
    match change.status {
        Some(UserStatus::Disabled) => patch.enable = Some(false),
        Some(UserStatus::Active) => patch.enable = Some(true),
        Some(UserStatus::OnHold) => patch.duration = change.on_hold_expire_duration,
        _ => {
            let kept_on = current.enable || matches!(current.disabled_reason.as_str(), "expiry" | "volume");
            if kept_on && (patch.volume.is_some() || patch.expiry.is_some()) {
                patch.enable = Some(true);
            }
        }
    }
    patch
}

fn window(params: &UsageParams) -> Window {
    let now = chrono::Utc::now().timestamp();
    let end = params.end.as_ref().map_or(now, PanelDateTime::timestamp).min(now);
    let start = params
        .start
        .as_ref()
        .map_or(end - 86_400, PanelDateTime::timestamp);
    Window::Range {
        start,
        end: end.max(start + 1),
    }
}

fn usage_points(series: &nx::StatsSeries, start: i64) -> Vec<UserUsageStat> {
    let buckets = series.up.len().max(series.down.len());
    (0..buckets)
        .filter_map(|index| {
            let bytes = |side: &[i64]| side.get(index).copied().unwrap_or(0);
            let total_traffic = bytes(&series.up) + bytes(&series.down);
            let at = series.start_time + index as i64 * series.bucket_span;
            (total_traffic > 0).then(|| UserUsageStat {
                total_traffic,
                period_start: from_unix(at.max(start)),
                extra: Extra::new(),
            })
        })
        .collect()
}

impl NxPanel {
    pub(super) fn new(http: reqwest::Client, base_url: &str, credential: Credential) -> Self {
        let token = match credential {
            Credential::Bearer(token) | Credential::ApiKey(token) => token,
            Credential::Anonymous => Secret::new(String::new()),
        };
        Self {
            http,
            base_url: base_url.to_owned(),
            token,
        }
    }

    fn client(&self) -> PanelResult<NxClient> {
        NxClient::with_http(self.http.clone(), &self.base_url, self.token.expose().to_owned())
            .map_err(convert_error)
    }

    async fn find(&self, client: &NxClient, username: &str) -> PanelResult<nx::User> {
        client
            .find_user_by_name(username)
            .await
            .map_err(convert_error)?
            .ok_or_else(|| not_found(username))
    }

    async fn get_chosen_users(&self, params: &GetUsersParams) -> PanelResult<UsersResponse> {
        let mut users = Vec::new();
        let mut keep = |result: PanelResult<UserResponse>| match result {
            Ok(user) => {
                users.push(user);
                Ok(())
            }
            Err(err) if err.is_not_found() => Ok(()),
            Err(err) => Err(err),
        };
        for ids in params.ids.iter().flat_map(|ids| ids.chunks(PARALLEL_READS)) {
            for result in join_all(ids.iter().map(|id| self.get_user_by_id(*id))).await {
                keep(result)?;
            }
        }
        for names in params
            .usernames
            .iter()
            .flat_map(|names| names.chunks(PARALLEL_READS))
        {
            for result in join_all(names.iter().map(|name| self.get_user_by_username(name))).await {
                keep(result)?;
            }
        }
        Ok(UsersResponse {
            total: users.len() as i64,
            users,
            extra: Extra::new(),
        })
    }

    async fn revoke(&self, client: &NxClient, user: &nx::User) -> PanelResult<UserResponse> {
        let patch = nx::UserPatch {
            sub_id: Some(hex::encode(random_bytes::<16>())),
            config: Some(renewed_credentials(&user.config)),
            ..nx::UserPatch::default()
        };
        convert(client.patch_user(user.id, &patch).await)
    }
}

#[async_trait]
impl PanelBackend for NxPanel {
    async fn missing_permissions(&self) -> PanelResult<Vec<&'static str>> {
        let me = self.client()?.get_me().await.map_err(convert_error)?;
        Ok(PanelType::Nx
            .required_permissions()
            .iter()
            .copied()
            .filter(|scope| !me.has_scope(scope))
            .collect())
    }

    async fn list_contacts(&self) -> PanelResult<Vec<PanelContact>> {
        let client = self.client()?;
        let mut contacts: Vec<PanelContact> = Vec::new();
        loop {
            let query = NxUsersParams {
                limit: Some(MAX_PAGE_SIZE),
                offset: Some(contacts.len() as i64),
                sort: Some(nx::UserSort::Id),
                order: Some(nx::SortOrder::Asc),
                ..NxUsersParams::default()
            };
            let page = client.get_users(&query).await.map_err(convert_error)?;
            let last = page.items.is_empty();
            contacts.extend(page.items.into_iter().map(contact));
            if last || contacts.len() as i64 >= page.total {
                return Ok(contacts);
            }
        }
    }

    async fn get_contact(&self, user_id: i64) -> PanelResult<PanelContact> {
        let user = self.client()?.get_user(user_id).await.map_err(convert_error)?;
        Ok(contact(user))
    }

    async fn add_user(&self, user: &UserCreate) -> PanelResult<UserResponse> {
        convert(self.client()?.create_user(&new_user(user)).await)
    }

    async fn add_user_for(&self, telegram_id: i64, user: &UserCreate) -> PanelResult<UserResponse> {
        let mut user = new_user(user);
        user.contact = Some([(TELEGRAM_ID.to_string(), telegram_id.to_string())].into());
        convert(self.client()?.create_user(&user).await)
    }

    async fn set_owner(&self, user_id: i64, telegram_id: i64) -> PanelResult<UserResponse> {
        let client = self.client()?;
        let mut contact = client.get_user(user_id).await.map_err(convert_error)?.contact;
        contact.insert(TELEGRAM_ID.to_string(), telegram_id.to_string());
        let patch = nx::UserPatch {
            desc: Some(telegram_id.to_string()),
            contact: Some(contact),
            ..nx::UserPatch::default()
        };
        convert(client.patch_user(user_id, &patch).await)
    }

    async fn get_user_by_id(&self, user_id: i64) -> PanelResult<UserResponse> {
        convert(self.client()?.get_user(user_id).await)
    }

    async fn get_user_by_username(&self, username: &str) -> PanelResult<UserResponse> {
        self.find(&self.client()?, username).await.map(user_response)
    }

    async fn get_users(&self, params: &GetUsersParams) -> PanelResult<UsersResponse> {
        if params.ids.is_some() || params.usernames.is_some() {
            return self.get_chosen_users(params).await;
        }
        let query = NxUsersParams {
            limit: Some(params.limit.unwrap_or(MAX_PAGE_SIZE).min(MAX_PAGE_SIZE)),
            offset: params.offset,
            q: params.search.clone(),
            sort: Some(nx::UserSort::Id),
            order: Some(nx::SortOrder::Asc),
            ..NxUsersParams::default()
        };
        let page = self.client()?.get_users(&query).await.map_err(convert_error)?;
        Ok(UsersResponse {
            total: page.total,
            users: page.items.into_iter().map(user_response).collect(),
            extra: Extra::new(),
        })
    }

    async fn modify_user_by_id(&self, user_id: i64, change: &UserModify) -> PanelResult<UserResponse> {
        let client = self.client()?;
        let current = client.get_user(user_id).await.map_err(convert_error)?;
        convert(client.patch_user(user_id, &user_patch(&current, change)).await)
    }

    async fn remove_user_by_id(&self, user_id: i64) -> PanelResult<()> {
        self.client()?.delete_user(user_id).await.map_err(convert_error)
    }

    async fn reset_user_data_usage_by_id(&self, user_id: i64) -> PanelResult<UserResponse> {
        convert(self.client()?.reset_user_usage(user_id).await)
    }

    async fn revoke_user_subscription_by_id(&self, user_id: i64) -> PanelResult<UserResponse> {
        let client = self.client()?;
        let user = client.get_user(user_id).await.map_err(convert_error)?;
        self.revoke(&client, &user).await
    }

    async fn revoke_user_subscription_by_username(&self, username: &str) -> PanelResult<UserResponse> {
        let client = self.client()?;
        let user = self.find(&client, username).await?;
        self.revoke(&client, &user).await
    }

    async fn get_user_subscription_by_id(
        &self,
        user_id: i64,
        format: ConfigFormat,
    ) -> PanelResult<AnyPayload> {
        if format != ConfigFormat::Links {
            return Err(unsupported());
        }
        let links = self
            .client()?
            .get_user_links(user_id)
            .await
            .map_err(convert_error)?;
        Ok(AnyPayload::Json(json!(links)))
    }
    async fn get_user_sub_update_list_by_username(
        &self,
        username: &str,
        _params: &PageParams,
    ) -> PanelResult<UserSubscriptionUpdateList> {
        let client = self.client()?;
        let user = self.find(&client, username).await?;
        let devices = client.get_user_devices(user.id).await.map_err(convert_error)?;
        let mut updates: Vec<UserSubscriptionUpdateSchema> = devices
            .devices
            .into_iter()
            .map(|device| UserSubscriptionUpdateSchema {
                created_at: from_unix(device.last_seen),
                user_agent: device.user_agent,
                ip: None,
                hwid: Some(device.hwid),
                extra: Extra::new(),
            })
            .collect();
        if updates.is_empty() && user.sub_fetched_at > 0 {
            updates.push(UserSubscriptionUpdateSchema {
                created_at: from_unix(user.sub_fetched_at),
                user_agent: user.sub_client,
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
        user_id: i64,
        params: &UsageParams,
    ) -> PanelResult<UserUsageStatsList> {
        let client = self.client()?;
        let window = window(params);
        let Window::Range { start, end } = window else {
            return Err(unsupported());
        };
        let name = client.get_user(user_id).await.map_err(convert_error)?.name;
        let mut stats = Vec::new();
        if params.group_by_node == Some(true) {
            let usage = client
                .get_user_node_usage(user_id, window, None)
                .await
                .map_err(convert_error)?;
            for nodes in usage.nodes.chunks(PARALLEL_READS) {
                let reads = nodes
                    .iter()
                    .map(|node| client.get_user_stats(&name, window, Some(node.node_id)));
                for (node, series) in nodes.iter().zip(join_all(reads).await) {
                    let series = series.map_err(convert_error)?;
                    stats.push((node.node_id.to_string(), usage_points(&series, start)));
                }
            }
        } else {
            let series = client
                .get_user_stats(&name, window, params.node_id)
                .await
                .map_err(convert_error)?;
            stats.push(("-1".to_owned(), usage_points(&series, start)));
        }
        Ok(UserUsageStatsList {
            period: params.period,
            start: from_unix(start),
            end: from_unix(end),
            stats,
            extra: Extra::new(),
        })
    }

    async fn get_system_stats(&self, _admin: Option<&str>) -> PanelResult<SystemStats> {
        let client = self.client()?;
        let (users, info, traffic) = tokio::join!(
            client.get_users_summary(None),
            client.get_panel_info(),
            client.get_node_totals(Window::Hours(NODE_TOTALS_HOURS), None)
        );
        let users = users.map_err(convert_error)?;
        let info = info.map_err(convert_error)?;
        let nodes = traffic.map(|totals| totals.nodes).unwrap_or_default();
        Ok(SystemStats {
            version: info.version,
            uptime_seconds: info.uptime,
            mem_total: Some(info.sys_mem_total),
            mem_used: Some(info.sys_mem_used),
            disk_total: Some(info.disk_total),
            disk_used: Some(info.disk_used),
            cpu_cores: Some(info.num_cpu),
            cpu_usage: None,
            total_user: users.total,
            online_users: users.online,
            active_users: users.active,
            on_hold_users: users.pending,
            disabled_users: users.disabled,
            expired_users: users.expired,
            limited_users: users.limited,
            incoming_bandwidth: nodes.iter().map(|node| node.up).sum(),
            outgoing_bandwidth: nodes.iter().map(|node| node.down).sum(),
            extra: Extra::new(),
        })
    }

    async fn list_groups(&self) -> PanelResult<Vec<(i64, String)>> {
        let page = self.client()?.get_templates(&full_page()).await;
        Ok(page
            .map_err(convert_error)?
            .items
            .into_iter()
            .map(|template| (template.id, template.name))
            .collect())
    }
    async fn list_nodes(&self) -> PanelResult<Vec<(i64, String)>> {
        let client = self.client()?;
        match client.get_nodes(&full_page()).await {
            Ok(page) => Ok(page.items.into_iter().map(|node| (node.id, node.name)).collect()),
            Err(err) if err.is_forbidden() => Ok(client
                .get_node_totals(Window::Hours(NODE_TOTALS_HOURS), None)
                .await
                .map_err(convert_error)?
                .nodes
                .into_iter()
                .filter(|node| !node.name.is_empty())
                .map(|node| (node.node_id, node.name))
                .collect()),
            Err(err) => Err(convert_error(err)),
        }
    }
}

fn full_page() -> ListParams {
    ListParams {
        limit: Some(MAX_PAGE_SIZE),
        ..ListParams::default()
    }
}

fn convert(result: NxResult<nx::User>) -> PanelResult<UserResponse> {
    result.map(user_response).map_err(convert_error)
}

#[cfg(test)]
mod tests {
    use super::*;

    const DAY: i64 = 86_400;

    fn user(changes: Value) -> nx::User {
        let mut fields = json!({
            "id": 7, "name": "ali", "desc": "42", "enable": true, "volume": 1000, "expiry": 0,
            "duration": 0, "up": 0, "down": 0, "totalUp": 0, "totalDown": 0, "subUrl": "https://n/sub/a",
            "config": {"uuid": "u", "password": "p", "ss16": "a", "ss32": "b", "flow": "xtls", "extra": 1},
        });
        for (key, value) in changes.as_object().unwrap() {
            fields[key] = value.clone();
        }
        serde_json::from_value(fields).unwrap()
    }

    fn change() -> UserModify {
        UserModify::default()
    }

    #[test]
    fn users_read_like_pasarguard_users() {
        let later = chrono::Utc::now().timestamp() + DAY;
        for (changes, status, expire) in [
            (json!({}), UserStatus::Active, None),
            (json!({"expiry": later}), UserStatus::Active, Some(later)),
            (json!({"expiry": 5}), UserStatus::Expired, Some(5)),
            (json!({"up": 400, "down": 600}), UserStatus::Limited, None),
            (json!({"enable": false}), UserStatus::Disabled, None),
            (json!({"duration": DAY}), UserStatus::OnHold, None),
        ] {
            let read = user_response(user(changes.clone()));
            assert_eq!(read.status, status, "{changes}");
            assert_eq!(read.expire.map(|at| at.timestamp()), expire, "{changes}");
        }
        let read = user_response(user(
            json!({"up": 100, "down": 200, "totalUp": 1, "totalDown": 2}),
        ));
        assert_eq!((read.used_traffic, read.lifetime_used_traffic), (300, Some(3)));
        assert_eq!((read.data_limit, read.note.as_deref()), (Some(1000), Some("42")));
    }

    #[test]
    fn a_change_sends_only_its_own_fields() {
        let patch = user_patch(
            &user(json!({})),
            &UserModify {
                note: Some("9".into()),
                ..change()
            },
        );
        assert_eq!(serde_json::to_value(patch).unwrap(), json!({"desc": "9"}));
    }

    #[test]
    fn renewing_reopens_only_what_the_panel_closed() {
        let renewal = UserModify {
            data_limit: Some(5000),
            ..change()
        };
        for (reason, enable) in [("expiry", Some(true)), ("volume", Some(true)), ("manual", None)] {
            let closed = user(json!({"enable": false, "disabledReason": reason}));
            assert_eq!(user_patch(&closed, &renewal).enable, enable, "{reason}");
        }
        let status = UserModify {
            status: Some(UserStatus::Disabled),
            ..change()
        };
        assert_eq!(user_patch(&user(json!({})), &status).enable, Some(false));
    }

    #[test]
    fn a_fixed_expiry_ends_the_wait_for_the_first_connection() {
        let waiting = user(json!({"duration": DAY}));
        let patch = user_patch(
            &waiting,
            &UserModify {
                expire: Some(99.into()),
                ..change()
            },
        );
        assert_eq!((patch.expiry, patch.duration), (Some(99), Some(0)));
    }

    #[test]
    fn a_new_link_changes_every_secret_and_keeps_the_rest() {
        let current = user(json!({})).config;
        let renewed = renewed_credentials(&current);
        for secret in ["uuid", "password", "ss16", "ss32"] {
            assert_ne!(renewed[secret], current[secret], "{secret}");
        }
        assert_eq!((&renewed["flow"], &renewed["extra"]), (&json!("xtls"), &json!(1)));
        assert!(renewed.get("wgPrivateKey").is_none());
        assert_eq!(
            BASE64.decode(renewed["ss16"].as_str().unwrap()).unwrap().len(),
            16
        );
        assert_eq!(renewed["uuid"].as_str().unwrap().len(), 36);
    }
}
