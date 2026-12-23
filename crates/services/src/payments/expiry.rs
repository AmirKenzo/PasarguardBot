use pgb_core::i18n::{fa, fa_with};
use pgb_core::send_queue::{Outgoing, Target};
use pgb_domain::pyfmt::fmt_int_commas;
use pgb_domain::repo::{auto_card, stars_transactions};
use pgb_telegram::ParseMode;

use super::support::{delete_message, inline_row, log_followup_failure, log_type, send_text};
use crate::{Ctx, LogText};

pub const AUTO_CARD_TTL_SECONDS: i64 = 1800;
pub const STARS_INVOICE_TTL_SECONDS: i64 = 1800;

pub async fn expire_auto_card_invoices(ctx: &Ctx) -> anyhow::Result<()> {
    let cutoff = pgb_core::time::now_secs() - AUTO_CARD_TTL_SECONDS;
    let db = &ctx.app.db;
    for invoice in auto_card::get_expired_pending(db, cutoff).await? {
        let result = async {
            if let Some(msg_id) = invoice.msg_id.filter(|id| *id != 0) {
                delete_message(ctx, invoice.id, msg_id).await;
            }
            if !auto_card::delete(db, invoice.code).await? {
                return anyhow::Ok(());
            }
            let user_message = fa_with(
                "invoice_expiry.auto_card",
                &[
                    ("code", &invoice.code),
                    ("amount", &fmt_int_commas(invoice.first_amount)),
                ],
            );
            ctx.enqueue_user(
                invoice.id,
                Outgoing::text(user_message).with_buttons(inline_row(fa("invoice_expiry.button"))),
            )
            .await;
            let user_id = invoice.id;
            let log = LogText::t(
                "admin_logs.auto_card_expired",
                &[
                    ("user_id", &user_id),
                    ("code", &invoice.code),
                    ("amount", &fmt_int_commas(invoice.first_amount)),
                ],
            );
            ctx.enqueue_log_with_buttons(log_type::AUTO_CARD, log, inline_row(fa("invoice_expiry.button")))
                .await;
            Ok(())
        };
        if let Err(err) = result.await {
            log_followup_failure(
                &err,
                &format!(
                    "Auto card invoice {} (user={}) expiry cleanup/notify failed",
                    invoice.code, invoice.id
                ),
            );
        }
    }
    Ok(())
}

pub async fn expire_star_transactions(ctx: &Ctx) -> anyhow::Result<()> {
    let expire_before = pgb_core::time::now_secs() - STARS_INVOICE_TTL_SECONDS;
    let db = &ctx.app.db;
    let pending = stars_transactions::expire_pending_before(db, expire_before).await?;
    for tx in pending {
        let result = async {
            if let Some(msg_id) = tx.message_id.filter(|id| *id != 0) {
                delete_message(ctx, tx.user_id, msg_id).await;
            }
            let user_message = fa_with("invoice_expiry.stars", &[("invoice", &tx.invoice_no)]);
            send_text(
                ctx,
                tx.user_id,
                &user_message,
                ParseMode::CustomMarkdown,
                Some(inline_row(fa("invoice_expiry.button"))),
            )
            .await?;
            let log = LogText::t(
                "admin_logs.stars_expired",
                &[("invoice", &tx.invoice_no), ("user_id", &tx.user_id)],
            );
            let notice = Outgoing::text(ctx.render_log_text(log).await)
                .with_buttons(inline_row(fa("invoice_expiry.button")));
            ctx.enqueue(Target::LogType(log_type::STARS.to_string()), notice)
                .await;
            anyhow::Ok(())
        };
        if let Err(err) = result.await {
            log_followup_failure(
                &err,
                &format!(
                    "Stars invoice {} (user={}) expired but notify failed",
                    tx.invoice_no, tx.user_id
                ),
            );
        }
    }
    Ok(())
}
