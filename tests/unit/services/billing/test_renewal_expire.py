"""Renewal expiry: from today by default, or after the current expiry when the panel says so."""

from __future__ import annotations

from datetime import UTC, datetime
from types import SimpleNamespace

import pytest

from app.services.billing import renewal

NOW = 1_800_000_000
DAY = 86400


@pytest.fixture(autouse=True)
def frozen_now(monkeypatch: pytest.MonkeyPatch) -> None:
    monkeypatch.setattr(renewal.time, "time", lambda: NOW)
    monkeypatch.setattr(renewal, "plan_duration_to_expire", lambda d: None if not d else NOW + int(d) * DAY)


def panel(add: bool) -> SimpleNamespace:
    return SimpleNamespace(renewal_settings={"renew_time_add_mode": add}, cookie="token")


PLAN = SimpleNamespace(duration=30, storage=10)


def test_default_starts_from_today_and_drops_days_left() -> None:
    user = SimpleNamespace(expire=NOW + 10 * DAY)
    assert renewal.compute_renewal_expire(panel(False), user, PLAN) == NOW + 30 * DAY


def test_add_mode_adds_after_current_expiry() -> None:
    user = SimpleNamespace(expire=NOW + 10 * DAY)
    assert renewal.compute_renewal_expire(panel(True), user, PLAN) == NOW + 40 * DAY


def test_add_mode_reads_a_datetime_expiry() -> None:
    user = SimpleNamespace(expire=datetime.fromtimestamp(NOW + 5 * DAY, tz=UTC))
    assert renewal.compute_renewal_expire(panel(True), user, PLAN) == NOW + 35 * DAY


@pytest.mark.parametrize("expire", [NOW - DAY, None, 0])
def test_add_mode_starts_from_today_when_expired_or_unset(expire) -> None:
    user = SimpleNamespace(expire=expire)
    assert renewal.compute_renewal_expire(panel(True), user, PLAN) == NOW + 30 * DAY


def test_plan_without_duration_stays_unlimited() -> None:
    user = SimpleNamespace(expire=NOW + 10 * DAY)
    assert renewal.compute_renewal_expire(panel(True), user, SimpleNamespace(duration=0, storage=10)) is None


@pytest.mark.parametrize(
    ("expire", "expected"),
    [
        (NOW + 40 * DAY, 40),  # 10 days left + a 30-day plan in add mode
        (NOW + 30 * DAY - 2, 30),  # expiry computed a moment earlier must not show 29
        (NOW + 30 * DAY + 2, 30),
        (NOW - DAY, 0),
    ],
)
def test_days_left_after_renewal(expire, expected) -> None:
    assert renewal.renewal_days_left(expire, 30) == expected


@pytest.mark.parametrize("expire", [None, 0])
def test_days_left_falls_back_to_plan_days_when_unlimited(expire) -> None:
    assert renewal.renewal_days_left(expire, 30) == 30


class FakeApi:
    def __init__(self) -> None:
        self.modified = None

    async def reset_user_data_usage_by_id(self, **_kwargs) -> None:
        return None

    async def modify_user_by_id(self, *, user_id, user, token) -> None:
        self.modified = user


@pytest.mark.parametrize("add", [True, False])
async def test_panel_gets_the_same_expire_the_caller_reports(add) -> None:
    api = FakeApi()
    user = SimpleNamespace(expire=NOW + 10 * DAY, data_limit=0, used_traffic=0)
    plan = SimpleNamespace(duration=30, storage=10, ip_limit=0, plan_type="normal", data_limit_reset_strategy=None)
    result = await renewal.apply_panel_user_renewal(panel(add), 7, user, plan, api=api)
    assert api.modified is not None
    assert renewal.to_unix_timestamp(api.modified.expire) == result.expire
    assert result.expire == NOW + (40 if add else 30) * DAY
    assert renewal.renewal_days_left(result.expire, plan.duration) == (40 if add else 30)
