"""User advanced settings menu and the QR-code text option."""

from __future__ import annotations

from telethon import Button, events
from telethon.tl.custom import Message

from app.db.crud.keyboards import get_button_labels
from app.db.crud.services import ServiceCRUD
from app.db.crud.settings import SettingsManager
from app.db.crud.user import UserCRUD, add_user, set_user_language
from app.i18n import current_language, normalize_language, set_current_language, t
from app.services.users.language import can_choose_language, get_user_language
from app.telegram.keyboards.common import is_keyboard_config_step
from app.telegram.keyboards.home import bhome_buttons, home_back_button
from app.telegram.keyboards.user_settings import (
    USER_LANGUAGE_MENU,
    USER_LANGUAGE_SET_PREFIX,
    create_buttons_row_count,
    create_buttons_row_size,
    create_buttons_user_language,
    create_buttons_user_settings,
)
from app.telegram.plugins import PluginContext
from app.telegram.shared.guards.channel_gate import ensure_channel_membership
from app.telegram.shared.guards.language_gate import language_pick_rows
from app.telegram.shared.utils.maintenance import bot_is_offline
from app.telegram.shared.utils.rate_limit import debounce_callback
from app.telegram.state import get_step, set_step
from app.telegram.user.start.helpers import fetch_welcome_text
from app.utils.formatting.dates import Time_Date
from app.utils.media.qrcode import create_qr_code
from app.utils.text.bot_texts import get_bot_text
from app.utils.text.default_texts import DEFAULT_BOT_TEXTS

MODULE_NAME = "user.settings"
MODULE_REQUIRED = True
MODULE_DESCRIPTION = "User advanced display settings"


async def _settings_buttons(user) -> list:
    """The settings keyboard, with the language row for whoever may change it."""
    choice = can_choose_language(user.id, await SettingsManager().get_settings())
    return create_buttons_user_settings(user, language_choice=choice)


async def _intro_text(lang: str) -> str:
    return await get_bot_text(
        key="advanced_settings_intro",
        default=DEFAULT_BOT_TEXTS["advanced_settings_intro"],
        lang=lang,
    )


async def _change_language(event: events.CallbackQuery.Event, code: str) -> None:
    lang = normalize_language(code)
    if await UserCRUD().read_user(event.sender_id) is None:
        await add_user(user_id=event.sender_id, step="home", time_s=Time_Date()["stamp"], language=lang)
    else:
        await set_user_language(event.sender_id, lang)
    set_current_language(lang)
    await set_step(event.sender_id, "home")
    await event.edit(t("language.changed", lang))
    # A reply keyboard only changes with a new message, so the menu is sent again.
    await event.respond(await fetch_welcome_text(lang), buttons=await bhome_buttons(event.sender_id, lang))


async def language_command_filter(event: Message) -> bool:
    if not event.is_private or (event.message.text or "").strip() != "/language":
        return False
    return not is_keyboard_config_step(await get_step(event.sender_id))


@bot_is_offline
async def language_command_handler(event: Message):
    """``/language`` works even when the admin hides the advanced settings button."""
    if can_choose_language(event.sender_id, await SettingsManager().get_settings()):
        lang = current_language()
        await event.respond(t("language.settings_prompt", lang), buttons=language_pick_rows(USER_LANGUAGE_SET_PREFIX))
    else:
        await event.respond(t("language.unavailable"))
    raise events.StopPropagation


async def advanced_settings_filter(event: Message) -> bool:
    if event.is_channel or not event.is_private:
        return False
    if await get_step(event.sender_id) == "ban":
        return False
    if is_keyboard_config_step(await get_step(event.sender_id)):
        return False

    msg = event.message.text or event.message.message or ""
    return msg in await get_button_labels("bt.menu_advanced_settings", "⚙️ تنظیمات پیشرفته")


@bot_is_offline
async def advanced_settings_handler(event: Message):
    if not await ensure_channel_membership(event):
        raise events.StopPropagation

    lang = await get_user_language(event.sender_id)
    is_callback = hasattr(event, "answer")
    user = await UserCRUD().read_user(event.sender_id)
    buttons = await _settings_buttons(user)
    adv_text = await _intro_text(lang)
    if is_callback:
        buttons = [*buttons, [home_back_button()]]
        try:
            await event.edit(adv_text, buttons=buttons)
        except Exception:
            await event.respond(adv_text, buttons=buttons)
    else:
        await event.respond(adv_text, buttons=buttons)
    await set_step(event.sender_id, "advanced_settings")
    raise events.StopPropagation


async def _qr_text_message_filter(event: Message) -> bool:
    if event.is_channel or not event.is_private:
        return False
    if await get_step(event.sender_id) != "qr_text":
        return False
    return bool((event.message.text or "").strip())


@bot_is_offline
async def qr_text_message_handler(event: Message):
    msg = event.message.text or ""
    if len(msg) > 512:
        await event.respond("متن شما بیش از حد طولانی است. حداکثر 512 کاراکتر مجاز است")
    else:
        qr_file = create_qr_code(text=msg, filename=f"qr_{event.sender_id}.png")
        await event.respond("🔲 بارکد شما", file=qr_file)
    user = await UserCRUD().read_user(event.sender_id)
    buttons = await _settings_buttons(user)
    await event.respond("تنظیمات پیشرفته", buttons=buttons)
    await set_step(event.sender_id, "advanced_settings")
    raise events.StopPropagation


@bot_is_offline
@debounce_callback()
async def callback_user_settings(event: events.CallbackQuery.Event):
    data = event.data.decode()
    user_id = event.sender_id
    user = await UserCRUD().read_user(user_id)
    lang = await get_user_language(user_id)
    if data == USER_LANGUAGE_MENU.decode() or data.startswith(USER_LANGUAGE_SET_PREFIX):
        # Answered before the service check below: choosing a language needs no service.
        if not can_choose_language(user_id, await SettingsManager().get_settings()):
            await event.answer(t("language.unavailable", lang), alert=True)
        elif data.startswith(USER_LANGUAGE_SET_PREFIX):
            await _change_language(event, data.removeprefix(USER_LANGUAGE_SET_PREFIX))
        else:
            await event.edit(t("language.settings_prompt", lang), buttons=create_buttons_user_language(lang))
        return
    if data == "user_setting.language_back":
        await event.edit(await _intro_text(lang), buttons=await _settings_buttons(user))
        return
    has_service = await ServiceCRUD().has_active_service(user_id)
    if data != "user_setting.back" and not has_service:
        await event.answer("⛔️ شما هیچ سرویس فعالی ندارید", alert=True)
        return
    if data == "user_setting.back":
        await set_step(event.sender_id, "home")
        await event.edit("تنظیمات پیشرفته بسته شد", buttons=await bhome_buttons(event.sender_id, lang))
        return
    if data == "user_setting.show_volume":
        await UserCRUD().update_user(event.sender_id, show_volume=not user.show_volume)
    elif data == "user_setting.show_panel":
        await UserCRUD().update_user(event.sender_id, show_panel=not user.show_panel)
    elif data == "user_setting.show_service_word":
        await UserCRUD().update_user(event.sender_id, show_service_word=not user.show_service_word)
    elif data == "user_setting.show_config_name":
        await UserCRUD().update_user(event.sender_id, show_config_name=not user.show_config_name)
    elif data == "user_setting.row_size_menu":
        buttons = create_buttons_row_size(user.service_buttons_per_row or 1)
        await event.edit("🕹 تعداد نمایش دکمه‌ها در هر ردیف از (چپ به راست) را انتخاب کنید", buttons=buttons)
        return
    elif data.startswith("user_setting.row_size."):
        if data.endswith("back"):
            buttons = await _settings_buttons(user)
            await event.edit("تنظیمات نمایش سرویس", buttons=buttons)
            return
        try:
            value = int(data.rsplit(".", 1)[1])
            if 1 <= value <= 8:
                await UserCRUD().update_user(event.sender_id, service_buttons_per_row=value)
        except ValueError:
            pass
    elif data == "user_setting.row_count_menu":
        buttons = create_buttons_row_count(user.service_button_rows or 1)
        await event.edit("🕹 تعداد نمایش دکمه‌ها در هر ردیف از (بالا به پایین) را انتخاب کنید", buttons=buttons)
        return
    elif data.startswith("user_setting.row_count."):
        if data.endswith("back"):
            buttons = await _settings_buttons(user)
            await event.edit("تنظیمات نمایش سرویس", buttons=buttons)
            return
        try:
            value = int(data.rsplit(".", 1)[1])
            if 1 <= value <= 20:
                await UserCRUD().update_user(event.sender_id, service_button_rows=value)
        except ValueError:
            pass
    elif data == "user_setting.qr_text":
        await set_step(event.sender_id, "qr_text")
        await event.edit(
            "متن خود را ارسال کنید تا بارکد ساخته شود",
            buttons=[Button.inline("بازگشت", b"user_setting.qr_text.back")],
        )
        return
    elif data == "user_setting.qr_text.back":
        await set_step(event.sender_id, "advanced_settings")
        buttons = await _settings_buttons(user)
        await event.edit("تنظیمات نمایش سرویس", buttons=buttons)
        return
    user = await UserCRUD().read_user(event.sender_id)
    buttons = await _settings_buttons(user)
    await event.edit("تنظیمات نمایش سرویس", buttons=buttons)


def setup(kenzo: PluginContext) -> None:
    kenzo.add_event_handler(
        language_command_handler,
        events.NewMessage(incoming=True, func=language_command_filter),
    )
    kenzo.add_event_handler(
        advanced_settings_handler,
        events.NewMessage(incoming=True, func=advanced_settings_filter),
    )
    kenzo.add_event_handler(
        qr_text_message_handler,
        events.NewMessage(incoming=True, func=_qr_text_message_filter),
    )
    kenzo.add_event_handler(
        callback_user_settings,
        events.CallbackQuery(pattern=rb"user_setting\..*"),
    )
