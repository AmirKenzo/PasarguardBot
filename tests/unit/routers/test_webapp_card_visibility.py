"""The Mini App must respect the «safe mode only» card visibility, like the bot does."""

from __future__ import annotations

import asyncio
from types import SimpleNamespace
from typing import Any

import pytest

from app.db.models.settings import Settings, default_settings_sections
from app.db.models.user import User
from app.models.webapp.balance import BalanceDepositManualRequest, BalanceMethodsRequest
from app.routers.webapp import balance

MANUAL_CARD = "1111222233334444"
AUTO_CARD = "5555666677778888"


def _settings(**overrides: Any) -> Settings:
    values = {
        "pay_mode": True,
        "pay_phone_verify": False,
        "manual_card_visibility": "safe_mode",
        "manual_deposit_min": 1,
        "manual_deposit_max": 10_000_000,
        "auto_cart": True,
        "auto_card_visibility": "safe_mode",
        "cart_num": AUTO_CARD,
        "cart_name": "Auto Holder",
    } | overrides
    sections = default_settings_sections()
    for section in sections.values():
        section.update({key: value for key, value in values.items() if key in section})
    return Settings(**sections)


@pytest.fixture
def env(monkeypatch: pytest.MonkeyPatch) -> SimpleNamespace:
    state = SimpleNamespace(
        settings=_settings(),
        user=User(id=5, safe_mode=False),
    )

    async def authenticate_user(**kwargs: Any) -> int:
        return 5

    async def get_settings(self):
        return state.settings

    async def read_user(self, user_id: int):
        return state.user

    async def get_all_cards(self):
        return [SimpleNamespace(number=MANUAL_CARD, name="Manual Holder", active=True)]

    monkeypatch.setattr(balance, "authenticate_user", authenticate_user)
    monkeypatch.setattr(balance.SettingsManager, "get_settings", get_settings)
    monkeypatch.setattr(balance.UserCRUD, "read_user", read_user)
    monkeypatch.setattr(balance.ManualCardManager, "get_all_cards", get_all_cards)
    return state


def _methods():
    return asyncio.run(balance.get_balance_methods(BalanceMethodsRequest(session_token="t")))


def _deposit():
    return asyncio.run(balance.deposit_manual(BalanceDepositManualRequest(session_token="t", amount=1000)))


@pytest.mark.parametrize("safe_mode", [False, None])
def test_cards_are_hidden_from_users_without_safe_mode(env: SimpleNamespace, safe_mode: bool | None) -> None:
    env.user.safe_mode = safe_mode
    methods = _methods()
    deposit = _deposit()

    assert methods.ok is True
    assert methods.pay_mode is False
    assert methods.auto_cart is False
    assert deposit.ok is False
    for payload in (methods.model_dump_json(), deposit.model_dump_json()):
        for secret in (MANUAL_CARD, "Manual Holder", AUTO_CARD, "Auto Holder"):
            assert secret not in payload


def test_cards_are_hidden_from_unknown_users(env: SimpleNamespace) -> None:
    env.user = None
    assert _methods().card_number is None
    assert _deposit().ok is False


def test_cards_are_shown_to_safe_mode_users(env: SimpleNamespace) -> None:
    env.user.safe_mode = True
    methods = _methods()

    assert methods.pay_mode is True
    assert methods.card_number == MANUAL_CARD
    assert methods.auto_cart is True
    assert methods.auto_card_number == AUTO_CARD
    assert _deposit().card_number == MANUAL_CARD


def test_cards_are_shown_to_everyone_when_visibility_is_all(env: SimpleNamespace) -> None:
    env.settings = _settings(manual_card_visibility="all", auto_card_visibility="all")
    methods = _methods()

    assert methods.card_number == MANUAL_CARD
    assert methods.auto_card_number == AUTO_CARD
    assert _deposit().card_number == MANUAL_CARD


def test_disabled_methods_never_send_a_card(env: SimpleNamespace) -> None:
    env.user.safe_mode = True
    env.settings = _settings(pay_mode=False, auto_cart=False)
    methods = _methods()

    assert methods.card_number is None
    assert methods.auto_card_number is None
    assert _deposit().ok is False
