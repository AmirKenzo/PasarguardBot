from types import SimpleNamespace
from unittest.mock import AsyncMock

import pytest

from app.services.bot_reseller import core

GB = 1024**3
NOW = 1_800_000_000


@pytest.fixture
def setup_extension(monkeypatch):
    current = SimpleNamespace(
        username="rb_demo", data_limit=20 * GB, expire=NOW + 10 * 86400, status="active", used_traffic=15 * GB
    )
    row = SimpleNamespace(username="rb_demo", service_id=1, panel_user_id=3, disabled_by=None)
    terms = core.GrantTerms(200, 0, 40, 45)
    ctx = SimpleNamespace(reseller=SimpleNamespace(status="active", telegram_id=42), terms=lambda sid: terms)
    monkeypatch.setattr(core.time, "time", lambda: NOW)
    monkeypatch.setattr(core, "user_live", AsyncMock(return_value=(row, "panel", current)))
    monkeypatch.setattr(core.BotResellerCRUD, "balances", AsyncMock(return_value={42: 2000}))
    modify = AsyncMock()
    monkeypatch.setattr(core.panel_api, "modify_user", modify)
    return current, row, ctx, modify


@pytest.mark.parametrize(
    ("gb", "days", "expected"),
    [
        (10, 0, {"data_limit": 30 * GB}),
        (0, 30, {"expire": NOW + 40 * 86400}),
        (10, 30, {"data_limit": 30 * GB, "expire": NOW + 40 * 86400}),
    ],
)
async def test_extensions_preserve_other_field(setup_extension, gb, days, expected):
    _, _, ctx, modify = setup_extension
    await core.extend_user(ctx, 3, gb=gb, days=days)
    payload = modify.await_args.args[2].model_dump(exclude_unset=True)
    for field in ("data_limit", "expire"):
        assert (field in payload) == (field in expected)
    if "data_limit" in expected:
        assert payload["data_limit"] == expected["data_limit"]
    if "expire" in expected:
        assert core.panel_api.expire_timestamp(payload["expire"]) == expected["expire"]


async def test_renew_expired_keeps_paused(setup_extension):
    current, row, ctx, modify = setup_extension
    current.expire = NOW - 86400
    row.disabled_by = "reseller"
    await core.extend_user(ctx, 3, gb=10, days=7)
    payload = modify.await_args.args[2].model_dump(exclude_unset=True)
    assert core.panel_api.expire_timestamp(payload["expire"]) == NOW + 7 * 86400
    assert str(payload["status"]) == "disabled"


@pytest.mark.parametrize(("gb", "days"), [(30, 0), (0, 40), (0, 0)])
async def test_rejects_outside_limits(setup_extension, gb, days):
    _, _, ctx, modify = setup_extension
    with pytest.raises(core.Refused):
        await core.extend_user(ctx, 3, gb=gb, days=days)
    modify.assert_not_awaited()


async def test_rejects_unlimited_data(setup_extension):
    current, _, ctx, modify = setup_extension
    current.data_limit = 0
    with pytest.raises(core.Refused):
        await core.extend_user(ctx, 3, gb=1, days=0)
    modify.assert_not_awaited()
