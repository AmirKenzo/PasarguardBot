use pgb_core::i18n::tr;

pub fn manage_user_id_prompt() -> String {
    tr("admin_wallets.user_id_prompt", &[])
}

pub fn random_username_button_text() -> String {
    tr("manage_user.random_username_button", &[])
}
