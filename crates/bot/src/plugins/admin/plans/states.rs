pub const PANEL_STEP: &str = "panel";

pub const ADD_PLAN_STEPS: [&str; 4] = ["addPlan_1", "addPlan_2", "addPlan_3", "addPlan_4"];
pub const EDIT_PLAN_STEPS: [&str; 4] = ["edit_price", "edit_storage", "edit_duration", "edit_ip_limit"];
pub const ICON_STEPS: [&str; 2] = ["duration_btn_set_icon", "plan_btn_set_icon"];
pub const BULK_UPDATE_STEP: &str = "bulk_update_plans";

pub const PANEL_LIMIT: usize = 20;

pub fn is_plan_input_step(step: &str) -> bool {
    ADD_PLAN_STEPS.contains(&step)
        || EDIT_PLAN_STEPS.contains(&step)
        || ICON_STEPS.contains(&step)
        || step == BULK_UPDATE_STEP
}
