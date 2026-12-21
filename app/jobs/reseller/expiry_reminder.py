"""Remind resellers before a timed account (fixed/unlimited plans) expires.

The billing job only tells a reseller once the account has already expired. This job
warns them ahead of time, at the days set in ``reseller_expiry_reminder_days`` (default
3 and 1), so they can renew before the panel admin is switched off and, after the grace
days, removed with all its users. It only notifies: it never charges, extends or
disables anything. What was sent is kept in the account's ``billing_state`` JSON, keyed
by the expiry date, so a renewal re-arms the reminders without a schema migration.
"""

from __future__ import annotations

import time

from app import Kenzo
from app.db.crud.panels import PanelsManager
from app.db.crud.reseller_accounts import ResellerAccountCRUD
from app.db.crud.reseller_plans import ResellerPlanManager
from app.db.crud.settings import SettingsManager
from app.i18n import use_language
from app.logger import LogTag, get_logger
from app.services.bot_reseller.notify import bot_text
from app.services.reseller.accounts import ACTION_RENEW, account_actions, grace_seconds
from app.services.reseller.logging import EVENT_EXPIRY_REMINDER, send_reseller_log
from app.services.reseller.reminders import (
    DAY,
    STATE_KEY,
    days_left_label,
    due_reminder_day,
    normalize_reminder_days,
)
from app.services.users.language import get_user_language
from app.telegram.keyboards.reseller import rs_renew_button
from app.utils.formatting.dates import Time_Date, timestamp_to_persian_expiry

log = get_logger(__name__)

TEXT_KEY = "reseller_expiry_reminder"


async def _renew_buttons(account, panel, plan) -> list | None:
    """A renew button when the reseller may renew this account from the bot, else no buttons."""
    try:
        if ACTION_RENEW in account_actions(account, panel, plan):
            return [[await rs_renew_button(account.code)]]
    except Exception as exc:
        log.warning("expiry reminder renew button failed account=%s: %s", account.code, exc)
    return None


async def _send(account, text: str, buttons: list | None) -> bool:
    try:
        await Kenzo.send_message(account.telegram_id, text, buttons=buttons, parse_mode="markdown")
        return True
    except Exception as exc:
        log.warning("reseller expiry reminder failed user=%s account=%s: %s", account.telegram_id, account.code, exc)
        return False


async def run_reseller_expiry_reminder() -> None:
    """Send each due pre-expiry reminder once per expiry date."""
    start_time = time.time()
    log.debug("%s reseller_expiry_reminder started", LogTag.JOB)

    settings = await SettingsManager().get_settings()
    # Same gate as the billing job that expires these accounts.
    if not settings or not settings.reseller_sale_mode:
        log.debug("%s reseller_expiry_reminder skipped (reseller_sale_mode off)", LogTag.JOB)
        return
    if not settings.reseller_expiry_reminder:
        log.debug("%s reseller_expiry_reminder skipped (reminder off)", LogTag.JOB)
        return
    days = normalize_reminder_days(settings.reseller_expiry_reminder_days)
    if not days:
        return

    now = Time_Date()["stamp"]
    account_crud = ResellerAccountCRUD()
    accounts = await account_crud.get_accounts_expiring_between(now, now + max(days) * DAY)
    if not accounts:
        return

    grace_days = grace_seconds(settings) // DAY
    panels: dict[int, object] = {}
    plans: dict[int, object] = {}
    sent = 0

    for account in accounts:
        plan = None
        if account.plan_id:
            if account.plan_id not in plans:
                plans[account.plan_id] = await ResellerPlanManager().get_plan(account.plan_id)
            plan = plans[account.plan_id]
        state = ResellerAccountCRUD.load_billing_state(account.billing_state).get(STATE_KEY)
        level = due_reminder_day(
            expiration_time=int(account.expiration_time),
            now=now,
            days=days,
            plan_duration_days=int(getattr(plan, "duration", 0) or 0) or None,
            state=state,
        )
        if level is None:
            continue

        if account.panel_code not in panels:
            panels[account.panel_code] = await PanelsManager().get_panel_by_code(code=account.panel_code)
        panel = panels[account.panel_code]

        with use_language(await get_user_language(int(account.telegram_id))):
            text = await bot_text(
                TEXT_KEY,
                username=account.username,
                days=days_left_label(int(account.expiration_time), now),
                date=timestamp_to_persian_expiry(int(account.expiration_time)),
                grace=grace_days,
            )
            buttons = await _renew_buttons(account, panel, plan)
        if not await _send(account, text, buttons):
            continue
        sent += 1
        await account_crud.patch_billing_state(
            account.code, updates={STATE_KEY: {"exp": int(account.expiration_time), "day": level}}
        )
        await send_reseller_log(
            "⏳ یادآوری انقضای نمایندگی",
            account=account,
            event=EVENT_EXPIRY_REMINDER,
            data={"days_before": level, "expiration_time": int(account.expiration_time)},
        )

    elapsed = time.time() - start_time
    log.info(f"{LogTag.JOB} reseller_expiry_reminder | duration={elapsed:.2f}s, accounts={len(accounts)}, sent={sent}")
