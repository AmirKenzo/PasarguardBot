use std::collections::HashMap;
use std::fmt;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard};

use grammers_session::types::{ChannelState, DcOption, PeerId, PeerInfo, UpdateState, UpdatesState};
use grammers_session::{BoxFuture, Session, SessionData};
use serde::{Deserialize, Serialize};

#[derive(Debug)]
pub struct FileSessionError(String);

impl fmt::Display for FileSessionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for FileSessionError {}

#[derive(Serialize, Deserialize)]
struct Stored {
    version: u32,
    home_dc: i32,
    dc_options: Vec<DcOption>,
    peers: Vec<PeerInfo>,
    updates_state: UpdatesState,
}

struct State {
    home_dc: i32,
    dc_options: HashMap<i32, DcOption>,
    peers: HashMap<PeerId, PeerInfo>,
    updates_state: UpdatesState,
}

pub struct FileSession {
    path: PathBuf,
    state: Mutex<State>,
    peers_dirty: AtomicBool,
}

impl FileSession {
    pub fn open(path: impl AsRef<Path>) -> Result<Self, FileSessionError> {
        let path = path.as_ref().to_path_buf();
        let defaults = SessionData::default();
        let mut state = State {
            home_dc: defaults.home_dc,
            dc_options: defaults.dc_options,
            peers: HashMap::new(),
            updates_state: UpdatesState::default(),
        };
        match std::fs::read(&path).map(|bytes| serde_json::from_slice::<Stored>(&bytes)) {
            Ok(Err(e)) => tracing::warn!("the Telegram session is unreadable, signing in again: {e}"),
            Ok(Ok(stored)) => {
                state.home_dc = stored.home_dc;
                for dc in stored.dc_options {
                    state.dc_options.insert(dc.id, dc);
                }
                for peer in stored.peers {
                    state.peers.insert(peer.id(), peer);
                }
                state.updates_state = stored.updates_state;
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(FileSessionError(format!("cannot read session file: {e}"))),
        }
        Ok(Self {
            path,
            state: Mutex::new(state),
            peers_dirty: AtomicBool::new(false),
        })
    }

    fn lock(&self) -> Result<MutexGuard<'_, State>, FileSessionError> {
        self.state
            .lock()
            .map_err(|_| FileSessionError("session lock is poisoned".into()))
    }

    pub fn peer_info(&self, id: PeerId) -> Option<PeerInfo> {
        self.lock().ok()?.peers.get(&id).cloned()
    }

    pub fn self_user(&self) -> Option<PeerInfo> {
        let state = self.lock().ok()?;
        state
            .peers
            .values()
            .find(|p| {
                matches!(
                    p,
                    PeerInfo::User {
                        is_self: Some(true),
                        ..
                    }
                )
            })
            .cloned()
    }

    pub fn has_auth_key(&self) -> bool {
        self.lock().is_ok_and(|s| {
            s.dc_options
                .get(&s.home_dc)
                .is_some_and(|dc| dc.auth_key.is_some())
        })
    }

    pub fn insert_peer(&self, peer: PeerInfo) {
        if let Ok(mut state) = self.lock() {
            let changed = match state.peers.get_mut(&peer.id()) {
                Some(existing) => {
                    let before = existing.clone();
                    existing.extend_info(&peer);
                    *existing != before
                }
                None => {
                    state.peers.insert(peer.id(), peer);
                    true
                }
            };
            if changed {
                self.peers_dirty.store(true, Ordering::Relaxed);
            }
        }
    }

    pub fn flush(&self) -> Result<(), FileSessionError> {
        if self.peers_dirty.swap(false, Ordering::Relaxed)
            && let Err(e) = self.save()
        {
            self.peers_dirty.store(true, Ordering::Relaxed);
            return Err(e);
        }
        Ok(())
    }

    pub fn save(&self) -> Result<(), FileSessionError> {
        let bytes = {
            let state = self.lock()?;
            let mut dc_options: Vec<DcOption> = state.dc_options.values().cloned().collect();
            dc_options.sort_by_key(|dc| dc.id);
            let stored = Stored {
                version: 1,
                home_dc: state.home_dc,
                dc_options,
                peers: state.peers.values().cloned().collect(),
                updates_state: state.updates_state.clone(),
            };
            serde_json::to_vec(&stored).map_err(|e| FileSessionError(e.to_string()))?
        };
        write_atomic(&self.path, &bytes)
            .map_err(|e| FileSessionError(format!("cannot write session file: {e}")))
    }
}

fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension("tmp");
    {
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(&tmp)?;
        file.write_all(bytes)?;
        file.sync_all()?;
    }
    std::fs::rename(&tmp, path)
}

impl Session for FileSession {
    type Error = FileSessionError;

    fn home_dc_id(&self) -> Result<i32, Self::Error> {
        Ok(self.lock()?.home_dc)
    }

    fn set_home_dc_id(&self, dc_id: i32) -> BoxFuture<'_, Result<(), Self::Error>> {
        Box::pin(async move {
            self.lock()?.home_dc = dc_id;
            self.save()
        })
    }

    fn dc_option(&self, dc_id: i32) -> Result<Option<DcOption>, Self::Error> {
        Ok(self.lock()?.dc_options.get(&dc_id).cloned())
    }

    fn set_dc_option(&self, dc_option: &DcOption) -> BoxFuture<'_, Result<(), Self::Error>> {
        let dc_option = dc_option.clone();
        Box::pin(async move {
            let changed = {
                let mut state = self.lock()?;
                let changed = state.dc_options.get(&dc_option.id) != Some(&dc_option);
                state.dc_options.insert(dc_option.id, dc_option);
                changed
            };
            if changed { self.save() } else { Ok(()) }
        })
    }

    fn peer(&self, peer: PeerId) -> BoxFuture<'_, Result<Option<PeerInfo>, Self::Error>> {
        Box::pin(async move { Ok(self.lock()?.peers.get(&peer).cloned()) })
    }

    fn cache_peer(&self, peer: PeerInfo) -> BoxFuture<'_, Result<(), Self::Error>> {
        Box::pin(async move {
            self.insert_peer(peer);
            Ok(())
        })
    }

    fn updates_state(&self) -> BoxFuture<'_, Result<UpdatesState, Self::Error>> {
        Box::pin(async move { Ok(self.lock()?.updates_state.clone()) })
    }

    fn set_update_state(&self, update: UpdateState) -> BoxFuture<'_, Result<(), Self::Error>> {
        Box::pin(async move {
            let mut state = self.lock()?;
            match update {
                UpdateState::All(all) => state.updates_state = all,
                UpdateState::Primary { pts, date, seq } => {
                    state.updates_state.pts = pts;
                    state.updates_state.date = date;
                    state.updates_state.seq = seq;
                }
                UpdateState::Secondary { qts } => state.updates_state.qts = qts,
                UpdateState::Channel { id, pts } => {
                    state.updates_state.channels.retain(|c| c.id != id);
                    state.updates_state.channels.push(ChannelState { id, pts });
                }
            }
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn leaves_the_telethon_session_alone() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("sessions");
        std::fs::create_dir_all(&folder).unwrap();
        let telethon = ["pasarguardbot-77.session", "pasarguardbot-77.session-journal"];
        for name in telethon {
            std::fs::write(folder.join(name), "sqlite").unwrap();
        }
        let path = folder.join("pasarguardbot-77.json");
        FileSession::open(&path).unwrap().save().unwrap();
        assert!(!FileSession::open(&path).unwrap().has_auth_key());
        for name in telethon {
            assert_eq!(std::fs::read(folder.join(name)).unwrap(), b"sqlite");
        }
        assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 3);
    }

    #[test]
    fn creates_the_folder() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sessions/bot.json");
        FileSession::open(&path).unwrap().save().unwrap();
        assert!(path.is_file());
    }

    #[test]
    fn a_broken_file_means_a_new_login() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("bot.json");
        std::fs::write(&path, "{half").unwrap();
        assert!(!FileSession::open(&path).unwrap().has_auth_key());
    }
}
