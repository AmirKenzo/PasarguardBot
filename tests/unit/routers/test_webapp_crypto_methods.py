"""The Mini App must offer only the coins that have a wallet, like the bot's crypto menu."""

from __future__ import annotations

import asyncio
from types import SimpleNamespace
from typing import Any

import pytest

from app.db.models.settings import Settings, default_settings_sections
from app.db.models.user import User
from app.models.webapp.balance import BalanceMethodsRequest
from app.routers.webapp import balance


def _settings(**overrides: Any) -> Settings:
    values = {"arz_mode": True, "crypto_deposit_min": 1, "crypto_deposit_max": 10_000_000} | overrides
    sections = default_settings_sections()
    for section in sections.values():
        section.update({key: value for key, value in values.items() if key in section})
    return Settings(**sections)


@pytest.fixture
def env(monkeypatch: pytest.MonkeyPatch) -> SimpleNamespace:
    state = SimpleNamespace(settings=_settings(), wallets={"USDT-TRC20"})

    async def authenticate_user(**kwargs: Any) -> int:
        return 5

    async def get_settings(self):
        return state.settings

    async def read_user(self, user_id: int):
        return User(id=5)

    async def get_all_cards(self):
        return []

    async def get_wallet_by_type(self, wallet_type: str):
        return SimpleNamespace(address="wallet") if wallet_type.upper() in state.wallets else None

    monkeypatch.setattr(balance, "authenticate_user", authenticate_user)
    monkeypatch.setattr(balance.SettingsManager, "get_settings", get_settings)
    monkeypatch.setattr(balance.UserCRUD, "read_user", read_user)
    monkeypatch.setattr(balance.ManualCardManager, "get_all_cards", get_all_cards)
    monkeypatch.setattr(balance.WalletCRUD, "get_wallet_by_type", get_wallet_by_type)
    return state


def _methods():
    return asyncio.run(balance.get_balance_methods(BalanceMethodsRequest(session_token="t")))


def test_only_coins_with_a_wallet_are_offered(env: SimpleNamespace) -> None:
    methods = _methods()

    assert methods.ok is True
    assert methods.arz_mode is True
    assert methods.crypto_currencies == ["usdt"]


def test_coins_follow_the_bot_menu_order(env: SimpleNamespace) -> None:
    env.wallets = {"POL", "TON", "USDT-BEP20", "USDT-TON", "USDT-TRC20", "TRX"}

    assert _methods().crypto_currencies == ["trx", "usdt", "usdt-ton", "usdt-bep20", "ton", "pol"]


def test_no_wallets_means_no_coins(env: SimpleNamespace) -> None:
    env.wallets = set()

    assert _methods().crypto_currencies == []


def test_crypto_off_means_no_coins(env: SimpleNamespace) -> None:
    env.settings = _settings(arz_mode=False)

    assert _methods().crypto_currencies == []
