pub const PANEL_STEP: &str = "panel";
pub const SEND2ALL_STEP: &str = "Send2all";
pub const FORWARD2ALL_STEP: &str = "Forward2all";
pub const SENDING_IN_PROGRESS_STEP: &str = "SendingInProgress";
pub const BROADCAST_CONFIRM_STEP: &str = "BroadcastConfirm";
pub const BROADCAST_SETTINGS_STEP: &str = "BroadcastSettings";

pub const SEND_TO_ALL_FILTER_STEPS: [&str; 6] = [
    SEND2ALL_STEP,
    SENDING_IN_PROGRESS_STEP,
    FORWARD2ALL_STEP,
    PANEL_STEP,
    BROADCAST_CONFIRM_STEP,
    BROADCAST_SETTINGS_STEP,
];

pub const ALBUM_COLLECT_STEPS: [&str; 2] = [SEND2ALL_STEP, FORWARD2ALL_STEP];

pub const CANCEL_BACK_STEPS: [&str; 4] = [
    SEND2ALL_STEP,
    FORWARD2ALL_STEP,
    BROADCAST_CONFIRM_STEP,
    BROADCAST_SETTINGS_STEP,
];

pub fn step_in(step: Option<&str>, steps: &[&str]) -> bool {
    step.is_some_and(|step| steps.contains(&step))
}
