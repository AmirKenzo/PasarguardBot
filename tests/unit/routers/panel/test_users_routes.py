"""Admin panel users endpoints."""

from __future__ import annotations

from types import SimpleNamespace

import pytest

from app.models.panel.common import PanelRequest
from app.models.panel.users import PanelUserWalletHistoryRequest
from app.routers.panel import guard, users
from app.routers.panel.auth import PanelActor


@pytest.fixture(autouse=True)
def admin(monkeypatch):
    async def authenticate(**kwargs):
        return PanelActor(user_id=1, ip="127.0.0.1")

    monkeypatch.setattr(guard, "authenticate_admin", authenticate)


async def test_users_stats_returns_query_values(monkeypatch):
    values = {
        "new_24h": 5,
        "new_prev_24h": 3,
        "new_7d": 20,
        "new_daily": [1, 2, 3, 4, 2, 3, 5],
        "new_buyers_24h": 2,
        "active": 90,
        "total": 100,
    }

    async def users_stats():
        return values

    monkeypatch.setattr(users.queries, "users_stats", users_stats)
    result = await users.users_stats(PanelRequest(), None)
    assert result.ok
    assert result.model_dump(include=set(values)) == values


async def test_wallet_history_adds_the_balance_before_and_passes_the_filter(monkeypatch):
    seen = {}

    def row(id, delta, balance_after):
        return SimpleNamespace(
            id=id,
            delta=delta,
            balance_after=balance_after,
            reason="purchase",
            ref_type="service",
            ref_id="ali_01",
            actor_id=None,
            created_at=1_800_000_000,
        )

    async def list_for_user(user_id, **kwargs):
        seen.update(user_id=user_id, **kwargs)
        return [row(2, -30, 70), row(1, 100, None)], 12

    monkeypatch.setattr(users.wallet_ledger, "list_for_user", list_for_user)
    result = await users.wallet_history(PanelUserWalletHistoryRequest(user_id=5, kind="out", page=2, limit=10), None)

    assert result.ok
    assert seen == {"user_id": 5, "kind": "out", "page": 2, "limit": 10}
    assert [(e.balance_before, e.balance_after) for e in result.entries] == [(100, 70), (None, None)]
    assert (result.meta.total, result.meta.total_pages) == (12, 2)
