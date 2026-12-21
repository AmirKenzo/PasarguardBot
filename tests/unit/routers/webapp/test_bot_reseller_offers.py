"""Asking to become a bot reseller from the web app: offers list and request."""

from __future__ import annotations

import asyncio
from types import SimpleNamespace

import pytest

from app.routers.webapp import bot_reseller as module
from app.services.bot_reseller import core

USER = 77


def _auth(monkeypatch: pytest.MonkeyPatch, user=USER) -> None:
    async def auth(**kwargs):
        return user

    monkeypatch.setattr(module, "authenticate_user", auth)


def _sale(monkeypatch: pytest.MonkeyPatch, open_: bool) -> None:
    async def sale_open(settings=None) -> bool:
        return open_

    monkeypatch.setattr(module, "bot_reseller_sale_open", sale_open)


def _no_lock(monkeypatch: pytest.MonkeyPatch) -> None:
    async def acquire(*args, **kwargs) -> bool:
        return True

    async def release(*args, **kwargs) -> None:
        return None

    monkeypatch.setattr(module, "acquire_user_lock", acquire)
    monkeypatch.setattr(module, "release_user_lock", release)


def _service(id_: int, **kw) -> SimpleNamespace:
    base = {
        "id": id_,
        "name": f"S{id_}",
        "description": "",
        "price_per_gb": 200,
        "max_users": 0,
        "max_user_gb": 20,
        "max_user_days": 7,
    }
    base.update(kw)
    return SimpleNamespace(**base)


def _req(**kw) -> SimpleNamespace:
    return SimpleNamespace(init_data=None, session_token="t", **kw)


def test_offers_closed_returns_nothing(monkeypatch: pytest.MonkeyPatch) -> None:
    _auth(monkeypatch)
    _sale(monkeypatch, False)
    out = asyncio.run(module.bot_reseller_offers(_req()))
    assert out.ok and out.open is False and out.offers == []


def test_offers_carry_the_users_grant_status(monkeypatch: pytest.MonkeyPatch) -> None:
    _auth(monkeypatch)
    _sale(monkeypatch, True)

    async def services(self, **kw):
        assert kw == {"sale_only": True}
        return [_service(1), _service(2, description="fast"), _service(3)]

    async def reseller(self, telegram_id):
        assert telegram_id == USER
        return SimpleNamespace(id=9)

    async def grants(self, **kw):
        return [
            SimpleNamespace(service_id=1, status="approved", reject_reason=None),
            SimpleNamespace(service_id=3, status="rejected", reject_reason="no"),
        ]

    monkeypatch.setattr(module.BotResellerCRUD, "list_services", services)
    monkeypatch.setattr(module.BotResellerCRUD, "get_reseller_by_user", reseller)
    monkeypatch.setattr(module.BotResellerCRUD, "list_grants", grants)
    out = asyncio.run(module.bot_reseller_offers(_req()))
    assert out.open is True
    assert [(o.id, o.status, o.reject_reason) for o in out.offers] == [
        (1, "approved", None),
        (2, None, None),
        (3, "rejected", "no"),
    ]
    assert out.offers[1].description == "fast" and out.offers[0].description is None


def test_offers_for_someone_who_never_asked(monkeypatch: pytest.MonkeyPatch) -> None:
    _auth(monkeypatch)
    _sale(monkeypatch, True)

    async def services(self, **kw):
        return [_service(1)]

    async def reseller(self, telegram_id):
        return None

    monkeypatch.setattr(module.BotResellerCRUD, "list_services", services)
    monkeypatch.setattr(module.BotResellerCRUD, "get_reseller_by_user", reseller)
    out = asyncio.run(module.bot_reseller_offers(_req()))
    assert [(o.id, o.status) for o in out.offers] == [(1, None)]


def test_offers_need_a_login(monkeypatch: pytest.MonkeyPatch) -> None:
    _auth(monkeypatch, None)
    out = asyncio.run(module.bot_reseller_offers(_req()))
    assert out.ok is False and out.offers == []


def test_request_sends_through_core(monkeypatch: pytest.MonkeyPatch) -> None:
    _auth(monkeypatch)
    _sale(monkeypatch, True)
    _no_lock(monkeypatch)
    seen = []

    async def request_service(telegram_id, service_id):
        seen.append((telegram_id, service_id))

    monkeypatch.setattr(module.core, "request_service", request_service)
    out = asyncio.run(module.bot_reseller_request(_req(service_id=4)))
    assert out.ok is True and seen == [(USER, 4)]


def test_request_refused_when_sale_closed(monkeypatch: pytest.MonkeyPatch) -> None:
    _auth(monkeypatch)
    _sale(monkeypatch, False)
    _no_lock(monkeypatch)

    async def request_service(telegram_id, service_id):
        raise AssertionError("must not be called")

    monkeypatch.setattr(module.core, "request_service", request_service)
    out = asyncio.run(module.bot_reseller_request(_req(service_id=4)))
    assert out.ok is False and out.error == module.SALE_CLOSED


def test_request_passes_on_core_refusals(monkeypatch: pytest.MonkeyPatch) -> None:
    _auth(monkeypatch)
    _sale(monkeypatch, True)
    _no_lock(monkeypatch)

    async def request_service(telegram_id, service_id):
        raise core.Refused(core.ALREADY_PENDING)

    monkeypatch.setattr(module.core, "request_service", request_service)
    out = asyncio.run(module.bot_reseller_request(_req(service_id=4)))
    assert out.ok is False and out.error == core.ALREADY_PENDING
