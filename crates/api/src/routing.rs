use std::convert::Infallible;
use std::sync::Arc;

use axum::extract::{Request, State};
use axum::handler::Handler;
use axum::http::Method;
use axum::response::{IntoResponse, Response};
use axum::routing::{MethodFilter, MethodRouter, on};
use regex::Regex;
use tower::ServiceExt;
use tracing::Instrument;

use crate::error::{HttpError, internal_error_response};
use crate::extract::PathParams;
use crate::files::StaticFiles;
use crate::state::ApiState;

enum Endpoint {
    Route {
        method: Method,
        handler: Box<MethodRouter<ApiState>>,
    },
    Mount(StaticFiles),
}

struct Entry {
    path: String,
    endpoint: Endpoint,
}

#[derive(Default)]
#[must_use]
pub struct Router {
    entries: Vec<Entry>,
}

fn method_filter(method: &Method) -> MethodFilter {
    match *method {
        Method::GET => MethodFilter::GET,
        Method::POST => MethodFilter::POST,
        Method::PUT => MethodFilter::PUT,
        Method::PATCH => MethodFilter::PATCH,
        Method::DELETE => MethodFilter::DELETE,
        Method::HEAD => MethodFilter::HEAD,
        Method::OPTIONS => MethodFilter::OPTIONS,
        _ => MethodFilter::TRACE,
    }
}

impl Router {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn route<H, T>(mut self, method: Method, path: &str, handler: H) -> Self
    where
        H: Handler<T, ApiState>,
        T: 'static,
    {
        let filter = method_filter(&method);
        self.entries.push(Entry {
            path: path.to_string(),
            endpoint: Endpoint::Route {
                method,
                handler: Box::new(on(filter, handler)),
            },
        });
        self
    }

    pub fn get<H: Handler<T, ApiState>, T: 'static>(self, path: &str, handler: H) -> Self {
        self.route(Method::GET, path, handler)
    }

    pub fn post<H: Handler<T, ApiState>, T: 'static>(self, path: &str, handler: H) -> Self {
        self.route(Method::POST, path, handler)
    }

    pub fn include(self, other: Router) -> Self {
        self.include_at("", other)
    }

    pub fn include_at(mut self, prefix: &str, other: Router) -> Self {
        for mut entry in other.entries {
            entry.path = format!("{prefix}{}", entry.path);
            self.entries.push(entry);
        }
        self
    }

    pub(crate) fn mount(mut self, prefix: &str, files: StaticFiles) -> Self {
        self.entries.push(Entry {
            path: prefix.trim_end_matches('/').to_string(),
            endpoint: Endpoint::Mount(files),
        });
        self
    }

    pub(crate) fn compile(self, state: &ApiState) -> Table {
        let routes = self
            .entries
            .into_iter()
            .map(|entry| match entry.endpoint {
                Endpoint::Route { method, handler } => {
                    let (regex, names) = compile_path(&entry.path);
                    Compiled {
                        regex,
                        names,
                        target: Target::Route {
                            method,
                            handler: Box::new(handler.with_state(state.clone())),
                        },
                    }
                }
                Endpoint::Mount(files) => {
                    let (regex, names) = compile_path(&format!("{}/{{path:path}}", entry.path));
                    Compiled {
                        regex,
                        names,
                        target: Target::Mount(files),
                    }
                }
            })
            .collect();
        Table { routes }
    }
}

fn compile_path(path: &str) -> (Regex, Vec<String>) {
    let param = Regex::new(r"\{([a-zA-Z_][a-zA-Z0-9_]*)(:[a-zA-Z_][a-zA-Z0-9_]*)?\}")
        .expect("valid parameter pattern");
    let mut pattern = String::from("^");
    let mut names = Vec::new();
    let mut last = 0;
    for captures in param.captures_iter(path) {
        let whole = captures.get(0).expect("whole match");
        pattern.push_str(&regex::escape(&path[last..whole.start()]));
        let name = captures[1].to_string();
        let convertor = captures.get(2).map_or("str", |m| &m.as_str()[1..]);
        let class = match convertor {
            "path" => ".*",
            "int" => "[0-9]+",
            "float" => r"[0-9]+(?:\.[0-9]+)?",
            "uuid" => "[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}",
            _ => "[^/]+",
        };
        pattern.push_str(&format!("(?P<{name}>{class})"));
        names.push(name);
        last = whole.end();
    }
    pattern.push_str(&regex::escape(&path[last..]));
    pattern.push('$');
    (Regex::new(&pattern).expect("valid route path"), names)
}

enum Target {
    Route {
        method: Method,
        handler: Box<MethodRouter<(), Infallible>>,
    },
    Mount(StaticFiles),
}

struct Compiled {
    regex: Regex,
    names: Vec<String>,
    target: Target,
}

pub(crate) struct Table {
    routes: Vec<Compiled>,
}

pub fn decoded_path(raw: &str) -> String {
    percent_encoding::percent_decode_str(raw)
        .decode_utf8_lossy()
        .into_owned()
}

pub(crate) async fn dispatch(State(table): State<Arc<Table>>, mut request: Request) -> Response {
    let path = decoded_path(request.uri().path());
    let method = request.method().clone();
    let mut partial: Option<&Method> = None;
    for route in &table.routes {
        let Some(captures) = route.regex.captures(&path) else {
            continue;
        };
        match &route.target {
            Target::Mount(files) => {
                let rest = captures.name("path").map_or("", |m| m.as_str());
                let route_path = format!("/{rest}");
                return files.serve(&route_path, &method, request.headers()).await;
            }
            Target::Route {
                method: allowed,
                handler,
            } => {
                if *allowed != method {
                    partial.get_or_insert(allowed);
                    continue;
                }
                let params = route
                    .names
                    .iter()
                    .map(|name| {
                        let value = captures.name(name).map_or("", |m| m.as_str());
                        (name.clone(), value.to_string())
                    })
                    .collect();
                request.extensions_mut().insert(PathParams(params));
                let response = (**handler).clone().oneshot(request);
                if method == Method::GET || method == Method::HEAD {
                    return response.await.unwrap_or_else(|never| match never {});
                }
                // A dropped connection drops this future; the task still runs to the end, so a
                // client that leaves cannot stop a payment between the debit and the delivery.
                return match tokio::spawn(response.in_current_span()).await {
                    Ok(response) => response.unwrap_or_else(|never| match never {}),
                    Err(err) => internal_error_response(&anyhow::anyhow!("request handler failed: {err}")),
                };
            }
        }
    }
    match partial {
        Some(allowed) => HttpError::status(405)
            .header("allow", allowed.as_str())
            .into_response(),
        None => HttpError::status(404).into_response(),
    }
}
