"""Admin panel: English button labels and the per-language list of bot texts."""

from __future__ import annotations

from types import SimpleNamespace

import pytest

from app.models.panel.common import PanelRequest
from app.models.panel.keyboard import PanelKeyboardButtonSaveRequest
from app.models.panel.texts import PanelTextsRequest
from app.routers.panel import guard, keyboard, texts
from app.routers.panel.auth import PanelActor
from app.utils.text.default_texts import default_bot_text
from app.utils.text.glass import glass_text

KEY = "bt.menu_buy_service"


@pytest.fixture(autouse=True)
def actor(monkeypatch: pytest.MonkeyPatch):
    async def authenticate(**kwargs):
        return PanelActor(user_id=111111111, ip="127.0.0.1")

    async def no_audit(**kwargs):
        return None

    monkeypatch.setattr(guard, "authenticate_admin", authenticate)
    monkeypatch.setattr(keyboard.audit, "record", no_audit)


async def test_button_lists_both_labels(monkeypatch: pytest.MonkeyPatch) -> None:
    row = SimpleNamespace(
        button_key=KEY,
        button_text="خرید",
        button_text_en="Get a plan",
        button_style=None,
        button_icon=None,
        hidden=False,
        sort_row=None,
        sort_order=None,
    )

    async def get_all(self):
        return [row]

    async def get_settings(self):
        return None

    async def conditions():
        return {}

    monkeypatch.setattr(keyboard.KeyboardButtonCRUD, "get_all", get_all)
    monkeypatch.setattr(keyboard.SettingsManager, "get_settings", get_settings)
    monkeypatch.setattr(keyboard, "home_button_conditions", conditions)

    response = await keyboard.keyboard_overview(PanelRequest(), None)
    buttons = {button.key: button for button in response.buttons}
    assert (buttons[KEY].text, buttons[KEY].text_en) == ("خرید", "Get a plan")
    assert buttons["bt.menu_help"].text_en is None
    assert buttons["bt.menu_help"].default_text_en


@pytest.mark.parametrize(
    ("sent", "style", "saved", "saved_en"),
    [
        ({"text_en": " Get a plan "}, "", "خرید", "Get a plan"),
        ({"text_en": ""}, "", "خرید", ""),
        ({}, "", "خرید", None),  # a client that does not know the field must not wipe it
        ({"text_en": "Get a plan"}, "glass", glass_text("خرید"), "Get a plan"),
    ],
)
async def test_saving_a_button(monkeypatch: pytest.MonkeyPatch, sent, style, saved, saved_en) -> None:
    calls = []

    async def set_button(self, key, **fields):
        calls.append(fields)
        return True

    monkeypatch.setattr(keyboard.KeyboardButtonCRUD, "set_button", set_button)
    response = await keyboard.save_button(
        PanelKeyboardButtonSaveRequest(key=KEY, text="خرید", style=style, **sent), None
    )
    assert response.ok
    assert (calls[0]["button_text"], calls[0]["button_text_en"]) == (saved, saved_en)


async def test_texts_are_listed_per_language(monkeypatch: pytest.MonkeyPatch) -> None:
    def row(lang: str, value: str) -> SimpleNamespace:
        return SimpleNamespace(key="start_message", lang=lang, value=value, banner_url=None, banner_position=None)

    async def get_all(self):
        return [row("fa", "سلام"), row("en", "Hello")]

    monkeypatch.setattr(texts.BotTextCRUD, "get_all", get_all)

    async def entries(lang: str) -> dict:
        response = await texts.list_texts(PanelTextsRequest(lang=lang), None)
        return {entry.key: entry for section in response.sections for entry in section.entries}

    assert (await entries("fa"))["start_message"].value == "سلام"
    assert (await entries(""))["start_message"].value == "سلام"
    english = await entries("en")
    assert english["start_message"].value == "Hello"
    unset = english["help_message"]
    assert (unset.stored, unset.lang) == (False, "en")
    assert unset.default_value == default_bot_text("help_message", "en")
