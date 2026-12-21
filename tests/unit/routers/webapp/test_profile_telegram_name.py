"""OTP/session profiles resolve the authenticated Telegram identity."""

from types import SimpleNamespace
from unittest.mock import AsyncMock

import pytest

from app.models.webapp.common import WebAppUserData
from app.routers.webapp import auth


@pytest.fixture(autouse=True)
def profile_reads(monkeypatch):
    monkeypatch.setattr(auth, "_get_discount_info", AsyncMock(return_value=None))
    monkeypatch.setattr(auth, "_get_transaction_stats", AsyncMock(return_value={}))


@pytest.mark.asyncio
async def test_session_profile_returns_telegram_names(monkeypatch):
    lookup = AsyncMock(return_value=SimpleNamespace(username="demo", first_name="Demo", last_name="User"))
    monkeypatch.setattr(auth.Kenzo, "get_entity", lookup)

    profile = await auth._build_user_profile(42, None, None)

    lookup.assert_awaited_once_with(42)
    assert (profile["username"], profile["first_name"], profile["last_name"]) == ("demo", "Demo", "User")


@pytest.mark.asyncio
async def test_signed_telegram_identity_needs_no_lookup(monkeypatch):
    lookup = AsyncMock()
    monkeypatch.setattr(auth.Kenzo, "get_entity", lookup)

    profile = await auth._build_user_profile(42, None, WebAppUserData(id=42, first_name="Demo", last_name="User"))

    lookup.assert_not_awaited()
    assert (profile["first_name"], profile["last_name"]) == ("Demo", "User")


@pytest.mark.asyncio
async def test_unavailable_telegram_does_not_block_login(monkeypatch):
    monkeypatch.setattr(auth.Kenzo, "get_entity", AsyncMock(side_effect=TimeoutError))

    profile = await auth._build_user_profile(42, None, None)

    assert profile["id"] == 42
    assert profile["username"] is None
    assert profile["first_name"] is None
    assert profile["last_name"] is None
