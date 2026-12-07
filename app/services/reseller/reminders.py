"""Pre-expiry reminders for timed reseller accounts: which reminder is due, and the stored state.

Pure helpers (no DB or Telegram) so the job and the settings API share one set of rules.
"""

from __future__ import annotations

from typing import Any

DAY = 86400
MAX_REMINDER_DAY = 60
MAX_REMINDERS = 5
DEFAULT_REMINDER_DAYS = (3, 1)
# ``billing_state`` key: {"exp": expiry the reminders belong to, "day": smallest level already sent}.
STATE_KEY = "expiry_reminder"


def normalize_reminder_days(values: Any) -> list[int]:
    """Unique whole days between 1 and MAX_REMINDER_DAY, largest first, at most MAX_REMINDERS."""
    days: set[int] = set()
    for value in values if isinstance(values, (list, tuple, set)) else []:
        try:
            day = int(value)
        except TypeError, ValueError:
            continue
        if 1 <= day <= MAX_REMINDER_DAY:
            days.add(day)
    return sorted(days, reverse=True)[:MAX_REMINDERS]


def due_reminder_day(
    *,
    expiration_time: int,
    now: int,
    days: list[int],
    plan_duration_days: int | None,
    state: dict | None,
) -> int | None:
    """The reminder level (days before expiry) to send now, or None.

    - Only the smallest level the account is already inside is sent, so a missed
      3-day reminder is not sent next to the 1-day one.
    - Each level is sent once per expiry date: a renewal or extra days move the
      expiry and re-arm every level.
    - A level as long as the plan itself is skipped (a 3-day plan would otherwise
      be told "3 days left" right after buying it).
    """
    left = int(expiration_time) - int(now)
    if left <= 0:
        return None
    due = [day for day in days if left <= day * DAY]
    if plan_duration_days:
        due = [day for day in due if day < int(plan_duration_days)]
    if not due:
        return None
    level = min(due)
    if isinstance(state, dict) and state.get("exp") == int(expiration_time):
        sent = state.get("day")
        if isinstance(sent, int) and sent <= level:
            return None
    return level


def days_left_label(expiration_time: int, now: int) -> int:
    """Whole days left, rounded up, never below 1 (for the message text)."""
    left = max(0, int(expiration_time) - int(now))
    return max(1, -(-left // DAY))
