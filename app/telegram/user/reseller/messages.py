"""Message handlers for user reseller flows."""

from telethon import events
from telethon.tl.custom import Message

from app.db.crud.keyboards import get_button_labels
from app.db.crud.reseller_accounts import ResellerAccountCRUD
from app.db.crud.settings import SettingsManager
from app.services.reseller.purchase import buy_reseller_open
from app.telegram.keyboards import reseller as rs_buttons
from app.telegram.keyboards.home import home_back_button
from app.telegram.shared.utils.maintenance import bot_is_offline
from app.telegram.state import delete_data, get_step, set_step
from app.telegram.user.reseller import states
from app.telegram.user.reseller.bot_reseller import my_rows
from app.telegram.user.reseller.helpers import get_reseller_text, show_reseller_panel_picker
from app.telegram.user.reseller.keyboards import build_my_resellers_list_buttons
from app.telegram.user.reseller.states import RESELLER_FLOW_MSG_KEY
from app.utils.text.default_texts import DEFAULT_BOT_TEXTS


async def _send_my_resellers_list(event: Message) -> None:
    is_callback = hasattr(event, "answer")
    accounts = await ResellerAccountCRUD().get_accounts_by_user(event.sender_id)
    bot_rows = await my_rows(event.sender_id)
    if not accounts and not bot_rows:
        settings = await SettingsManager().get_settings()
        buttons = []
        if await buy_reseller_open(settings):
            buttons.append([await rs_buttons.rs_buy_start_button()])
        if is_callback:
            buttons.append([home_back_button()])
        text = await get_reseller_text(
            "reseller_my_list_empty",
            DEFAULT_BOT_TEXTS["reseller_my_list_empty"],
            event.sender_id,
        )
        if is_callback:
            try:
                await event.edit(text, buttons=buttons or None)
                return
            except Exception:
                pass
        await event.respond(text, buttons=buttons or None)
        return

    text = await get_reseller_text(
        "reseller_my_list_intro",
        DEFAULT_BOT_TEXTS["reseller_my_list_intro"],
        event.sender_id,
        count=str(len(accounts) + len(bot_rows)),
    )
    buttons = [*bot_rows, *await build_my_resellers_list_buttons(accounts)]
    if is_callback:
        buttons = [*buttons, [home_back_button()]]
        try:
            await event.edit(text, buttons=buttons)
            return
        except Exception:
            pass
    await event.respond(text, buttons=buttons)


@bot_is_offline
async def reseller_menu_message(event: Message):
    if not event.is_private:
        return
    msg = (event.message.text or "").strip()
    buy_labels = await get_button_labels("bt.menu_buy_reseller", states.RESELLER_MENU_MESSAGE)
    my_labels = await get_button_labels("bt.menu_my_resellers", states.MY_RESELLERS_MESSAGE)
    settings = await SettingsManager().get_settings()

    if msg in buy_labels:
        if not await buy_reseller_open(settings):
            await event.respond("⛔️ فروش توسط ادمین بسته است.")
            return
        step = (await get_step(event.sender_id)) or ""
        if step == "panel" or step.startswith("reseller_plan_"):
            await set_step(event.sender_id, "home")
        await delete_data(event.sender_id, RESELLER_FLOW_MSG_KEY)
        await show_reseller_panel_picker(event)
        return

    if msg in my_labels:
        await _send_my_resellers_list(event)


async def _reseller_menu_filter(event: Message) -> bool:
    if not event.is_private or not event.message.text:
        return False
    msg = event.message.text.strip()
    buy_labels = await get_button_labels("bt.menu_buy_reseller", states.RESELLER_MENU_MESSAGE)
    my_labels = await get_button_labels("bt.menu_my_resellers", states.MY_RESELLERS_MESSAGE)
    return msg in buy_labels | my_labels


def register(client):
    client.add_event_handler(
        reseller_menu_message,
        events.NewMessage(incoming=True, func=_reseller_menu_filter),
    )
