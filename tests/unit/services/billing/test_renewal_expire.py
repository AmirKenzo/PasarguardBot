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
    return SimpleNamespace(renewal_settings={"renew_time_add_mode": add})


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
