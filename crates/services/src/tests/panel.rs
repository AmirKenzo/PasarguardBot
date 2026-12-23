use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard};

use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Fault {
    Status(u16),
    Unreached,
    AnswerLost,
    Slow,
}

#[derive(Default)]
pub struct State {
    pub users: BTreeMap<i64, Value>,
    pub admins: BTreeMap<i64, Value>,
    pub calls: Vec<String>,
    pub bulk_owner: bool,
    faults: Vec<(&'static str, Fault)>,
    last_id: i64,
}

#[derive(Clone)]
pub struct MockPanel {
    pub url: String,
    state: Arc<Mutex<State>>,
}

impl MockPanel {
    pub async fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let panel = Self {
            url: format!("http://{}", listener.local_addr().unwrap()),
            state: Arc::default(),
        };
        let server = panel.clone();
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let server = server.clone();
                tokio::spawn(async move { server.serve(stream).await });
            }
        });
        panel
    }

    pub fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|poison| poison.into_inner())
    }

    pub fn fail(&self, call: &'static str, fault: Fault) {
        self.state().faults.push((call, fault));
    }

    pub fn reset_faults(&self) {
        self.state().faults.clear();
    }

    pub fn reset(&self) {
        let last_id = self.state().last_id;
        *self.state() = State {
            last_id,
            ..State::default()
        };
    }

    pub fn user(&self, username: &str) -> Option<Value> {
        let state = self.state();
        state
            .users
            .values()
            .find(|user| user["username"] == username)
            .cloned()
    }

    pub fn admin(&self, username: &str) -> Option<Value> {
        let state = self.state();
        state
            .admins
            .values()
            .find(|admin| admin["username"] == username)
            .cloned()
    }

    pub fn count(&self, call: &str) -> usize {
        self.state()
            .calls
            .iter()
            .filter(|made| made.starts_with(call))
            .count()
    }

    async fn serve(&self, mut stream: TcpStream) {
        let Some((method, target, body)) = read_request(&mut stream).await else {
            return;
        };
        let call = format!("{method} {target}");
        let fault = {
            let mut state = self.state();
            state.calls.push(call.clone());
            let found = state.faults.iter().find(|(prefix, _)| call.starts_with(prefix));
            found.map(|(_, fault)| *fault)
        };
        let (status, answer) = match fault {
            Some(Fault::Unreached) => return,
            Some(Fault::Status(status)) => (status, json!({"detail": "refused"})),
            Some(Fault::AnswerLost) => {
                self.state().handle(&method, &target, body);
                return;
            }
            Some(Fault::Slow) => {
                tokio::time::sleep(std::time::Duration::from_millis(400)).await;
                self.state().handle(&method, &target, body)
            }
            None => self.state().handle(&method, &target, body),
        };
        let body = if status == 204 {
            String::new()
        } else {
            answer.to_string()
        };
        let head = format!(
            "HTTP/1.1 {status} X\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
            body.len()
        );
        let _ = stream.write_all(format!("{head}{body}").as_bytes()).await;
        let _ = stream.shutdown().await;
    }
}

async fn read_request(stream: &mut TcpStream) -> Option<(String, String, Value)> {
    let mut data = Vec::new();
    let mut chunk = [0u8; 4096];
    let head_end = loop {
        if let Some(at) = data.windows(4).position(|part| part == b"\r\n\r\n") {
            break at + 4;
        }
        let read = stream.read(&mut chunk).await.ok().filter(|read| *read > 0)?;
        data.extend_from_slice(&chunk[..read]);
    };
    let head = String::from_utf8_lossy(&data[..head_end]).to_string();
    let length = head
        .lines()
        .filter_map(|line| line.split_once(':'))
        .find(|(name, _)| name.eq_ignore_ascii_case("content-length"))
        .map_or(0, |(_, value)| value.trim().parse::<usize>().unwrap());
    while data.len() < head_end + length {
        let read = stream.read(&mut chunk).await.ok().filter(|read| *read > 0)?;
        data.extend_from_slice(&chunk[..read]);
    }
    let mut first = head.lines().next()?.split(' ');
    let (method, target) = (first.next()?.to_string(), first.next()?.to_string());
    let body = serde_json::from_slice(&data[head_end..]).unwrap_or(Value::Null);
    Some((method, target, body))
}

fn merge(row: &mut Value, changes: &Value) {
    for (key, value) in changes.as_object().into_iter().flatten() {
        row[key] = value.clone();
    }
    if row["expire"] == 0 {
        row["expire"] = Value::Null;
    }
}

fn last_number(path: &str) -> i64 {
    let digits = path.split('/').filter_map(|part| part.parse().ok());
    digits.max().unwrap_or_default()
}

fn found(row: Option<Value>) -> (u16, Value) {
    row.map_or((404, json!({"detail": "not found"})), |row| (200, row))
}

impl State {
    fn handle(&mut self, method: &str, target: &str, body: Value) -> (u16, Value) {
        let (path, query) = target.split_once('?').unwrap_or((target, ""));
        let id = last_number(path);
        match (method, path) {
            ("GET", "/api/groups") => (200, json!({"groups": [{"id": 1, "name": "main"}], "total": 1})),
            ("GET", "/api/users") => {
                let users: Vec<&Value> = self.users.values().collect();
                (200, json!({"total": users.len(), "users": users}))
            }
            ("GET", "/api/admin") if self.bulk_owner => {
                let role = json!({"id": 1, "name": "owner", "is_owner": true});
                (
                    200,
                    json!({"id": 1, "username": "owner", "is_disabled": false, "is_limited": false, "role": role}),
                )
            }
            ("POST", "/api/users/bulk/expire" | "/api/users/bulk/data_limit") => {
                let field = if path.ends_with("expire") {
                    "expire"
                } else {
                    "data_limit"
                };
                if body["dry_run"] != true {
                    for user in self.users.values_mut() {
                        if let Some(value) = user[field].as_i64().filter(|value| *value != 0) {
                            user[field] = json!(value + body["amount"].as_i64().unwrap());
                        }
                    }
                }
                (200, json!({}))
            }
            ("GET", "/api/admins") => {
                let asked = |admin: &&Value| {
                    query.split('&').any(|pair| {
                        let wanted = pair.split_once('=').map_or("", |(_, value)| value);
                        (pair.starts_with("id") && admin["id"] == last_number(wanted))
                            || (pair.starts_with("username") && admin["username"] == wanted)
                    })
                };
                let admins: Vec<&Value> = self.admins.values().filter(asked).collect();
                let count = admins.len();
                let answer = json!({
                    "admins": admins, "total": count, "active": count, "disabled": 0, "limited": 0,
                });
                (200, answer)
            }
            ("POST", "/api/user") => {
                if self
                    .users
                    .values()
                    .any(|user| user["username"] == body["username"])
                {
                    return (409, json!({"detail": "User already exists"}));
                }
                self.last_id += 1;
                let id = self.last_id;
                let mut user = json!({
                    "id": id, "status": "active", "used_traffic": 0,
                    "created_at": "2026-01-01T00:00:00Z", "subscription_url": format!("/sub/{id}"),
                });
                merge(&mut user, &body);
                self.users.insert(id, user.clone());
                (201, user)
            }
            ("POST", "/api/admin") => {
                self.last_id += 1;
                let id = self.last_id;
                let mut admin = json!({
                    "id": id, "is_disabled": false, "is_limited": false, "used_traffic": 0,
                });
                merge(&mut admin, &body);
                admin.as_object_mut().unwrap().remove("password");
                self.admins.insert(id, admin.clone());
                (201, admin)
            }
            ("GET", _) if path.starts_with("/api/user/by-username/") => {
                let name = path.rsplit('/').next().unwrap_or_default();
                found(self.users.values().find(|user| user["username"] == name).cloned())
            }
            (_, _) if path.starts_with("/api/user/by-id/") => {
                if method == "DELETE" {
                    return self
                        .users
                        .remove(&id)
                        .map_or((404, Value::Null), |_| (204, Value::Null));
                }
                let Some(user) = self.users.get_mut(&id) else {
                    return found(None);
                };
                if method == "PUT" {
                    merge(user, &body);
                } else if path.ends_with("/reset") {
                    user["used_traffic"] = json!(0);
                }
                (200, user.clone())
            }
            ("DELETE", _) if path.starts_with("/api/admin/by-id/") && !self.admins.contains_key(&id) => {
                (404, json!({"detail": "Admin not found"}))
            }
            ("DELETE", _) if path.ends_with("/users") => (200, json!({"detail": "done 0 users deleted"})),
            (_, _) if path.starts_with("/api/admin/by-id/") => {
                if method == "DELETE" {
                    return self
                        .admins
                        .remove(&id)
                        .map_or((404, Value::Null), |_| (204, Value::Null));
                }
                let Some(admin) = self.admins.get_mut(&id) else {
                    return found(None);
                };
                merge(admin, &body);
                (200, admin.clone())
            }
            _ => (404, json!({"detail": format!("no mock for {method} {path}")})),
        }
    }
}
