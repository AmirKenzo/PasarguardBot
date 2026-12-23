mod callbacks;
mod direct_pay;
mod ir_gateways;
mod keyboards;
mod messages;
mod receipt;
mod states;
mod texts;
mod tonpays;

pub use callbacks::back_to_balance_callback;
pub use direct_pay::{
    CALLBACK_DIRECT_PAY_TOPUP, direct_pay_balance_rows, resume_direct_pay_callback,
    resume_direct_pay_message, start_direct_pay_topup,
};
pub use states::{CALLBACK_BACK_TO_BALANCE, STEP_CONF_NUMBER, STEP_HOME, STEP_MABLAGH_SHARJ};

use crate::plugins::PluginContext;

pub fn setup(plugin: &mut PluginContext<'_>) -> anyhow::Result<()> {
    callbacks::register(plugin)?;
    messages::register(plugin)?;
    receipt::register(plugin)?;
    tonpays::register(plugin)?;
    ir_gateways::register(plugin)?;
    Ok(())
}
