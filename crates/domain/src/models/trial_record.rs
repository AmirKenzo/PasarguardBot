use crate::db::ColKind;

// One row per free trial given. It stays after the trial's service is removed, so trials can be counted.
model! {
    TrialRecord => "trial_records", pk = ["service_code"] {
        service_code: i64 = "service_code", ColKind::Int;
        user_id: i64 = "user_id", ColKind::Int;
        panel_code: Option<i64> = "panel_code", ColKind::Int;
        data_limit: Option<i64> = "data_limit", ColKind::Int;
        started_at: i64 = "started_at", ColKind::Int;
        ended_at: Option<i64> = "ended_at", ColKind::Int;
        ended_by: Option<String> = "ended_by", ColKind::Text;
        used_bytes: Option<i64> = "used_bytes", ColKind::Int;
    }
}
