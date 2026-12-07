"""Pre-expiry reminders for timed reseller accounts: which level is due and when it is re-armed."""

from __future__ import annotations

import pytest

from app.services.reseller.reminders import DAY, days_left_label, due_reminder_day, normalize_reminder_days

NOW = 1_000_000_000


def _due(left_seconds: int, *, days=(3, 1), plan_days=30, state=None):
    return due_reminder_day(
        expiration_time=NOW + left_seconds,
        now=NOW,
        days=list(days),
        plan_duration_days=plan_days,
        state=state,
    )


@pytest.mark.parametrize(
    ("raw", "expected"),
    [
        ([1, 3], [3, 1]),
        (["3", 3, "x", None, 0, 61, 7], [7, 3]),
        ([1, 2, 3, 4, 5, 6, 7], [7, 6, 5, 4, 3]),
        (None, []),
        ("3,1", []),
    ],
)
def test_normalize_reminder_days(raw, expected):
    assert normalize_reminder_days(raw) == expected


def test_nothing_due_before_the_first_level():
    assert _due(4 * DAY) is None


def test_three_day_level_is_due_inside_three_days():
    assert _due(3 * DAY) == 3
    assert _due(2 * DAY + 5) == 3


def test_only_the_smallest_level_is_sent_when_one_was_missed():
    # Bot was down during the 3-day window: send the 1-day reminder, not both.
    assert _due(DAY - 60) == 1


def test_each_level_is_sent_once_per_expiry():
    exp = NOW + 2 * DAY
    assert _due(2 * DAY, state={"exp": exp, "day": 3}) is None
    # Later, inside one day, the 1-day level is still due.
    assert _due(DAY - 1, state={"exp": NOW + DAY - 1, "day": 3}) == 1
    assert _due(DAY - 1, state={"exp": NOW + DAY - 1, "day": 1}) is None


def test_renewal_moves_expiry_and_re_arms_reminders():
    old_exp = NOW + DAY // 2
    assert _due(3 * DAY, state={"exp": old_exp, "day": 1}) == 3


def test_level_as_long_as_the_plan_is_skipped():
    # A 3-day plan is not told "3 days left" right after it is bought.
    assert _due(3 * DAY, plan_days=3) is None
    assert _due(DAY, plan_days=3) == 1


def test_expired_account_gets_no_reminder():
    assert _due(0) is None
    assert _due(-DAY) is None


def test_days_left_label_rounds_up():
    assert days_left_label(NOW + 3 * DAY, NOW) == 3
    assert days_left_label(NOW + 2 * DAY + 1, NOW) == 3
    assert days_left_label(NOW + 60, NOW) == 1
