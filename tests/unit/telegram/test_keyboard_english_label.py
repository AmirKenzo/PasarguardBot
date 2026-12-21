from __future__ import annotations

import asyncio
from types import SimpleNamespace
from typing import Any, ClassVar

import pytest
from telethon import events

from app.telegram.admin.settings import messages as settings_messages
from app.telegram.keyboards.customization import create_keyboard_button_config_submenu, keyboard_button_config_text
from app.utils.text.button_labels import packaged_button_label

ADMIN = 1
KEY = "bt.menu_support"


def test_config_text_shows_custom_english_label() -> None:
    button = SimpleNamespace(button_text="پشتیبانی", button_text_en="Help desk", button_style=None, button_icon=None)
    assert "Help desk" in keyboard_button_config_text(KEY, button)


def test_config_text_shows_packaged_english_label_when_unset() -> None:
    default_en = packaged_button_label(KEY, "en")
    assert default_en
    assert default_en in keyboard_button_config_text(KEY, None)


def test_submenu_has_english_edit_button() -> None:
    data = [button.type.data.decode() for row in create_keyboard_button_config_submenu(KEY, 2) for button in row]
    assert f"keyboard_btn_edit_text_en:{KEY}:2" in data


class FakeCRUD:
    calls: ClassVar[list[tuple[str, dict[str, Any]]]] = []

    async def set_button(self, button_key: str, **kwargs: Any) -> bool:
        FakeCRUD.calls.append(("set_button", {"key": button_key, **kwargs}))
        return True

    async def set_button_text(self, button_key: str, button_text: str, description: str | None = None) -> bool:
        FakeCRUD.calls.append(("set_button_text", {"key": button_key, "button_text": button_text}))
        return True


@pytest.fixture
def run_step(monkeypatch: pytest.MonkeyPatch):
    state: dict[str, Any] = {}
    FakeCRUD.calls = []

    async def get_step(user_id: int) -> str | None:
        return state.get("step")

    async def set_step(user_id: int, step: str, ttl: int | None = None) -> None:
        state["step"] = step

    async def get_data(user_id: int, key: str) -> Any:
        return None

    async def set_data(user_id: int, key: str, value: Any, ttl: int | None = None) -> None:
        return None

    async def config_view(button_key: str, page: int, keyboard_crud=None):
        return "", []

    monkeypatch.setattr(settings_messages, "get_step", get_step)
    monkeypatch.setattr(settings_messages, "set_step", set_step)
    monkeypatch.setattr(settings_messages, "get_data", get_data)
    monkeypatch.setattr(settings_messages, "set_data", set_data)
    monkeypatch.setattr(settings_messages, "KeyboardButtonCRUD", FakeCRUD)
    monkeypatch.setattr(settings_messages, "create_keyboard_button_config_view", config_view)

    def run(step: str, text: str) -> list[tuple[str, dict[str, Any]]]:
        state["step"] = step
        replies: list[str] = []

        async def respond(message: str = "", **_: Any) -> None:
            replies.append(message)

        event = SimpleNamespace(sender_id=ADMIN, message=SimpleNamespace(text=text), respond=respond)

        async def go() -> None:
            with pytest.raises(events.StopPropagation):
                await settings_messages.message_handler_settings_admin(event)

        asyncio.run(go())
        assert state["step"] == "panel"
        return FakeCRUD.calls

    return run


@pytest.mark.parametrize(
    ("text", "saved"),
    [("Help desk", "Help desk"), ("「 Help desk」", "Help desk"), ("/skip", "")],
)
def test_english_step_saves_english_label(run_step, text: str, saved: str) -> None:
    assert run_step(f"edit_keyboard:{KEY}:1:en", text) == [("set_button", {"key": KEY, "button_text_en": saved})]


def test_persian_step_still_saves_persian_label(run_step) -> None:
    assert run_step(f"edit_keyboard:{KEY}:1", "پشتیبانی") == [
        ("set_button_text", {"key": KEY, "button_text": "پشتیبانی"})
    ]
