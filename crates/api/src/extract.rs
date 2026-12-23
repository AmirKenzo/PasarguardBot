use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, OnceLock};

use axum::body::Bytes;
use axum::extract::{ConnectInfo, FromRequest, FromRequestParts, Request};
use axum::http::request::Parts;
use axum::http::{HeaderMap, StatusCode, header};
use serde_json::{Map, Value, json};

use crate::auth::init_data::{parse_qsl, unquote_plus};
use crate::auth::webapp::RequestAuth;
use crate::error::{ApiError, HttpError};
use crate::json::{self, JsonError};
use crate::validate::{self, Cx, ErrorItem, LocPart, Validate, ValidateFields};

const BODY_PARSE_ERROR: &str = "There was an error parsing the body";

const MIB: usize = 1024 * 1024;

/// Above every image cap (10 MB), so a slightly larger picture still gets its own message.
pub(crate) const DEFAULT_BODY_LIMIT: usize = 16 * MIB;
/// The panel sends its events in batches and would lose a refused one.
pub(crate) const WEBHOOK_BODY_LIMIT: usize = 64 * MIB;

async fn read_body<S: Send + Sync>(request: Request, state: &S) -> Result<Bytes, ApiError> {
    Bytes::from_request(request, state).await.map_err(|err| {
        if err.status() == StatusCode::PAYLOAD_TOO_LARGE {
            return HttpError::status(413).into();
        }
        ApiError::internal(anyhow::anyhow!("cannot read request body: {err}"))
    })
}

fn content_type(headers: &HeaderMap) -> Option<String> {
    headers
        .get(header::CONTENT_TYPE)
        .map(|value| String::from_utf8_lossy(value.as_bytes()).into_owned())
}

fn media_type(value: &str) -> (String, String) {
    let essence = value.split(';').next().unwrap_or("").trim().to_ascii_lowercase();
    match essence.split_once('/') {
        Some((main, sub)) if !main.is_empty() && !sub.is_empty() => (main.to_string(), sub.to_string()),
        _ => ("text".into(), "plain".into()),
    }
}

enum BodyInput {
    Empty,
    Json(Value),
    Raw(Bytes),
}

fn decode_body(headers: &HeaderMap, bytes: Bytes) -> Result<BodyInput, ApiError> {
    if bytes.is_empty() {
        return Ok(BodyInput::Empty);
    }
    let Some(content_type) = content_type(headers) else {
        return Ok(BodyInput::Raw(bytes));
    };
    let (main, sub) = media_type(&content_type);
    if main != "application" || !(sub == "json" || sub.ends_with("+json")) {
        return Ok(BodyInput::Raw(bytes));
    }
    match json::loads(&bytes) {
        Ok(value) => Ok(BodyInput::Json(value)),
        Err(JsonError::Decode { msg, pos, .. }) => Err(ApiError::Validation(vec![
            ErrorItem::new(
                "json_invalid",
                vec![LocPart::from("body"), LocPart::Index(pos as i64)],
                "JSON decode error",
                json!({}),
            )
            .with_ctx(json!({ "error": msg })),
        ])),
        Err(JsonError::Unicode(_)) => Err(HttpError::new(400, BODY_PARSE_ERROR).into()),
        Err(err @ JsonError::NonFinite) => Err(ApiError::internal(err)),
    }
}

pub struct Body<T>(pub T);

impl<T: Validate, S: Send + Sync> FromRequest<S> for Body<T> {
    type Rejection = ApiError;

    async fn from_request(request: Request, state: &S) -> Result<Self, Self::Rejection> {
        let headers = request.headers().clone();
        let bytes = read_body(request, state).await?;
        let value = match decode_body(&headers, bytes)? {
            BodyInput::Empty | BodyInput::Json(Value::Null) => {
                return Err(ApiError::Validation(vec![ErrorItem::missing(vec![
                    LocPart::from("body"),
                ])]));
            }
            BodyInput::Json(value) => value,
            BodyInput::Raw(bytes) => match String::from_utf8(bytes.to_vec()) {
                Ok(text) => Value::String(text),
                Err(_) => {
                    return Err(ApiError::internal(anyhow::anyhow!(
                        "request body is not valid UTF-8"
                    )));
                }
            },
        };
        validate::run::<T>(&value, Cx::body())
            .map(Body)
            .map_err(ApiError::Validation)
    }
}

#[derive(Debug, Clone, Default)]
pub struct RawQuery(pub Vec<(String, String)>);

impl RawQuery {
    pub fn get(&self, key: &str) -> Option<&str> {
        self.0
            .iter()
            .rev()
            .find(|(name, _)| name == key)
            .map(|(_, value)| value.as_str())
    }

    pub fn to_map(&self) -> indexmap::IndexMap<String, String> {
        let mut map = indexmap::IndexMap::new();
        for (key, value) in &self.0 {
            map.insert(key.clone(), value.clone());
        }
        map
    }
}

impl<S: Send + Sync> FromRequestParts<S> for RawQuery {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, _: &S) -> Result<Self, Self::Rejection> {
        Ok(Self(parse_qsl(parts.uri.query().unwrap_or(""), true)))
    }
}

fn pairs_object(pairs: impl IntoIterator<Item = (String, String)>) -> Map<String, Value> {
    let mut object = Map::new();
    for (key, value) in pairs {
        object.insert(key, Value::String(value));
    }
    object
}

#[derive(Debug, Clone, Default)]
pub struct PathParams(pub Vec<(String, String)>);

impl PathParams {
    pub fn get(&self, key: &str) -> Option<&str> {
        self.0
            .iter()
            .find(|(name, _)| name == key)
            .map(|(_, value)| value.as_str())
    }
}

impl<S: Send + Sync> FromRequestParts<S> for PathParams {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, _: &S) -> Result<Self, Self::Rejection> {
        Ok(parts.extensions.get::<Self>().cloned().unwrap_or_default())
    }
}

pub struct Path<T>(pub T);

impl<T: ValidateFields, S: Send + Sync> FromRequestParts<S> for Path<T> {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, Self::Rejection> {
        let params = PathParams::from_request_parts(parts, state).await?;
        let object = pairs_object(params.0);
        let mut cx = Cx::params("path");
        match T::validate_fields(&object, &mut cx) {
            Some(value) if !cx.has_errors() => Ok(Self(value)),
            _ => Err(ApiError::Validation(cx.into_errors())),
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct UploadFile {
    pub filename: Option<String>,
    pub content_type: Option<String>,
    pub data: Bytes,
}

impl UploadFile {
    pub fn size(&self) -> usize {
        self.data.len()
    }
}

const FILE_MARKER: &str = "\u{0}upload";

fn file_marker(index: usize) -> Value {
    json!({ FILE_MARKER: index })
}

fn marker_index(value: &Value) -> Option<usize> {
    let object = value.as_object()?;
    if object.len() != 1 {
        return None;
    }
    object.get(FILE_MARKER)?.as_u64().map(|index| index as usize)
}

impl Validate for UploadFile {
    fn validate(value: &Value, cx: &mut Cx) -> Option<Self> {
        if let Some(file) = marker_index(value).and_then(|index| cx.take_file(index)) {
            return Some(file);
        }
        let received = match value {
            Value::String(_) => "<class 'str'>",
            Value::Bool(_) => "<class 'bool'>",
            Value::Number(number) if number.is_f64() => "<class 'float'>",
            Value::Number(_) => "<class 'int'>",
            Value::Array(_) => "<class 'list'>",
            Value::Object(_) => "<class 'dict'>",
            Value::Null => "<class 'NoneType'>",
        };
        cx.error(
            "value_error",
            format!("Value error, Expected UploadFile, received: {received}"),
            value,
            Some(json!({ "error": {} })),
        );
        None
    }
}

#[derive(Debug, Clone, Default)]
pub struct FormData {
    pub fields: Vec<(String, FormValue)>,
}

#[derive(Debug, Clone)]
pub enum FormValue {
    Text(String),
    File(UploadFile),
}

impl FormData {
    pub fn parse(headers: &HeaderMap, body: &Bytes) -> Result<Self, HttpError> {
        let Some(content_type) = content_type(headers) else {
            return Ok(Self::default());
        };
        let (main, sub) = media_type(&content_type);
        match (main.as_str(), sub.as_str()) {
            ("multipart", "form-data") => parse_multipart(&content_type, body),
            ("application", "x-www-form-urlencoded") => Ok(Self {
                fields: form_urlencoded_pairs(body)
                    .into_iter()
                    .map(|(name, value)| (name, FormValue::Text(value)))
                    .collect(),
            }),
            _ => Ok(Self::default()),
        }
    }
}

impl<S: Send + Sync> FromRequest<S> for FormData {
    type Rejection = ApiError;

    async fn from_request(request: Request, state: &S) -> Result<Self, Self::Rejection> {
        let headers = request.headers().clone();
        let bytes = read_body(request, state).await?;
        Ok(Self::parse(&headers, &bytes)?)
    }
}

fn form_urlencoded_pairs(body: &[u8]) -> Vec<(String, String)> {
    let text = String::from_utf8_lossy(body);
    text.split('&')
        .filter(|field| !field.is_empty())
        .map(|field| {
            let (name, value) = field.split_once('=').unwrap_or((field, ""));
            (unquote_plus(name), unquote_plus(value))
        })
        .collect()
}

fn header_param(value: &str, key: &str) -> Option<String> {
    for part in value.split(';').skip(1) {
        let Some((name, raw)) = part.split_once('=') else {
            continue;
        };
        if !name.trim().eq_ignore_ascii_case(key) {
            continue;
        }
        let raw = raw.trim();
        let unquoted = raw
            .strip_prefix('"')
            .and_then(|inner| inner.strip_suffix('"'))
            .map(|inner| inner.replace("\\\"", "\"").replace("\\\\", "\\"))
            .unwrap_or_else(|| raw.to_string());
        return Some(unquoted);
    }
    None
}

fn find(haystack: &[u8], needle: &[u8], from: usize) -> Option<usize> {
    if needle.is_empty() || from > haystack.len() {
        return None;
    }
    haystack[from..]
        .windows(needle.len())
        .position(|window| window == needle)
        .map(|index| index + from)
}

fn parse_multipart(content_type: &str, body: &Bytes) -> Result<FormData, HttpError> {
    let boundary = header_param(content_type, "boundary")
        .filter(|boundary| !boundary.is_empty())
        .ok_or_else(|| HttpError::new(400, "Missing boundary in multipart."))?;
    let delimiter = format!("--{boundary}").into_bytes();
    let mut fields = Vec::new();
    let Some(mut cursor) = find(body, &delimiter, 0) else {
        return Ok(FormData { fields });
    };
    loop {
        cursor += delimiter.len();
        if body[cursor..].starts_with(b"--") {
            break;
        }
        if body[cursor..].starts_with(b"\r\n") {
            cursor += 2;
        }
        let header_end =
            find(body, b"\r\n\r\n", cursor).ok_or_else(|| HttpError::new(400, BODY_PARSE_ERROR))?;
        let raw_headers = String::from_utf8_lossy(&body[cursor..header_end]).into_owned();
        let content_start = header_end + 4;
        let mut closing = delimiter.clone();
        closing.splice(0..0, b"\r\n".iter().copied());
        let next =
            find(body, &closing, content_start).ok_or_else(|| HttpError::new(400, BODY_PARSE_ERROR))?;
        let content = body.slice(content_start..next);

        let mut disposition = None;
        let mut part_type = None;
        for line in raw_headers.split("\r\n") {
            let Some((name, value)) = line.split_once(':') else {
                continue;
            };
            match name.trim().to_ascii_lowercase().as_str() {
                "content-disposition" => disposition = Some(value.trim().to_string()),
                "content-type" => part_type = Some(value.trim().to_string()),
                _ => {}
            }
        }
        let disposition = disposition
            .ok_or_else(|| HttpError::new(400, "Missing Content-Disposition header in multipart."))?;
        let name = header_param(&disposition, "name").unwrap_or_default();
        match header_param(&disposition, "filename") {
            Some(filename) => fields.push((
                name,
                FormValue::File(UploadFile {
                    filename: Some(filename),
                    content_type: part_type,
                    data: content,
                }),
            )),
            None => fields.push((
                name,
                FormValue::Text(String::from_utf8_lossy(&content).into_owned()),
            )),
        }
        cursor = next + 2;
    }
    Ok(FormData { fields })
}

pub struct Form<T>(pub T);

impl<T: ValidateFields, S: Send + Sync> FromRequest<S> for Form<T> {
    type Rejection = ApiError;

    async fn from_request(request: Request, state: &S) -> Result<Self, Self::Rejection> {
        let form = FormData::from_request(request, state).await?;
        let mut object = Map::new();
        let mut files = Vec::new();
        for (name, value) in form.fields {
            match value {
                FormValue::Text(text) if text.is_empty() => {
                    object.remove(&name);
                }
                FormValue::Text(text) => {
                    object.insert(name, Value::String(text));
                }
                FormValue::File(file) => {
                    object.insert(name, file_marker(files.len()));
                    files.push(file);
                }
            }
        }
        let mut cx = Cx::params("body").with_files(files);
        match T::validate_fields(&object, &mut cx) {
            Some(value) if !cx.has_errors() => Ok(Self(value)),
            _ => Err(ApiError::Validation(cx.into_errors())),
        }
    }
}

fn client_host(parts: &Parts) -> Option<String> {
    let peer = parts.extensions.get::<ConnectInfo<SocketAddr>>()?.0.ip();
    let peer = peer.to_canonical().to_string();
    let trusted = trusted_proxies();
    if !trusted.contains(&peer) {
        return Some(peer);
    }
    let values: Vec<String> = parts
        .headers
        .get_all("x-forwarded-for")
        .iter()
        .map(|value| value.as_bytes().iter().map(|b| *b as char).collect())
        .collect();
    if values.is_empty() {
        return Some(peer);
    }
    let joined = values.join(", ");
    let hops: Vec<&str> = joined.split(',').map(str::trim).collect();
    let pick = if trusted.always {
        hops[0]
    } else {
        hops.iter()
            .rev()
            .map(|hop| strip_port(hop))
            .find(|host| !trusted.contains(host))
            .unwrap_or_else(|| strip_port(hops[0]))
    };
    let host = strip_port(pick);
    if host.is_empty() {
        Some(peer)
    } else {
        Some(host.to_string())
    }
}

fn strip_port(hop: &str) -> &str {
    if let Some(rest) = hop.strip_prefix('[') {
        return rest.split(']').next().unwrap_or(rest);
    }
    match hop.matches(':').count() {
        1 => hop.split(':').next().unwrap_or(hop),
        _ => hop,
    }
}

struct TrustedProxies {
    always: bool,
    hosts: Vec<IpAddr>,
    networks: Vec<(IpAddr, u8)>,
    literals: Vec<String>,
}

impl TrustedProxies {
    fn contains(&self, host: &str) -> bool {
        if self.always {
            return true;
        }
        if host.is_empty() {
            return false;
        }
        match host.parse::<IpAddr>() {
            Ok(ip) => {
                self.hosts.contains(&ip)
                    || self
                        .networks
                        .iter()
                        .any(|(net, bits)| in_network(ip, *net, *bits))
            }
            Err(_) => self.literals.iter().any(|literal| literal == host),
        }
    }
}

fn in_network(ip: IpAddr, net: IpAddr, bits: u8) -> bool {
    match (ip, net) {
        (IpAddr::V4(ip), IpAddr::V4(net)) => {
            let mask = if bits == 0 {
                0
            } else {
                u32::MAX << (32 - u32::from(bits.min(32)))
            };
            u32::from(ip) & mask == u32::from(net) & mask
        }
        (IpAddr::V6(ip), IpAddr::V6(net)) => {
            let mask = if bits == 0 {
                0
            } else {
                u128::MAX << (128 - u32::from(bits.min(128)))
            };
            u128::from(ip) & mask == u128::from(net) & mask
        }
        _ => false,
    }
}

fn trusted_proxies() -> &'static TrustedProxies {
    static TRUSTED: OnceLock<TrustedProxies> = OnceLock::new();
    TRUSTED.get_or_init(|| {
        let raw = std::env::var("FORWARDED_ALLOW_IPS").unwrap_or_else(|_| "127.0.0.1,::1".into());
        let mut trusted = TrustedProxies {
            always: raw.trim() == "*",
            hosts: Vec::new(),
            networks: Vec::new(),
            literals: Vec::new(),
        };
        for entry in raw.split(',').map(str::trim).filter(|entry| !entry.is_empty()) {
            if let Ok(ip) = entry.parse::<IpAddr>() {
                trusted.hosts.push(ip);
            } else if let Some((net, bits)) = entry.split_once('/')
                && let (Ok(net), Ok(bits)) = (net.parse::<IpAddr>(), bits.parse::<u8>())
            {
                trusted.networks.push((net, bits));
            } else {
                trusted.literals.push(entry.to_string());
            }
        }
        trusted
    })
}

#[derive(Clone)]
pub struct Caller {
    pub auth: Arc<RequestAuth>,
    pub headers: HeaderMap,
    pub host: Option<String>,
}

impl Caller {
    pub fn client_ip(&self, default: &str) -> String {
        let forwarded = self
            .headers
            .get("x-forwarded-for")
            .map(|value| String::from_utf8_lossy(value.as_bytes()).into_owned())
            .unwrap_or_default();
        let first = forwarded.split(',').next().unwrap_or("").trim().to_string();
        let chosen = if !first.is_empty() {
            first
        } else {
            self.host
                .clone()
                .filter(|host| !host.is_empty())
                .unwrap_or_else(|| default.to_string())
        };
        chosen.chars().take(64).collect()
    }
}

impl<S: Send + Sync> FromRequestParts<S> for Caller {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, _: &S) -> Result<Self, Self::Rejection> {
        Ok(Self {
            auth: parts
                .extensions
                .get::<Arc<RequestAuth>>()
                .cloned()
                .unwrap_or_default(),
            headers: parts.headers.clone(),
            host: client_host(parts),
        })
    }
}
