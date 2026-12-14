"""The language an update is answered in: the current language, and labels and texts per language."""

from __future__ import annotations

import asyncio
from types import SimpleNamespace

import pytest

from app.db.crud import keyboards as keyboards_crud
from app.i18n import current_language, set_current_language, use_language
from app.services.users import language as user_language
from app.telegram.keyboards.home import _HOME_BUTTON_SPECS
from app.utils.text import bot_texts
from app.utils.text.button_labels import button_label
from app.utils.text.default_texts import default_bot_text
from app.utils.text.glass import glass_text

KEY = "bt.menu_buy_service"
DEFAULT = "🛍 خرید سرویس"


def _button(text: str = "", text_en: str | None = None) -> SimpleNamespace:
    return SimpleNamespace(button_text=text, button_text_en=text_en)


def test_use_language_restores_the_previous_one():
    with use_language("en"):
        assert current_language() == "en"
        with use_language("fa"):
            assert current_language() == "fa"
        assert current_language() == "en"
    assert current_language() == "fa"


def test_language_set_for_one_update_does_not_leak_into_another():
    async def update(lang: str) -> str:
        set_current_language(lang)
        await asyncio.sleep(0)
        return current_language()

    async def run() -> list[str]:
        return await asyncio.gather(update("en"), update("fa"), update("en"))

    assert asyncio.run(run()) == ["en", "fa", "en"]


@pytest.mark.parametrize(
    ("button", "fa", "en"),
    [
        (None, DEFAULT, None),
        (_button("خرید"), "خرید", None),
        (_button("خرید", "Get a plan"), "خرید", "Get a plan"),
        (_button("", "Get a plan"), DEFAULT, "Get a plan"),
        (_button(glass_text("خرید"), "Get a plan"), glass_text("خرید"), glass_text("Get a plan")),
    ],
)
def test_button_label_per_language(button, fa, en):
    packaged = button_label(None, KEY, DEFAULT, "en")
    assert packaged != DEFAULT
    assert button_label(button, KEY, DEFAULT, "fa") == fa
    assert button_label(button, KEY, DEFAULT, "en") == (en or packaged)


def test_button_without_a_translation_keeps_the_admins_label():
    assert button_label(_button("دکمه"), "some.unknown.key", "default", "en") == "دکمه"


@pytest.mark.parametrize(("key", "default"), [(key, default) for key, default, _ in _HOME_BUTTON_SPECS])
def test_press_is_recognised_in_every_language(monkeypatch: pytest.MonkeyPatch, key: str, default: str):
    """Telegram sends a press as the label, so whatever the menu can show has to be accepted."""
    stored = _button("متن من", "My own label")
    monkeypatch.setattr(keyboards_crud, "_buttons_by_key", {key: stored})
    labels = asyncio.run(keyboards_crud.get_button_labels(key, default))
    for lang in ("fa", "en"):
        assert button_label(stored, key, default, lang) in labels
        # A keyboard drawn before the rename is still on the user's screen.
        assert button_label(None, key, default, lang) in labels


def _texts(monkeypatch: pytest.MonkeyPatch, rows: dict[tuple[str, str], str]) -> None:
    async def get_bot_text(self, key, lang=None):
        value = rows.get((key, lang or "fa"))
        return SimpleNamespace(value=value, banner_url=None, banner_position=None, lang=lang) if value else None

    async def get_text(self, key, lang=None):
        return rows.get((key, lang or "fa"))

    monkeypatch.setattr(bot_texts.BotTextCRUD, "get_bot_text", get_bot_text)
    monkeypatch.setattr(bot_texts.BotTextCRUD, "get_text", get_text)


def test_text_order_is_own_english_then_packaged_then_persian(monkeypatch: pytest.MonkeyPatch):
    key = "start_message"

    async def read(text_key: str = key) -> str:
        return await bot_texts.get_bot_text(key=text_key, default="default")

    with use_language("en"):
        _texts(monkeypatch, {(key, "fa"): "سلام", (key, "en"): "Hello"})
        assert asyncio.run(read()) == "Hello"
        _texts(monkeypatch, {(key, "fa"): "سلام"})
        assert asyncio.run(read()) == default_bot_text(key, "en")
        _texts(monkeypatch, {("custom_key", "fa"): "متن"})
        assert asyncio.run(read("custom_key")) == "متن"
        assert asyncio.run(read("missing_key")) == "default"
    _texts(monkeypatch, {(key, "fa"): "سلام", (key, "en"): "Hello"})
    assert asyncio.run(read()) == "سلام"


@pytest.mark.parametrize(
    ("enabled", "user_id", "stored", "expected"),
    [
        (False, 5, "en", "fa"),  # switched off: everybody gets the default again
        (True, 5, "en", "en"),
        (True, 5, None, "fa"),
        (False, 1, "en", "en"),  # an admin previews English before opening it
    ],
)
def test_language_of_a_user(monkeypatch: pytest.MonkeyPatch, enabled, user_id, stored, expected):
    async def get_settings(self):
        return SimpleNamespace(language_choice_mode=enabled)

    async def read_user(self, _user_id):
        return SimpleNamespace(language=stored)

    monkeypatch.setattr(user_language, "ADMIN_ID", [1])
    monkeypatch.setattr(user_language.SettingsManager, "get_settings", get_settings)
    monkeypatch.setattr(user_language.UserCRUD, "read_user", read_user)
    assert asyncio.run(user_language.get_user_language(user_id)) == expected
