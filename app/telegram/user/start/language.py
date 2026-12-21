"""The answer to the first-run language question; the question itself is in ``shared/guards/language_gate``."""

from __future__ import annotations

import contextlib
from types import SimpleNamespace

from telethon import events

from app.db.crud.settings import SettingsManager
from app.db.crud.user import UserCRUD, add_user, set_user_language
from app.i18n import normalize_language, set_current_language, t
from app.services.users.language import can_choose_language
from app.telegram.keyboards.home import bhome_buttons
from app.telegram.shared.guards.channel_gate import extract_start_param, is_reserved_start_param
from app.telegram.shared.guards.language_gate import LANGUAGE_PICK_PREFIX, PENDING_START_KEYS
from app.telegram.shared.utils.maintenance import bot_is_offline
from app.telegram.shared.utils.rate_limit import debounce_callback
from app.telegram.state import delete_data_many, get_data_many
from app.telegram.user.balance.messages import menu_add_balance_handler
from app.telegram.user.shop.messages import buy_service_handler
from app.telegram.user.start.helpers import fetch_welcome_text
from app.telegram.user.start.messages import start_command_handler
from app.telegram.user.trial import free_trial_handler
from app.utils.formatting.dates import Time_Date

# Deep links that other modules answer instead of the welcome menu.
_RESERVED_HANDLERS = {
    "buy": buy_service_handler,
    "free": free_trial_handler,
    "charge": menu_add_balance_handler,
}


class _ResumedStart:
    """The /start the question interrupted, in the shape its handlers expect.

    Deliberately not a forwarding proxy: the handlers look for ``answer``, ``edit`` or ``data`` to
    detect a button press, and this one has to behave like the message the user sent.
    """

    is_private = True
    is_channel = False
    is_group = False

    def __init__(self, event: events.CallbackQuery.Event, text: str, message_id: int):
        self.sender_id = event.sender_id
        self.chat_id = event.chat_id
        self.client = event.client
        self.id = message_id
        self.message = SimpleNamespace(id=message_id, text=text, message=text, action=None, contact=None)
        self.respond = event.respond
        self.reply = event.respond
        self.get_sender = event.get_sender
        self.get_chat = event.get_chat


@bot_is_offline
@debounce_callback()
async def language_pick_callback(event: events.CallbackQuery.Event):
    user_id = event.sender_id
    choice_allowed = can_choose_language(user_id, await SettingsManager().get_settings())
    if not choice_allowed:
        # Switched off while the question was on the screen: carry on in the default language.
        await event.answer(t("language.unavailable"), alert=True)
        lang = normalize_language(None)
    else:
        lang = normalize_language(event.data.decode().removeprefix(LANGUAGE_PICK_PREFIX))
    set_current_language(lang)

    pending = await get_data_many(user_id, PENDING_START_KEYS)
    await delete_data_many(user_id, PENDING_START_KEYS)
    with contextlib.suppress(Exception):
        await event.delete()

    if await UserCRUD().read_user(user_id) is not None:
        if choice_allowed:
            await set_user_language(user_id, lang)
        await event.respond(await fetch_welcome_text(lang), buttons=await bhome_buttons(user_id, lang))
        raise events.StopPropagation

    text = str(pending.get(PENDING_START_KEYS[0]) or "/start")
    start = _ResumedStart(event, text, int(pending.get(PENDING_START_KEYS[1]) or 0))
    param = (extract_start_param(start) or "").lower()
    if is_reserved_start_param(param):
        await add_user(user_id=user_id, step="start", time_s=Time_Date()["stamp"], language=lang)
        await _RESERVED_HANDLERS[param](start)
    else:
        # Registers the user too, with the referral of the link they came from.
        await start_command_handler(start)
    raise events.StopPropagation


def register(client):
    client.add_event_handler(
        language_pick_callback,
        events.CallbackQuery(func=lambda event: (event.data or b"").startswith(LANGUAGE_PICK_PREFIX.encode())),
    )
