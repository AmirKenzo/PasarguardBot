"""Which language the bot answers a user in."""

from __future__ import annotations

from typing import Any

from app.db.crud.settings import SettingsManager
from app.db.crud.user import UserCRUD
from app.i18n import DEFAULT_LANGUAGE, current_language, normalize_language
from config import ADMIN_ID


def language_choice_enabled(setting: Any) -> bool:
    """Whether users may pick a language; while off, the bot speaks its default one."""
    return bool(setting is not None and getattr(setting, "language_choice_mode", False))


def can_choose_language(user_id: int | None, setting: Any) -> bool:
    """Admins may switch even while the choice is off, to check the texts before opening it to users."""
    return language_choice_enabled(setting) or user_id in ADMIN_ID


async def get_user_language(user_id: int | None) -> str:
    """The language to write to ``user_id`` in."""
    if not user_id or not can_choose_language(user_id, await SettingsManager().get_settings()):
        return DEFAULT_LANGUAGE
    info = await UserCRUD().read_user(user_id)
    if info is None:
        # Not saved yet: /start is still running for somebody who just answered the language question.
        return current_language()
    return normalize_language(info.language)
