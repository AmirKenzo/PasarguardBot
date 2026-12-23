use std::io::SeekFrom;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use axum::body::Body;
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use axum::response::{IntoResponse, Response};
use md5::{Digest, Md5};
use rand::RngCore;
use tokio::io::{AsyncReadExt, AsyncSeekExt};
use tokio_util::io::ReaderStream;

use crate::error::{HttpError, internal_error_response};
use crate::mime::guess_type;
use crate::response::{Reply, content_type_value};

const STREAM_CHUNK: usize = 256 * 1024;
/// Only for build files that carry a content hash in their name.
pub(crate) const IMMUTABLE: &str = "public, max-age=31536000, immutable";

struct Stat {
    size: u64,
    last_modified: String,
    etag: String,
}

fn stat_headers(metadata: &std::fs::Metadata) -> Stat {
    let modified = metadata
        .modified()
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .unwrap_or_default();
    let mtime = modified.as_secs() as f64 + f64::from(modified.subsec_nanos()) * 1e-9;
    let last_modified = httpdate::fmt_http_date(UNIX_EPOCH + std::time::Duration::from_secs(mtime as u64));
    let etag_base = format!("{}-{}", pgb_domain::pyfmt::float_repr(mtime), metadata.len());
    let etag = format!("\"{}\"", hex::encode(Md5::digest(etag_base.as_bytes())));
    Stat {
        size: metadata.len(),
        last_modified,
        etag,
    }
}

#[derive(Debug, Clone)]
pub struct FileResponse {
    path: PathBuf,
    status: u16,
    media_type: Option<String>,
    headers: Vec<(String, String)>,
    encoded: Option<(&'static str, PathBuf)>,
}

impl FileResponse {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self {
            path: path.into(),
            status: 200,
            media_type: None,
            headers: Vec::new(),
            encoded: None,
        }
    }

    pub fn media_type(mut self, media_type: &str) -> Self {
        self.media_type = Some(media_type.to_string());
        self
    }

    pub fn header(mut self, name: &str, value: &str) -> Self {
        self.headers.push((name.to_ascii_lowercase(), value.to_string()));
        self
    }

    pub async fn precompressed(mut self, request_headers: &HeaderMap) -> Self {
        let whole = !request_headers.contains_key(header::RANGE);
        let mut varies = false;
        for (encoding, extension) in [("br", ".br"), ("gzip", ".gz")] {
            let mut path = self.path.clone().into_os_string();
            path.push(extension);
            let exists = tokio::fs::metadata(&path)
                .await
                .is_ok_and(|metadata| metadata.is_file());
            if !exists {
                continue;
            }
            varies = true;
            if whole && accepts_encoding(request_headers, encoding) {
                self.encoded = Some((encoding, path.into()));
                break;
            }
        }
        if varies {
            self = self.header("vary", "Accept-Encoding");
        }
        self
    }

    fn served_path(&self) -> &Path {
        self.encoded.as_ref().map_or(&self.path, |(_, path)| path)
    }

    fn stat(&self, metadata: &std::fs::Metadata) -> Stat {
        let mut stat = stat_headers(metadata);
        if let Some((encoding, _)) = &self.encoded {
            stat.etag = format!("\"{}-{encoding}\"", stat.etag.trim_matches('"'));
        }
        stat
    }

    fn has_header(&self, name: &str) -> bool {
        self.headers.iter().any(|(key, _)| key == name)
    }

    fn base_headers(&self, stat: &Stat) -> Vec<(String, String)> {
        let mut headers = self.headers.clone();
        if !self.has_header("content-type") {
            let media_type = self.media_type.clone().unwrap_or_else(|| {
                guess_type(&self.path.to_string_lossy()).unwrap_or_else(|| "application/octet-stream".into())
            });
            headers.push(("content-type".into(), content_type_value(&media_type)));
        }
        let mut set_default = |name: &str, value: String| {
            if !headers.iter().any(|(key, _)| key == name) {
                headers.push((name.to_string(), value));
            }
        };
        if let Some((encoding, _)) = &self.encoded {
            set_default("content-encoding", (*encoding).into());
            set_default("accept-ranges", "none".into());
        }
        set_default("accept-ranges", "bytes".into());
        set_default("content-length", stat.size.to_string());
        set_default("last-modified", stat.last_modified.clone());
        set_default("etag", stat.etag.clone());
        headers
    }

    pub async fn respond(self, request_headers: &HeaderMap, method: &Method) -> Response {
        let metadata = match tokio::fs::metadata(self.served_path()).await {
            Ok(metadata) if metadata.is_file() => metadata,
            Ok(_) => {
                return internal_error_response(&anyhow::anyhow!(
                    "File at path {} is not a file.",
                    self.path.display()
                ));
            }
            Err(_) => {
                return internal_error_response(&anyhow::anyhow!(
                    "File at path {} does not exist.",
                    self.path.display()
                ));
            }
        };
        let stat = self.stat(&metadata);
        self.respond_with_stat(&stat, request_headers, method).await
    }

    async fn respond_with_stat(self, stat: &Stat, request_headers: &HeaderMap, method: &Method) -> Response {
        let headers = self.base_headers(stat);
        let header_only = method == Method::HEAD;
        let text = |name| {
            request_headers
                .get(name)
                .map(|value| String::from_utf8_lossy(value.as_bytes()).into_owned())
        };
        let range = text(header::RANGE);
        let if_range = text(header::IF_RANGE);
        let use_range = match (&range, &if_range) {
            (None, _) => false,
            (Some(_), None) => true,
            (Some(_), Some(if_range)) => {
                let value = |name: &str| headers.iter().find(|(key, _)| key == name).map(|(_, v)| v);
                Some(if_range) == value("last-modified") || Some(if_range) == value("etag")
            }
        };
        let content_type = headers
            .iter()
            .find(|(key, _)| key == "content-type")
            .map(|(_, value)| value.clone())
            .unwrap_or_default();

        if !use_range {
            let body = if header_only {
                Ok(Body::empty())
            } else {
                file_body(self.served_path(), 0, stat.size).await
            };
            return match body {
                Ok(body) => build(self.status, &headers, body),
                Err(err) => internal_error_response(&err.into()),
            };
        }

        let ranges = match parse_range_header(range.as_deref().unwrap_or(""), stat.size) {
            Ok(ranges) => ranges,
            Err(RangeError::Malformed(message)) => {
                return Reply::text(message).status(400).into_response();
            }
            Err(RangeError::NotSatisfiable) => {
                return Reply::text("")
                    .status(416)
                    .header("content-range", &format!("bytes */{}", stat.size))
                    .into_response();
            }
        };
        let mut headers = headers;
        if let [(start, end)] = ranges.as_slice() {
            set_header(
                &mut headers,
                "content-range",
                format!("bytes {start}-{}/{}", end - 1, stat.size),
            );
            set_header(&mut headers, "content-length", (end - start).to_string());
            let body = if header_only {
                Ok(Body::empty())
            } else {
                file_body(&self.path, *start, end - start).await
            };
            return match body {
                Ok(body) => build(206, &headers, body),
                Err(err) => internal_error_response(&err.into()),
            };
        }

        let data = if header_only {
            Vec::new()
        } else {
            match tokio::fs::read(&self.path).await {
                Ok(data) => data,
                Err(err) => return internal_error_response(&err.into()),
            }
        };
        let slice = |start: u64, end: u64| -> &[u8] { data.get(start as usize..end as usize).unwrap_or(&[]) };

        let mut boundary_bytes = [0u8; 13];
        rand::rng().fill_bytes(&mut boundary_bytes);
        let boundary = hex::encode(boundary_bytes);
        let part_header = |start: u64, end: u64| {
            format!(
                "--{boundary}\r\nContent-Type: {content_type}\r\nContent-Range: bytes {start}-{}/{}\r\n\r\n",
                end - 1,
                stat.size
            )
        };
        let length: u64 = ranges
            .iter()
            .map(|(start, end)| part_header(*start, *end).len() as u64 + (end - start) + 2)
            .sum::<u64>()
            + 4
            + boundary.len() as u64;
        set_header(
            &mut headers,
            "content-type",
            format!("multipart/byteranges; boundary={boundary}"),
        );
        set_header(&mut headers, "content-length", length.to_string());
        let mut body = Vec::new();
        if !header_only {
            for (start, end) in &ranges {
                body.extend_from_slice(part_header(*start, *end).as_bytes());
                body.extend_from_slice(slice(*start, *end));
                body.extend_from_slice(b"\r\n");
            }
            body.extend_from_slice(format!("--{boundary}--").as_bytes());
        }
        build(206, &headers, body.into())
    }
}

async fn file_body(path: &Path, start: u64, length: u64) -> std::io::Result<Body> {
    let mut file = tokio::fs::File::open(path).await?;
    if start > 0 {
        file.seek(SeekFrom::Start(start)).await?;
    }
    let mut part = file.take(length);
    if length > STREAM_CHUNK as u64 {
        return Ok(Body::from_stream(ReaderStream::with_capacity(part, STREAM_CHUNK)));
    }
    let mut data = Vec::with_capacity(length as usize);
    part.read_to_end(&mut data).await?;
    Ok(data.into())
}

fn set_header(headers: &mut Vec<(String, String)>, name: &str, value: String) {
    match headers.iter_mut().find(|(key, _)| key == name) {
        Some(entry) => entry.1 = value,
        None => headers.push((name.to_string(), value)),
    }
}

fn build(status: u16, headers: &[(String, String)], body: Body) -> Response {
    let mut builder = Response::builder().status(StatusCode::from_u16(status).unwrap_or(StatusCode::OK));
    for (name, value) in headers {
        if let Ok(value) = HeaderValue::from_str(value) {
            builder = builder.header(name.as_str(), value);
        }
    }
    builder
        .body(body)
        .unwrap_or_else(|err| internal_error_response(&err.into()))
}

enum RangeError {
    Malformed(&'static str),
    NotSatisfiable,
}

fn py_int(text: &str) -> Option<u64> {
    crate::auth::init_data::py_int(text).and_then(|value| u64::try_from(value).ok())
}

fn parse_range_header(value: &str, size: u64) -> Result<Vec<(u64, u64)>, RangeError> {
    let Some((units, ranges)) = value.split_once('=') else {
        return Err(RangeError::Malformed("Malformed range header."));
    };
    if !units.trim().eq_ignore_ascii_case("bytes") {
        return Err(RangeError::Malformed("Only support bytes range"));
    }
    let mut parsed = Vec::new();
    for part in ranges.split(',') {
        let part = part.trim();
        if part.is_empty() || part == "-" {
            continue;
        }
        let Some((start, end)) = part.split_once('-') else {
            continue;
        };
        let (start, end) = (start.trim(), end.trim());
        let range = if start.is_empty() {
            py_int(end).map(|suffix| (size.saturating_sub(suffix), size))
        } else {
            py_int(start).and_then(|first| {
                if end.is_empty() {
                    Some((first, size))
                } else {
                    py_int(end).map(|last| (first, if last < size { last + 1 } else { size }))
                }
            })
        };
        if let Some(range) = range {
            parsed.push(range);
        }
    }
    if parsed.is_empty() {
        return Err(RangeError::Malformed("Range header: range must be requested"));
    }
    if parsed.iter().any(|(start, _)| *start >= size) {
        return Err(RangeError::NotSatisfiable);
    }
    if parsed.iter().any(|(start, end)| start > end) {
        return Err(RangeError::Malformed("Range header: start must be less than end"));
    }
    if parsed.len() == 1 {
        return Ok(parsed);
    }
    parsed.sort_unstable();
    let mut merged: Vec<(u64, u64)> = vec![parsed[0]];
    for (start, end) in parsed.into_iter().skip(1) {
        let last = merged.last_mut().expect("non-empty");
        if start <= last.1 {
            last.1 = last.1.max(end);
        } else {
            merged.push((start, end));
        }
    }
    Ok(merged)
}

fn normpath(route_path: &str) -> String {
    let mut parts: Vec<&str> = Vec::new();
    for segment in route_path.split('/') {
        match segment {
            "" | "." => {}
            ".." => {
                if parts.last().is_some_and(|last| *last != "..") {
                    parts.pop();
                } else {
                    parts.push("..");
                }
            }
            other => parts.push(other),
        }
    }
    if parts.is_empty() {
        ".".into()
    } else {
        parts.join("/")
    }
}

#[derive(Debug, Clone)]
pub struct StaticFiles {
    directory: PathBuf,
}

impl StaticFiles {
    pub fn new(directory: impl Into<PathBuf>) -> Self {
        Self {
            directory: directory.into(),
        }
    }

    pub async fn serve(&self, route_path: &str, method: &Method, headers: &HeaderMap) -> Response {
        if method != Method::GET && method != Method::HEAD {
            return HttpError::status(405).into_response();
        }
        let relative = normpath(route_path);
        if relative.starts_with('/') || relative.starts_with('\\') || relative.contains('\0') {
            return HttpError::status(404).into_response();
        }
        let Ok(directory) = tokio::fs::canonicalize(&self.directory).await else {
            return HttpError::status(404).into_response();
        };
        let full = match tokio::fs::canonicalize(directory.join(&relative)).await {
            Ok(full) => full,
            Err(err) => {
                return match err.kind() {
                    std::io::ErrorKind::PermissionDenied => HttpError::status(401).into_response(),
                    _ => HttpError::status(404).into_response(),
                };
            }
        };
        if !full.starts_with(&directory) {
            return HttpError::status(404).into_response();
        }
        let file = FileResponse::new(full)
            .header("cache-control", IMMUTABLE)
            .precompressed(headers)
            .await;
        let metadata = match tokio::fs::metadata(file.served_path()).await {
            Ok(metadata) => metadata,
            Err(err) if err.kind() == std::io::ErrorKind::PermissionDenied => {
                return HttpError::status(401).into_response();
            }
            Err(_) => return HttpError::status(404).into_response(),
        };
        if !metadata.is_file() {
            return HttpError::status(404).into_response();
        }
        let stat = file.stat(&metadata);
        if is_not_modified(&stat, headers) {
            return not_modified(&stat, file.headers);
        }
        file.respond_with_stat(&stat, headers, method).await
    }
}

fn is_not_modified(stat: &Stat, headers: &HeaderMap) -> bool {
    if let Some(if_none_match) = headers
        .get(header::IF_NONE_MATCH)
        .map(|value| String::from_utf8_lossy(value.as_bytes()).into_owned())
        .filter(|value| !value.is_empty())
    {
        return if_none_match
            .split(',')
            .map(|tag| {
                let tag = tag.trim();
                tag.strip_prefix("W/").unwrap_or(tag)
            })
            .any(|tag| tag == stat.etag);
    }
    let Some(since) = headers
        .get(header::IF_MODIFIED_SINCE)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| httpdate::parse_http_date(value).ok())
    else {
        return false;
    };
    httpdate::parse_http_date(&stat.last_modified).is_ok_and(|modified| since >= modified)
}

fn not_modified(stat: &Stat, mut headers: Vec<(String, String)>) -> Response {
    headers.push(("etag".to_string(), stat.etag.clone()));
    build(304, &headers, Body::empty())
}

pub async fn file_inside(root: &Path, relative: &str) -> Option<PathBuf> {
    let root = tokio::fs::canonicalize(root).await.ok()?;
    let candidate = tokio::fs::canonicalize(root.join(relative)).await.ok()?;
    let metadata = tokio::fs::metadata(&candidate).await.ok()?;
    (metadata.is_file() && candidate != root && candidate.starts_with(&root)).then_some(candidate)
}

fn accepts_encoding(headers: &HeaderMap, encoding: &str) -> bool {
    headers
        .get_all(header::ACCEPT_ENCODING)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(','))
        .any(|item| {
            let (name, params) = item.split_once(';').unwrap_or((item, ""));
            let refused = params
                .trim()
                .strip_prefix("q=")
                .and_then(|quality| quality.trim().parse::<f32>().ok())
                .is_some_and(|quality| quality <= 0.0);
            name.trim().eq_ignore_ascii_case(encoding) && !refused
        })
}

#[cfg(test)]
mod tests {
    use axum::http::HeaderValue;

    use super::*;

    #[tokio::test]
    async fn compressed_copy_goes_only_to_clients_that_accept_it() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("app.js");
        std::fs::write(&path, "original").unwrap();
        std::fs::write(root.path().join("app.js.br"), "br").unwrap();
        for (accepted, encoding, body) in [("gzip, br", Some("br"), "br"), ("gzip, br;q=0", None, "original")]
        {
            let mut headers = HeaderMap::new();
            headers.insert(header::ACCEPT_ENCODING, HeaderValue::from_static(accepted));
            let file = FileResponse::new(path.clone()).precompressed(&headers).await;
            let response = file.respond(&headers, &Method::GET).await;
            let sent = response.headers().get(header::CONTENT_ENCODING);
            assert_eq!(sent.map(|value| value.to_str().unwrap()), encoding);
            assert_eq!(response.headers()[header::VARY], "Accept-Encoding");
            let bytes = axum::body::to_bytes(response.into_body(), 100).await.unwrap();
            assert_eq!(bytes, body);
        }
    }
}
