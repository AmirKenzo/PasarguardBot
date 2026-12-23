use grammers_client::client::UpdateStream;
use grammers_mtsender::UpdatesConfiguration;
use grammers_session::Session as _;
use grammers_session::types::{UpdateState, UpdatesState};
use grammers_tl_types as tl;

use crate::client::TelegramClient;
use crate::error::TgError;

impl TelegramClient {
    pub async fn start_updates(&self) -> Result<UpdateStream, TgError> {
        let updates = self
            .take_updates()
            .ok_or_else(|| TgError::Invalid("updates are already being consumed".into()))?;
        let tl::enums::updates::State::State(state) =
            self.invoke(tl::functions::updates::GetState {}).await?;
        self.session()
            .set_update_state(UpdateState::All(UpdatesState {
                pts: state.pts,
                qts: state.qts,
                date: state.date,
                seq: state.seq,
                channels: Vec::new(),
            }))
            .await
            .map_err(|e| TgError::Session(e.to_string()))?;
        self.raw()
            .stream_updates(updates, UpdatesConfiguration { catch_up: true })
            .await
            .map_err(|e| TgError::Session(e.to_string()))
    }
}
