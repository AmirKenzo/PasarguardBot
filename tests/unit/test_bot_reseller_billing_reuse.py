"""Billing treats a reused panel id (another account now) as the reseller's user being gone."""

from __future__ import annotations

import asyncio
from types import SimpleNamespace

import pytest

from app.jobs.reseller import bot_billing


def test_reused_panel_id_is_not_billed(monkeypatch: pytest.MonkeyPatch) -> None:
    mine = SimpleNamespace(id=1, reseller_id=4, panel_code=9, panel_user_id=12, username="rb4_ali")
    kept = SimpleNamespace(id=2, reseller_id=4, panel_code=9, panel_user_id=13, username="rb4_sara")
    gone: list[int] = []

    async def live_users(self):
        return [mine, kept]

    async def update_user(self, row_id, **values):
        gone.append(row_id)
        return True

    async def get_panel(self, code):
        return SimpleNamespace(code=code)

    async def fetch_users(panel, ids, spread=True):
        stranger = SimpleNamespace(id=12, username="direct_buyer", used_traffic=5, lifetime_used_traffic=5)
        sara = SimpleNamespace(id=13, username="rb4_sara", used_traffic=7, lifetime_used_traffic=7)
        return {12: stranger, 13: sara}, set()

    async def log_event(*args, **kwargs):
        return None

    monkeypatch.setattr(bot_billing.BotResellerCRUD, "live_users", live_users)
    monkeypatch.setattr(bot_billing.BotResellerCRUD, "update_user", update_user)
    monkeypatch.setattr(bot_billing.PanelsManager, "get_panel_by_code", get_panel)
    monkeypatch.setattr(bot_billing.panel_api, "fetch_users", fetch_users)
    monkeypatch.setattr(bot_billing.notify, "log_event", log_event)
    counters = asyncio.run(bot_billing._read_counters(bot_billing._RunStats()))
    assert gone == [1]
    assert list(counters[4]) == [2]
