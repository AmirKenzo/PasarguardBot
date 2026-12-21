"""WebApp purchase reads panel groups the same way as the Telegram shop (simple list first).

A panel admin role may allow `groups.read_simple` but not `groups.read`. The WebApp used the full
`GET /api/groups`, got 403 and every WebApp purchase failed with `internal_error`.
"""

from __future__ import annotations

import asyncio
import contextlib
from types import SimpleNamespace

import httpx

from app.services import webapp_purchase
from app.services.webapp_purchase import WebAppPurchaseService

PANEL = SimpleNamespace(code=1, base_url="https://panel.example", cookie="pg_key_test", json_settings=None)
PLAN = SimpleNamespace(id=1, price=1000, storage=10, duration=30, plan_type="volume", data_limit_reset_strategy=None)


class _Stop(Exception):
    pass


def test_confirm_purchase_uses_simple_groups_lookup(monkeypatch):
    seen: dict[str, object] = {}

    class FakeAPI:
        def __init__(self, base_url: str) -> None:
            pass

        async def get_all_groups(self, token=None):
            request = httpx.Request("GET", "https://panel.example/api/groups")
            raise httpx.HTTPStatusError("forbidden", request=request, response=httpx.Response(403, request=request))

        async def add_user(self, *, user, token):
            seen["group_ids"] = user.group_ids
            raise _Stop()

    async def fake_groups(panel):
        seen["panel"] = panel
        return SimpleNamespace(groups=[SimpleNamespace(id=7, name="main")])

    monkeypatch.setattr(webapp_purchase, "PasarguardAPI", FakeAPI)
    monkeypatch.setattr(webapp_purchase, "fetch_panel_groups_with_auth", fake_groups)
    monkeypatch.setattr(webapp_purchase, "panel_default_group_ids", lambda panel: [])

    service = WebAppPurchaseService()

    async def get_panel_plan(panel_code, plan_id):
        return PANEL, PLAN

    async def username_free(panel, username):
        return None

    async def price(user_id, base, code):
        return SimpleNamespace(final_price=base, discount_code=None)

    async def read_user(user_id):
        return SimpleNamespace(amount=5000)

    async def service_code():
        return 123

    monkeypatch.setattr(service, "_get_panel_plan", get_panel_plan)
    monkeypatch.setattr(service, "_check_username_available", username_free)
    monkeypatch.setattr(service, "_calculate_price", price)
    monkeypatch.setattr(service.users, "read_user", read_user)
    monkeypatch.setattr(service, "_generate_service_code", service_code)

    with contextlib.suppress(_Stop):
        asyncio.run(service.confirm_purchase(user_id=1, panel_code=1, plan_id=1, username="abc123"))

    assert seen.get("panel") is PANEL
    assert seen.get("group_ids") == [7]
