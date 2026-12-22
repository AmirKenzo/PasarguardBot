"""Which users of a bot reseller need to be renewed, and how the alert describes them.

Pure helpers (no DB or Telegram) for the daily renewal alert job.
"""

from __future__ import annotations

from dataclasses import dataclass

from app.i18n import current_language, t
from app.services.bot_reseller import panel as panel_api

DAY = 86400
GB = 1024**3

# Same limits as the "running out" filter of the reseller panel (SOON_DAYS / SOON_PERCENT).
LOW_DAYS = 3
LOW_PERCENT = 85

STAGE_LOW = "low"
STAGE_ENDED = "ended"

MAX_NAMES = 15


@dataclass(frozen=True)
class Due:
    stage: str
    terms: str
    seconds_left: int | None = None
    bytes_left: int | None = None

    @property
    def key(self) -> str:
        """What the reseller was told about; a renewal changes the terms, so the user counts as new again."""
        return f"{self.stage}:{self.terms}"


def due(disabled_by: str | None, panel_user, now: int) -> Due | None:
    """None unless the user is about to run out, or ran out by itself (nobody switched it off)."""
    if disabled_by:
        return None
    status = str(getattr(panel_user, "status", "") or "")
    expire = panel_api.expire_timestamp(getattr(panel_user, "expire", None))
    limit = int(getattr(panel_user, "data_limit", 0) or 0)
    terms = f"{expire or 0}:{limit}"
    if status == "expired":
        return Due(STAGE_ENDED, terms, seconds_left=0)
    if status == "limited":
        return Due(STAGE_ENDED, terms, bytes_left=0)
    if status != "active":
        return None
    seconds_left = max(0, expire - now) if expire is not None else None
    if seconds_left is not None and seconds_left > LOW_DAYS * DAY:
        seconds_left = None
    used = int(getattr(panel_user, "used_traffic", 0) or 0)
    bytes_left = max(0, limit - used) if limit > 0 and used * 100 >= limit * LOW_PERCENT else None
    if seconds_left is None and bytes_left is None:
        return None
    return Due(STAGE_LOW, terms, seconds_left=seconds_left, bytes_left=bytes_left)


def _say(entry: str, **values: object) -> str:
    return t(f"bot_reseller_renewals.{entry}", current_language(), **values)


def describe(item: Due) -> str:
    """What is left, in the language being answered."""
    if item.stage == STAGE_ENDED:
        return _say("time_ended" if item.seconds_left is not None else "volume_ended")
    parts = []
    if item.seconds_left is not None:
        days = item.seconds_left // DAY
        parts.append(_say("last_day") if not days else _say("one_day" if days == 1 else "days_left", days=days))
    if item.bytes_left is not None:
        parts.append(_say("volume_left", gb=f"{item.bytes_left / GB:.1f}".removesuffix(".0")))
    return _say("separator").join(parts)


def alert_order(item: Due) -> bool:
    """Sort key: users who are still connected come before the ended ones."""
    return item.stage != STAGE_LOW


def alert_lines(items: list[tuple[str, Due]]) -> str:
    """One line per user, in the given order; long lists end with how many more there are."""
    lines = [_say(item.stage, name=name, left=describe(item)) for name, item in items[:MAX_NAMES]]
    if len(items) > MAX_NAMES:
        lines.append(_say("more", count=len(items) - MAX_NAMES))
    return "\n".join(lines)
