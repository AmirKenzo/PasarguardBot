use pgb_core::i18n::tr;
use pgb_services::theme::catalog::{legacy_app_start_params, legacy_apps};

pub const WELCOME_START_PARAMS: [&str; 1] = ["start"];

pub const DEPRECATED_START_PARAMS: [&str; 3] = ["kenzo", "home", "update"];

pub const MAIN_START_PARAMS: [&str; 4] = ["start", "free", "buy", "charge"];

pub type StartParamDoc = (String, (String, String));

fn app_display_name(key: &str) -> String {
    legacy_apps()
        .iter()
        .find(|app| app.key == key)
        .and_then(|app| app.display_name.clone())
        .unwrap_or_else(|| key.to_string())
}

fn app_start_params() -> Vec<StartParamDoc> {
    legacy_app_start_params()
        .iter()
        .map(|(key, param)| {
            let display = app_display_name(key);
            (
                param.clone(),
                (
                    format!("📦 {display}"),
                    tr("start_links.app_note", &[("app", &display)]),
                ),
            )
        })
        .collect()
}

pub fn get_app_start_param_order() -> Vec<String> {
    legacy_app_start_params()
        .iter()
        .map(|(_, param)| param.clone())
        .collect()
}

pub fn get_documented_start_params() -> Vec<StartParamDoc> {
    let mut merged: Vec<StartParamDoc> = MAIN_START_PARAMS
        .iter()
        .map(|param| {
            let label = tr(&format!("start_links.{param}"), &[]);
            let description = tr(&format!("start_links.{param}_note"), &[]);
            (param.to_string(), (label, description))
        })
        .collect();
    for (param, doc) in app_start_params() {
        match merged.iter_mut().find(|(existing, _)| *existing == param) {
            Some(entry) => entry.1 = doc,
            None => merged.push((param, doc)),
        }
    }
    merged
}

pub fn get_documented_param_order() -> Vec<String> {
    MAIN_START_PARAMS
        .iter()
        .map(|param| param.to_string())
        .chain(get_app_start_param_order())
        .collect()
}

pub fn find_app_key_by_start_param(param: Option<&str>) -> Option<String> {
    let param = param.filter(|param| !param.is_empty())?;
    legacy_app_start_params()
        .iter()
        .find(|(_, app_param)| app_param == param)
        .map(|(key, _)| key.clone())
}

pub fn is_welcome_start_param(param: Option<&str>) -> bool {
    let Some(param) = param.filter(|param| !param.is_empty()) else {
        return true;
    };
    let lowered = param.to_lowercase();
    WELCOME_START_PARAMS.contains(&lowered.as_str()) || DEPRECATED_START_PARAMS.contains(&lowered.as_str())
}

pub fn is_documented_start_param(param: Option<&str>) -> bool {
    param.is_some_and(|param| {
        !param.is_empty()
            && get_documented_start_params()
                .iter()
                .any(|(documented, _)| documented == param)
    })
}
