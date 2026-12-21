"""A new user is asked for a language before anything else, and the /start they sent then carries on.

The middlewares and handlers are the real ones, on a SQLite database; only Telegram and Redis are faked.
"""

from __future__ import annotations

import asyncio
import contextlib
from types import SimpleNamespace
from typing import Any

import pytest
from sqlalchemy.ext.asyncio import create_async_engine
from telethon import events

import app.db.models  # noqa: F401  registers every table
from app import Kenzo
from app.db import redis as redis_module
from app.db.base import AsyncSessionLocal, Base, engine as app_engine
from app.db.crud import keyboards as keyboards_crud
from app.db.crud.settings import SettingsManager, invalidate_settings_cache
from app.db.crud.user import UserCRUD, add_user
from app.i18n import t
from app.services.billing.referral import build_referral_start_param
from app.services.users import language as users_language
from app.telegram.middlewares.base import StopPipeline
from app.telegram.middlewares.context import MiddlewareContext
from app.telegram.middlewares.language import LanguageMiddleware
from app.telegram.shared.utils import antispam_state, rate_limit
from app.telegram.state import store
from app.telegram.user import settings as user_settings
from app.telegram.user.start import language as start_language, messages as start_messages
from app.utils.text.default_texts import default_bot_text

NEW_USER = 500
REFERRER = 400


class FakeRedis:
    def __init__(self) -> None:
        self.values: dict[str, str] = {}
        self.hashes: dict[str, dict[str, str]] = {}

    async def get(self, key):
        return self.values.get(key)

    async def set(self, key, value, **_):
        self.values[key] = value

    async def delete(self, *keys):
        for key in keys:
            self.values.pop(key, None)
            self.hashes.pop(key, None)

    async def hget(self, key, field):
        return self.hashes.get(key, {}).get(field)

    async def hmget(self, key, fields):
        return [self.hashes.get(key, {}).get(field) for field in fields]

    async def hset(self, key, field=None, value=None, mapping=None):
        self.hashes.setdefault(key, {}).update(mapping or {field: value})

    async def hdel(self, key, *fields):
        for field in fields:
            self.hashes.get(key, {}).pop(field, None)

    async def expire(self, *_):
        return True


class Chat:
    """What the bot sent, and the updates a user can send it."""

    def __init__(self) -> None:
        self.sent: list[tuple[int, str, Any]] = []

    async def send(self, entity=None, message="", *, buttons=None, **_):
        self.sent.append((int(entity), message, buttons))
        return SimpleNamespace(id=len(self.sent), delete=_nothing)

    def message(self, user_id: int, text: str) -> SimpleNamespace:
        async def respond(message="", buttons=None, **kwargs):
            return await self.send(user_id, message, buttons=buttons)

        return SimpleNamespace(
            sender_id=user_id,
            chat_id=user_id,
            id=10,
            is_private=True,
            is_channel=False,
            is_group=False,
            message=SimpleNamespace(id=10, text=text, message=text, action=None, contact=None),
            respond=respond,
            reply=respond,
        )

    def press(self, user_id: int, data: str) -> SimpleNamespace:
        event = self.message(user_id, "")
        del event.message
        event.client = Kenzo
        event.data = data.encode()
        event.edit = event.respond
        event.delete = event.answer = event.get_sender = event.get_chat = _nothing
        return event


async def _nothing(*_, **__):
    return None


@pytest.fixture
def chat(monkeypatch: pytest.MonkeyPatch, tmp_path):
    chat = Chat()
    redis = FakeRedis()

    async def get_redis():
        return redis

    monkeypatch.setattr(store, "get_redis", get_redis)
    monkeypatch.setattr(redis_module, "get_redis", get_redis)
    monkeypatch.setattr(Kenzo, "send_message", chat.send)
    monkeypatch.setattr(start_messages, "send_log_message", _nothing)
    monkeypatch.setattr(rate_limit, "_last_callback_time", {})
    for name in ("user_last_message_time", "user_last_event_id", "user_blocked_until", "user_spam_events"):
        monkeypatch.setattr(antispam_state, name, {})

    engine = create_async_engine(f"sqlite+aiosqlite:///{tmp_path / 'bot.db'}")

    async def setup():
        async with engine.begin() as conn:
            await conn.run_sync(Base.metadata.create_all)
        await SettingsManager().add_default_settings()

    # Every module shares this one sessionmaker, so rebinding it covers the whole app.
    AsyncSessionLocal.configure(bind=engine)
    _forget_caches()
    asyncio.run(setup())
    yield chat
    asyncio.run(engine.dispose())
    AsyncSessionLocal.configure(bind=app_engine)
    _forget_caches()


def _forget_caches() -> None:
    invalidate_settings_cache()
    keyboards_crud.invalidate_keyboard_button_cache()
    store._step_local.clear()


async def _enable() -> None:
    await SettingsManager().update_setting(1, language_choice_mode=True)


async def _deliver(event, handler, kind: str = "newmessage") -> bool:
    """Run one update like the dispatcher does. False when the language question stopped it."""
    ctx = MiddlewareContext(event=event, kind=kind, user_id=event.sender_id, is_private=True, event_id=event.id)
    try:
        await LanguageMiddleware().before(ctx)
    except StopPipeline:
        return False
    with contextlib.suppress(events.StopPropagation):
        await handler(event)
    return True


async def _start(chat: Chat, text: str = "/start", user_id: int = NEW_USER) -> bool:
    return await _deliver(chat.message(user_id, text), start_messages.start_command_handler)


async def _pick(chat: Chat, code: str, user_id: int = NEW_USER) -> None:
    await _deliver(chat.press(user_id, f"lang_pick.{code}"), start_language.language_pick_callback, "callback")


def _labels(buttons) -> set[str]:
    if buttons is None:
        return set()
    rows = buttons.rows if hasattr(buttons, "rows") else buttons
    labels = set()
    for row in rows:
        for button in row.buttons if hasattr(row, "buttons") else row:
            labels.add(getattr(button, "text", None) or button.button.text)
    return labels


def test_nobody_is_asked_while_the_setting_is_off(chat: Chat) -> None:
    async def run():
        assert await _start(chat)
        return await UserCRUD().read_user(NEW_USER)

    user = asyncio.run(run())
    assert user.language == "fa"
    assert t("language.choice_prompt") not in [message for _, message, _ in chat.sent]


@pytest.mark.parametrize("lang", ["fa", "en"])
def test_new_user_chooses_and_gets_the_menu_in_that_language(chat: Chat, lang: str) -> None:
    async def run():
        await _enable()
        assert not await _start(chat)
        assert await UserCRUD().read_user(NEW_USER) is None
        assert [message for _, message, _ in chat.sent] == [t("language.choice_prompt")]
        chat.sent.clear()
        await _pick(chat, lang)
        return await UserCRUD().read_user(NEW_USER)

    user = asyncio.run(run())
    assert user.language == lang
    messages = [message for _, message, _ in chat.sent]
    assert default_bot_text("start_message", lang) in messages
    labels = set().union(*(_labels(buttons) for _, _, buttons in chat.sent))
    assert t("buttons.bt.menu_support", lang) in labels
    assert t("buttons.bt.menu_support", "en" if lang == "fa" else "fa") not in labels


def test_referral_survives_the_question(chat: Chat) -> None:
    async def run():
        await _enable()
        await add_user(REFERRER, "start")
        assert not await _start(chat, f"/start {build_referral_start_param(REFERRER)}")
        # Pressing /start again instead of answering must not lose who invited them.
        assert not await _start(chat)
        await _pick(chat, "en")
        return await UserCRUD().read_user(NEW_USER)

    user = asyncio.run(run())
    assert (user.ref, user.language) == (REFERRER, "en")


def test_reserved_deep_link_opens_its_own_screen(chat: Chat, monkeypatch: pytest.MonkeyPatch) -> None:
    opened = []

    async def buy(event):
        opened.append(event.message.text)
        raise events.StopPropagation

    monkeypatch.setitem(start_language._RESERVED_HANDLERS, "buy", buy)

    async def run():
        await _enable()
        assert not await _start(chat, "/start buy")
        await _pick(chat, "en")
        return await UserCRUD().read_user(NEW_USER)

    assert asyncio.run(run()).language == "en"
    assert opened == ["/start buy"]


def test_existing_user_is_never_asked_and_can_change_later(chat: Chat) -> None:
    async def run():
        await add_user(NEW_USER, "start", language="fa")
        await _enable()
        assert await _start(chat)
        before = [message for _, message, _ in chat.sent]
        chat.sent.clear()

        await _deliver(chat.message(NEW_USER, "/language"), user_settings.language_command_handler)
        press = chat.press(NEW_USER, "user_setting.set_language.en")
        await _deliver(press, user_settings.callback_user_settings, "callback")
        return before, await UserCRUD().read_user(NEW_USER)

    before, user = asyncio.run(run())
    assert t("language.choice_prompt") not in before
    assert user.language == "en"
    messages = [message for _, message, _ in chat.sent]
    assert t("language.changed", "en") in messages
    assert messages[-1] == default_bot_text("start_message", "en")


def test_switching_the_setting_off_returns_everyone_to_the_default(chat: Chat) -> None:
    async def run():
        await add_user(NEW_USER, "start", language="en")
        assert await _start(chat)
        # The choice is kept for when the admin turns it on again.
        return await UserCRUD().read_user(NEW_USER)

    assert asyncio.run(run()).language == "en"
    assert default_bot_text("start_message", "fa") in [message for _, message, _ in chat.sent]


def test_unknown_language_code_falls_back_to_the_default(chat: Chat) -> None:
    async def run():
        await _enable()
        assert not await _start(chat)
        await _pick(chat, "xx")
        return await UserCRUD().read_user(NEW_USER)

    assert asyncio.run(run()).language == "fa"


def test_flooding_new_user_gets_one_question(chat: Chat) -> None:
    async def run():
        await _enable()
        for message_id in (11, 12, 13):
            event = chat.message(NEW_USER, "hello")
            event.id = message_id
            assert not await _deliver(event, start_messages.start_command_handler)

    asyncio.run(run())
    messages = [message for _, message, _ in chat.sent]
    assert messages.count(t("language.choice_prompt")) == 1


@pytest.mark.parametrize("enabled", [True, False])
def test_old_question_pressed_by_registered_user(chat: Chat, monkeypatch: pytest.MonkeyPatch, enabled: bool) -> None:
    restarted = []

    async def start(event):
        restarted.append(event)

    monkeypatch.setattr(start_language, "start_command_handler", start)

    async def run():
        await add_user(NEW_USER, "start", language="en")
        if enabled:
            await _enable()
        await _pick(chat, "fa")
        return await UserCRUD().read_user(NEW_USER)

    user = asyncio.run(run())
    assert restarted == []
    # While the choice is off the saved language is kept for when it comes back.
    assert user.language == ("fa" if enabled else "en")
    assert default_bot_text("start_message", "fa") in [message for _, message, _ in chat.sent]


def test_admin_without_a_row_keeps_the_language_from_slash_language(
    chat: Chat, monkeypatch: pytest.MonkeyPatch
) -> None:
    monkeypatch.setattr(users_language, "ADMIN_ID", [NEW_USER])

    async def run():
        press = chat.press(NEW_USER, "user_setting.set_language.en")
        await _deliver(press, user_settings.callback_user_settings, "callback")
        return await UserCRUD().read_user(NEW_USER)

    user = asyncio.run(run())
    assert user is not None and user.language == "en"
    assert t("language.changed", "en") in [message for _, message, _ in chat.sent]
