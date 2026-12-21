"""Asking a new user which language the bot should speak."""

from __future__ import annotations

from telethon.tl.types import KeyboardInlineButtonRow, ReplyInlineMarkup

from app.i18n import SUPPORTED_LANGUAGES, t
from app.telegram.keyboards.common import styled_callback_button
from app.telegram.shared.guards.channel_gate import extract_start_param, get_message_text
from app.telegram.state import get_data_many, set_data_many

LANGUAGE_PICK_PREFIX = "lang_pick."

# The message the question interrupted. Its deep-link parameter (referral, gift, discount) must
# survive the question, so /start can carry on with it once the user has answered.
PENDING_START_KEYS = ("lang_start_text", "lang_start_msg")

# Each language is named in itself, so nobody has to read another one to find their own.
LANGUAGE_NAMES: dict[str, str] = {"fa": "فارسی 🇮🇷", "en": "English 🇬🇧"}


def language_pick_rows(prefix: str) -> list[list]:
    return [[styled_callback_button(LANGUAGE_NAMES[code], f"{prefix}{code}") for code in SUPPORTED_LANGUAGES]]


async def ask_language(event) -> None:
    """Send the language question, remembering the /start that triggered it."""
    param = extract_start_param(event)
    pending = await get_data_many(event.sender_id, PENDING_START_KEYS)
    # A plain /start pressed again must not wipe the parameter of the first one.
    if param or not pending.get(PENDING_START_KEYS[0]):
        text = f"/start {param}" if param else get_message_text(event)
        await set_data_many(event.sender_id, dict(zip(PENDING_START_KEYS, (text, event.id), strict=True)))
    await event.respond(
        t("language.choice_prompt"),
        buttons=ReplyInlineMarkup([KeyboardInlineButtonRow(row) for row in language_pick_rows(LANGUAGE_PICK_PREFIX)]),
    )
