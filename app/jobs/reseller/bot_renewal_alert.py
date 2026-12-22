"""Once a day, tell each bot reseller which of their users need to be renewed.

At most one message a day, and only when someone new is due: a user is named once when running
low and once after ending, and a renewal starts them over. It only notifies the reseller; the bot
knows nothing about the reseller's customers beyond the names the reseller typed.
"""

from __future__ import annotations

import time
from collections import defaultdict
from datetime import UTC, datetime, timedelta, timezone

from app.db.crud.bot_reseller import BotResellerCRUD
from app.db.crud.panels import PanelsManager
from app.db.models.bot_reseller import RESELLER_ACTIVE
from app.i18n import use_language
from app.logger import LogTag, get_logger
from app.services.bot_reseller import notify, panel as panel_api, renewals
from app.services.users.language import get_user_language

log = get_logger(__name__)

TEXT_KEY = "bot_reseller_renewals_due"
IRAN = timezone(timedelta(hours=3, minutes=30))
FROM_HOUR, UNTIL_HOUR = 10, 21
# Before this hour a panel that does not answer is tried again on the next run.
WAIT_FOR_PANEL_HOUR = 13


async def _read(users) -> tuple[dict[int, object], bool]:
    """Row id -> live panel user, and whether every panel answered."""
    by_panel = defaultdict(list)
    for user in users:
        by_panel[user.panel_code].append(user)
    live: dict[int, object] = {}
    complete = True
    for code, panel_users in by_panel.items():
        panel = await PanelsManager().get_panel_by_code(code=code)
        if panel is None:
            complete = False
            continue
        found, failed = await panel_api.fetch_users(panel, [user.panel_user_id for user in panel_users])
        complete = complete and not failed
        for user in panel_users:
            panel_user = found.get(user.panel_user_id)
            # The panel can hand a deleted user's id to someone else.
            if panel_user is not None and getattr(panel_user, "username", None) == user.username:
                live[user.id] = panel_user
    return live, complete


async def _check(reseller, *, today: str, hour: int, now: int) -> bool:
    crud = BotResellerCRUD()
    users = await crud.list_users(reseller.id)
    live, complete = await _read(users)
    if not complete and hour < WAIT_FOR_PANEL_HOUR:
        return False

    fresh: list[tuple[object, renewals.Due]] = []
    renewed: list[int] = []
    for user in users:
        if user.id not in live:
            continue
        item = renewals.due(user.disabled_by, live[user.id], now)
        if item is None:
            # Someone switched off keeps their mark: they were not renewed.
            if user.renew_alerted and not user.disabled_by:
                renewed.append(user.id)
        elif user.renew_alerted != item.key:
            fresh.append((user, item))
    await crud.set_renew_alerted(dict.fromkeys(renewed))

    # Marked before sending: a crash in between loses one message instead of repeating it on every run.
    if not await crud.update_reseller(reseller.id, renew_checked_day=today) or not fresh:
        return False
    fresh.sort(key=lambda entry: renewals.alert_order(entry[1]))
    with use_language(await get_user_language(int(reseller.telegram_id))):
        lines = renewals.alert_lines([(user.display_name, item) for user, item in fresh])
    sent = await notify.notify_reseller(
        reseller.telegram_id, TEXT_KEY, with_panel_button=True, count=len(fresh), list=lines
    )
    if sent:
        # Only the users the message named; the ones behind "and N more" are named the next day.
        await crud.set_renew_alerted({user.id: item.key for user, item in fresh[: renewals.MAX_NAMES]})
    return sent


async def run_bot_reseller_renewal_alert() -> None:
    now = int(time.time())
    local = datetime.fromtimestamp(now, UTC).astimezone(IRAN)
    if not FROM_HOUR <= local.hour < UNTIL_HOUR:
        return
    today = local.date().isoformat()
    sent = errors = 0
    for reseller in await BotResellerCRUD().list_resellers():
        # A frozen reseller's users are all off, and they were already told about the wallet.
        if reseller.status != RESELLER_ACTIVE or not reseller.renew_alerts or reseller.renew_checked_day == today:
            continue
        try:
            sent += await _check(reseller, today=today, hour=local.hour, now=now)
        except Exception as exc:
            errors += 1
            log.error("bot reseller renewal alert failed reseller=%s: %s", reseller.id, exc, exc_info=True)
    if sent or errors:
        log.info(f"{LogTag.JOB} bot_reseller_renewal_alert | sent={sent}, errors={errors}")
