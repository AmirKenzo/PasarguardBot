"""Minimum wallet to start (and restart) as a bot reseller: closes the "resell to yourself" loophole."""

from __future__ import annotations

import asyncio
from types import SimpleNamespace

import pytest

from app.db.models.bot_reseller import (
    GRANT_APPROVED,
    RESELLER_ACTIVE,
    RESELLER_FROZEN,
    BotReseller,
    BotResellerGrant,
    BotResellerService,
)
from app.jobs.reseller import bot_billing
from app.models.panel.bot_resellers import BotSettingsSaveRequest
from app.routers.panel import bot_resellers as panel_routes
from app.services.bot_reseller import core


@pytest.mark.parametrize(
    ("balance", "minimum", "users", "short"),
    [
        (0, 0, 0, 0),  # off
        (50_000, 300_000, 0, 250_000),  # first user, not enough
        (300_000, 300_000, 0, 0),  # exactly enough
        (10_000, 300_000, 2, 0),  # already selling: no minimum
        (-500, 300_000, 0, 300_500),
    ],
)
def test_start_short(balance: int, minimum: int, users: int, short: int) -> None:
    assert core.start_short(balance, minimum, users) == short


@pytest.mark.parametrize(("minimum", "threshold"), [(0, 1), (-5, 1), (300_000, 300_000)])
def test_resume_threshold(minimum: int, threshold: int) -> None:
    assert core.resume_threshold(minimum) == threshold


def test_min_start_balance_reads_setting() -> None:
    assert asyncio.run(core.min_start_balance(SimpleNamespace(bot_reseller_min_start_balance=250_000))) == 250_000
    assert asyncio.run(core.min_start_balance(SimpleNamespace(bot_reseller_min_start_balance=None))) == 0
    assert asyncio.run(core.min_start_balance(SimpleNamespace())) == 0


class _Stop(Exception):
    pass


def _ctx() -> core.ResellerContext:
    reseller = BotReseller(id=4, telegram_id=700, status=RESELLER_ACTIVE, username_prefix="rb4", created_at=0)
    service = BotResellerService(
        id=1, panel_code=9, name="S", group_ids="[1]", price_per_gb=2000, max_users=0, max_user_gb=0, max_user_days=0
    )
    grant = BotResellerGrant(id=2, reseller_id=4, service_id=1, status=GRANT_APPROVED)
    return core.ResellerContext(reseller=reseller, grants=[grant], services={1: service})


def _create(monkeypatch: pytest.MonkeyPatch, *, balance: int, users: dict[int, int], minimum: int) -> None:
    async def balances(self, ids):
        return {700: balance}

    async def count_users(self, reseller_id):
        return users

    async def min_start(settings=None):
        return minimum

    async def panel(code):
        raise _Stop

    monkeypatch.setattr(core.BotResellerCRUD, "balances", balances)
    monkeypatch.setattr(core.BotResellerCRUD, "count_users", count_users)
    monkeypatch.setattr(core, "min_start_balance", min_start)
    monkeypatch.setattr(core, "_panel", panel)
    asyncio.run(core.create_user(_ctx(), service_id=1, name="ali", gb=5, days=30, note=None))


def test_first_user_needs_the_minimum(monkeypatch: pytest.MonkeyPatch) -> None:
    with pytest.raises(core.Refused) as exc:
        _create(monkeypatch, balance=20_000, users={}, minimum=300_000)
    assert "300,000" in str(exc.value)


def test_first_user_allowed_at_the_minimum(monkeypatch: pytest.MonkeyPatch) -> None:
    with pytest.raises(_Stop):  # passed the money checks, reached the panel
        _create(monkeypatch, balance=300_000, users={}, minimum=300_000)


def test_selling_reseller_is_not_held_to_the_minimum(monkeypatch: pytest.MonkeyPatch) -> None:
    with pytest.raises(_Stop):
        _create(monkeypatch, balance=1_000, users={1: 3}, minimum=300_000)


def test_no_minimum_keeps_the_old_rule(monkeypatch: pytest.MonkeyPatch) -> None:
    with pytest.raises(_Stop):
        _create(monkeypatch, balance=1, users={}, minimum=0)


def _billing(
    monkeypatch: pytest.MonkeyPatch, *, balance: int, minimum: int, notices: list[tuple] | None = None, runs: int = 1
) -> list[int]:
    reseller = SimpleNamespace(id=4, telegram_id=700, status=RESELLER_FROZEN)
    unfrozen: list[int] = []
    sent = notices if notices is not None else []

    async def read_counters(stats):
        return {}

    async def list_resellers(self):
        return [reseller]

    async def balances(self, ids):
        return {700: balance}

    async def min_start(settings=None):
        return minimum

    async def unfreeze(r):
        unfrozen.append(r.id)

    async def notify_reseller(telegram_id, key, **values):
        sent.append((telegram_id, key, values.get("amount")))

    monkeypatch.setattr(bot_billing, "_read_counters", read_counters)
    monkeypatch.setattr(bot_billing.notify, "notify_reseller", notify_reseller)
    monkeypatch.setattr(bot_billing, "_restart_short_notified", {})
    monkeypatch.setattr(bot_billing.BotResellerCRUD, "list_resellers", list_resellers)
    monkeypatch.setattr(bot_billing.BotResellerCRUD, "balances", balances)
    monkeypatch.setattr(bot_billing.core, "min_start_balance", min_start)
    monkeypatch.setattr(bot_billing.core, "unfreeze", unfreeze)
    for _ in range(runs):
        asyncio.run(bot_billing.run_bot_reseller_billing())
    return unfrozen


def test_small_top_up_does_not_restart_when_minimum_set(monkeypatch: pytest.MonkeyPatch) -> None:
    assert _billing(monkeypatch, balance=20_000, minimum=300_000) == []


def test_small_top_up_is_told_the_minimum_once(monkeypatch: pytest.MonkeyPatch) -> None:
    notices: list[tuple] = []
    _billing(monkeypatch, balance=20_000, minimum=300_000, notices=notices, runs=3)
    assert notices == [(700, "bot_reseller_min_restart", "300,000")]


def test_minimum_top_up_restarts(monkeypatch: pytest.MonkeyPatch) -> None:
    assert _billing(monkeypatch, balance=300_000, minimum=300_000) == [4]


def test_without_minimum_any_positive_balance_restarts(monkeypatch: pytest.MonkeyPatch) -> None:
    assert _billing(monkeypatch, balance=1, minimum=0) == [4]


def test_admin_save_only_changes_fields_sent(monkeypatch: pytest.MonkeyPatch) -> None:
    saved: list[dict] = []

    class Manager:
        async def get_settings(self):
            return SimpleNamespace(id=1)

        async def update_setting(self, setting_id, **updates):
            saved.append(updates)

    async def audit(*args, **kwargs):
        return None

    async def run(payload, request, model, handle):
        return await handle(SimpleNamespace(user_id=1, ip="x"))

    monkeypatch.setattr(panel_routes, "SettingsManager", Manager)
    monkeypatch.setattr(panel_routes, "_audit", audit)
    monkeypatch.setattr(panel_routes.guard, "run", run)
    body = {"session_token": "t"}
    asyncio.run(
        panel_routes.save_settings(BotSettingsSaveRequest(**body, settings={"min_start_balance": 300_000}), None)
    )
    asyncio.run(panel_routes.save_settings(BotSettingsSaveRequest(**body, settings={"sale_mode": False}), None))
    assert saved == [{"bot_reseller_min_start_balance": 300_000}, {"bot_reseller_sale_mode": False}]
