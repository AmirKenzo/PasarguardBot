"""Home keyboard builders — reply (physical) or inline ("glass") buttons."""

import asyncio

from telethon import Button
from telethon.tl.types import KeyboardButtonRow, ReplyKeyboardMarkup

from app.db.crud.bot_reseller import BotResellerCRUD
from app.db.crud.keyboards import KeyboardButtonCRUD
from app.db.crud.panels import PanelsManager
from app.db.crud.settings import SettingsManager
from app.db.crud.user import UserCRUD
from app.db.models.settings import DEFAULT_HOME_MENU_SETTINGS
from app.services.panels.settings import panel_reseller_sale_enabled, panel_shop_sale_enabled
from app.services.panels.trials import admin_unlimited_trial, trial_offered, trial_panels
from app.services.reseller.purchase import bot_reseller_sale_open
from app.services.users.language import get_user_language
from app.telegram.shared.utils.miniapp import miniapp_url
from config import ADMIN_ID, DISABLE_UPTIME_BUTTONS, LINK_UPTIME_BUTTONS, WEBAPP_URL

from .common import (
    _get_keyboard_button_config,
    styled_callback_button,
    styled_reply_button,
    styled_simple_webview_button,
    styled_webview_button,
)

bhome = [
    [Button.text("🔑 سرویس های من", resize=True), Button.text("🛍 خرید سرویس")],
    [Button.text("🙍 پروفایل من"), Button.text("💰 افزایش موجودی")],
    [Button.text("☎️ پشتیبانی"), Button.text("📚 راهنما")],
]


_HOME_BUTTON_SPECS: tuple[tuple[str, str, dict], ...] = (
    ("bt.menu_my_services", "🔑 سرویس های من", {"default_style": "primary", "default_icon": 5895443668663275064}),
    ("bt.menu_get_trial", "🎁 دریافت تست", {}),
    (
        "bt.menu_buy_service",
        "🛍 خرید سرویس",
        {"default_style": "success", "default_icon": 5373052667671093676},
    ),
    ("bt.menu_profile", "🙍 پروفایل من", {}),
    ("bt.menu_add_balance", "💰 افزایش موجودی", {}),
    ("bt.menu_support", "☎️ پشتیبانی", {}),
    ("bt.menu_uptime", "🔋 وضعیت سرویس ها", {}),
    ("bt.menu_help", "📚 راهنما", {}),
    ("bt.menu_advanced_settings", "⚙️ تنظیمات پیشرفته", {}),
    ("bt.menu_admin_panel", "⚙️ پنل مدیریت", {}),
    ("bt.menu_buy_reseller", "🏢 خرید پنل نمایندگی", {"default_style": "success"}),
    ("bt.menu_my_resellers", "📋 نمایندگی‌های من", {"default_style": "primary"}),
    ("bt.menu_miniapp", "🚀 ورود به اپلیکیشن", {"default_style": "primary"}),
)


# Row layout used when the admin has not defined one in the web panel.
DEFAULT_HOME_LAYOUT: tuple[tuple[str, ...], ...] = (
    ("bt.menu_miniapp",),
    ("bt.menu_get_trial",),
    ("bt.menu_my_services", "bt.menu_buy_service"),
    ("bt.menu_my_resellers", "bt.menu_buy_reseller"),
    ("bt.menu_profile", "bt.menu_add_balance"),
    ("bt.menu_support", "bt.menu_uptime", "bt.menu_help"),
    ("bt.menu_advanced_settings",),
    ("bt.menu_admin_panel",),
)

HOME_BUTTON_KEYS: tuple[str, ...] = tuple(key for row in DEFAULT_HOME_LAYOUT for key in row)


def current_home_layout(placement: dict[str, tuple[int, int]]) -> list[list[str]]:
    """Rows of home keys from ``{key: (row, order)}``; the built-in layout when nothing is placed.

    A home button the admin never placed goes to its own trailing row.
    """
    if not placement:
        return [list(row) for row in DEFAULT_HOME_LAYOUT]
    rows: dict[int, list[tuple[int, str]]] = {}
    for key, (row_index, order) in placement.items():
        rows.setdefault(int(row_index), []).append((int(order), key))
    layout = [[key for _, key in sorted(items)] for _, items in sorted(rows.items())]
    seen = {key for row in layout for key in row}
    layout.extend([key] for key in HOME_BUTTON_KEYS if key not in seen)
    return layout


# ``app.telegram.user.start.home_inline``.
_INLINE_CALLBACK_KEYS: dict[str, str] = {
    "bt.menu_get_trial": "trial",
    "bt.menu_my_services": "services",
    "bt.menu_buy_service": "buy_service",
    "bt.menu_my_resellers": "my_resellers",
    "bt.menu_buy_reseller": "buy_reseller",
    "bt.menu_profile": "profile",
    "bt.menu_add_balance": "add_balance",
    "bt.menu_support": "support",
    "bt.menu_help": "help",
    "bt.menu_advanced_settings": "advanced_settings",
    "bt.menu_admin_panel": "admin_panel",
}


def _home_menu_enabled(setting, attr: str) -> bool:
    """Return home-menu toggle value; missing settings default to ON."""
    default = bool(DEFAULT_HOME_MENU_SETTINGS.get(attr, True))
    if setting is None:
        return default
    return bool(getattr(setting, attr, default))


def home_back_button():
    """Inline "back to home" button for glass-mode sub-screens (callback data `home.back`)."""
    return styled_callback_button("🏠 بازگشت", "home.back")


# Reason codes for a home button that cannot render whatever the admin's
# visibility switch says. The web panel shows these so a button held back by
# configuration is not mistaken for a broken switch.
CONDITION_OK = ""

# Telegram refuses a web-view button on a plain-http address and fails the whole
# message, so the mode can only take effect once the WebApp has a real URL.
MINIAPP_READY = WEBAPP_URL.startswith("https://")


MINIAPP_MODE_OFF = "off"
MINIAPP_MODE_ONLY = "only"
MINIAPP_MODE_BUTTON = "button"
MINIAPP_MODES: tuple[str, ...] = (MINIAPP_MODE_OFF, MINIAPP_MODE_ONLY, MINIAPP_MODE_BUTTON)


def stored_miniapp_mode(setting) -> str:
    """The admin's choice, whether or not the WebApp URL can honour it yet."""
    if setting is None:
        return MINIAPP_MODE_OFF
    mode = str(getattr(setting, "miniapp_mode", MINIAPP_MODE_OFF) or MINIAPP_MODE_OFF)
    if mode not in MINIAPP_MODES:
        mode = MINIAPP_MODE_OFF
    if mode == MINIAPP_MODE_OFF and bool(getattr(setting, "miniapp_only_mode", False)):
        return MINIAPP_MODE_ONLY
    return mode


def miniapp_mode(setting) -> str:
    """The mode in effect: anything but "off" needs an https WebApp URL."""
    return stored_miniapp_mode(setting) if MINIAPP_READY else MINIAPP_MODE_OFF


def miniapp_only_active(setting) -> bool:
    """Whether the bot should answer with the mini app instead of its own menu."""
    return miniapp_mode(setting) == MINIAPP_MODE_ONLY


async def home_button_conditions() -> dict[str, str]:
    """Return ``{button key: reason it cannot render}``, empty meaning it can.

    Answers "could this button appear for anyone right now", so per-user state
    (whether this particular user already took a trial, whether they are an
    admin) is deliberately left out — the caller layers that on top.
    """
    setting = await SettingsManager().get_settings()
    panels = await PanelsManager().get_all_panels()
    shop_sale = any(panel_shop_sale_enabled(panel) for panel in panels)
    reseller_sale = (
        bool(setting and setting.reseller_sale_mode) and any(panel_reseller_sale_enabled(panel) for panel in panels)
    ) or await bot_reseller_sale_open(setting)
    trial_ready = await trial_offered(setting)

    def gate(ok: bool, reason: str) -> str:
        return CONDITION_OK if ok else reason

    if miniapp_only_active(setting):
        # Every menu button is held back by the mode, not by its own switch; the
        # keyboard editor shows that rather than leaving the admin guessing.
        return dict.fromkeys(HOME_BUTTON_KEYS, "miniapp_only") | {
            "bt.menu_admin_panel": CONDITION_OK,
            "bt.menu_miniapp": CONDITION_OK,
        }

    return {
        "bt.menu_get_trial": gate(trial_ready, "trial_off"),
        "bt.menu_my_services": gate(shop_sale, "no_shop_panel"),
        "bt.menu_buy_service": gate(shop_sale, "no_shop_panel"),
        "bt.menu_my_resellers": gate(reseller_sale, "reseller_sale_off"),
        "bt.menu_buy_reseller": gate(reseller_sale, "reseller_sale_off"),
        "bt.menu_profile": gate(_home_menu_enabled(setting, "profile_mode"), "setting_off"),
        "bt.menu_add_balance": CONDITION_OK,
        "bt.menu_support": gate(_home_menu_enabled(setting, "support_mode"), "setting_off"),
        "bt.menu_uptime": gate(not DISABLE_UPTIME_BUTTONS, "uptime_disabled"),
        "bt.menu_help": gate(_home_menu_enabled(setting, "help_mode"), "setting_off"),
        "bt.menu_advanced_settings": gate(_home_menu_enabled(setting, "advanced_settings_mode"), "setting_off"),
        "bt.menu_admin_panel": CONDITION_OK,
        "bt.menu_miniapp": gate(miniapp_mode(setting) == MINIAPP_MODE_BUTTON, "miniapp_off"),
    }


def _layout_rows(layout: dict[str, tuple[int, int]]) -> list[tuple[str, ...]]:
    """Turn ``{key: (row, order)}`` into an ordered list of rows."""
    rows: dict[int, list[tuple[int, str]]] = {}
    for key, (row_index, order) in layout.items():
        rows.setdefault(row_index, []).append((order, key))
    return [tuple(key for _, key in sorted(items)) for _, items in sorted(rows.items())]


async def bhome_buttons(user_id, lang: str | None = None):
    """The home menu of ``user_id``, in their own language unless ``lang`` says otherwise."""
    lang = lang or await get_user_language(user_id)
    keyboard_crud = KeyboardButtonCRUD()
    await keyboard_crud.get_buttons_by_keys([key for key, _, _ in _HOME_BUTTON_SPECS])

    configs = {}
    for key, default, kwargs in _HOME_BUTTON_SPECS:
        configs[key] = await _get_keyboard_button_config(keyboard_crud, key, default, lang=lang, **kwargs)

    user_data, setting = await asyncio.gather(
        UserCRUD().read_user(user_id=user_id),
        SettingsManager().get_settings(),
    )
    inline_mode = bool(setting and setting.home_menu_inline_mode)
    is_admin = user_id in ADMIN_ID

    if miniapp_only_active(setting):
        menu_miniapp, menu_miniapp_style = configs["bt.menu_miniapp"]
        rows = [[styled_webview_button(menu_miniapp, miniapp_url(), menu_miniapp_style)]]
        if is_admin:
            menu_admin_panel, menu_admin_panel_style = configs["bt.menu_admin_panel"]
            rows.append([styled_callback_button(menu_admin_panel, "home.admin_panel", menu_admin_panel_style)])
        return rows

    conditions = await home_button_conditions()
    visible = {key: not reason for key, reason in conditions.items()}
    # Conditions that depend on who is looking.
    if admin_unlimited_trial(user_id, setting):
        visible["bt.menu_get_trial"] = bool(await trial_panels(setting))
    else:
        visible["bt.menu_get_trial"] = visible["bt.menu_get_trial"] and bool(user_data and user_data.tested == 0)
    visible["bt.menu_admin_panel"] = is_admin
    if not visible.get("bt.menu_my_resellers") and await BotResellerCRUD().has_approved_grant(user_id):
        visible["bt.menu_my_resellers"] = True

    def widget(key: str):
        text, style = configs[key]
        if key == "bt.menu_uptime":
            return styled_simple_webview_button(text, LINK_UPTIME_BUTTONS, style)
        if inline_mode:
            if key == "bt.menu_miniapp":
                return styled_webview_button(text, miniapp_url(), style)
            return styled_callback_button(text, f"home.{_INLINE_CALLBACK_KEYS[key]}", style)
        return styled_reply_button(text, style)

    layout = await keyboard_crud.get_home_layout()
    hidden = await keyboard_crud.get_hidden_keys()
    keys_by_row = _layout_rows(layout) if layout else DEFAULT_HOME_LAYOUT
    placed = {key for row in keys_by_row for key in row}
    keys_by_row = [*keys_by_row, *((key,) for key in HOME_BUTTON_KEYS if key not in placed)]

    bhome: list[list] = []
    for row_keys in keys_by_row:
        row = [widget(key) for key in row_keys if key not in hidden and visible.get(key) and key in configs]
        if row:
            bhome.append(row)

    if inline_mode:
        return bhome
    return ReplyKeyboardMarkup([KeyboardButtonRow(button) for button in bhome], resize=True)
