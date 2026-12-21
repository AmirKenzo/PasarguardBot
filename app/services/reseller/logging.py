"""Reseller activity: one call records the event in the DB and posts it to the log channel."""

from __future__ import annotations

from typing import TYPE_CHECKING, Any

from app.db.crud.panels import PanelsManager
from app.db.crud.reseller_events import ResellerEventCRUD
from app.db.crud.reseller_plans import ResellerPlanManager
from app.logger import LogType, get_logger
from app.services.billing.reseller_pricing import pricing_mode_label
from app.services.log_language import LogText, en_value
from app.telegram.shared.utils.logging import send_log_message
from app.utils.formatting.dates import timestamp_to_persian_expiry
from app.utils.formatting.traffic import format_size

if TYPE_CHECKING:
    from app.db.models.reseller_accounts import ResellerAccount

log = get_logger(__name__)

# ``reseller_events.kind`` values; the web app and admin panel label/filter by these.
EVENT_PURCHASE = "purchase"
EVENT_IMPORT = "import"
EVENT_RENEW = "renew"
EVENT_CAPACITY = "capacity"
EVENT_PAUSE = "pause"
EVENT_RESUME = "resume"
EVENT_ADMIN_PAUSE = "admin_pause"
EVENT_ADMIN_RESUME = "admin_resume"
EVENT_SUSPEND = "suspend"
EVENT_REACTIVATE = "reactivate"
EVENT_USAGE_CAP_SET = "usage_cap_set"
EVENT_USAGE_CAP_HIT = "usage_cap_hit"
EVENT_PASSWORD = "password"
EVENT_LOW_BALANCE = "low_balance"
EVENT_EXPIRY_REMINDER = "expiry_reminder"
EVENT_EXPIRE = "expire"
EVENT_PURGE = "purge"
EVENT_DELETE = "delete"
EVENT_EXTEND = "extend"
EVENT_MAX_USERS = "max_users"
EVENT_PRICE_CHANGE = "price_change"
EVENT_EXTRA_DAYS = "extra_days"
EVENT_EXTRA_VOLUME = "extra_volume"
EVENT_DATA_LIMIT = "data_limit"
EVENT_PLAN_CHANGE = "plan_change"
EVENT_PANEL_SYNC = "panel_sync"
EVENT_USAGE_FORGIVEN = "usage_forgiven"

EVENT_KINDS = (
    EVENT_PURCHASE,
    EVENT_IMPORT,
    EVENT_RENEW,
    EVENT_EXTEND,
    EVENT_CAPACITY,
    EVENT_EXTRA_DAYS,
    EVENT_EXTRA_VOLUME,
    EVENT_MAX_USERS,
    EVENT_DATA_LIMIT,
    EVENT_PLAN_CHANGE,
    EVENT_PANEL_SYNC,
    EVENT_USAGE_FORGIVEN,
    EVENT_PAUSE,
    EVENT_RESUME,
    EVENT_ADMIN_PAUSE,
    EVENT_ADMIN_RESUME,
    EVENT_SUSPEND,
    EVENT_REACTIVATE,
    EVENT_USAGE_CAP_SET,
    EVENT_USAGE_CAP_HIT,
    EVENT_PASSWORD,
    EVENT_LOW_BALANCE,
    EVENT_PRICE_CHANGE,
    EVENT_EXPIRY_REMINDER,
    EVENT_EXPIRE,
    EVENT_PURGE,
    EVENT_DELETE,
)
# Events whose ``data["amount"]`` was taken from the wallet as a one-off payment.
SALE_EVENT_KINDS = (EVENT_PURCHASE, EVENT_RENEW, EVENT_CAPACITY, EVENT_EXTRA_DAYS, EVENT_EXTRA_VOLUME)


# English for the reseller log channel. Reseller logs are built from a fixed set of titles, bold
# labels and a few values, so the English copy is the Persian one with these swapped in; anything
# not listed (names, codes, numbers) passes through unchanged.
_RESELLER_LOG_EN: tuple[tuple[str, str], ...] = tuple(
    sorted(
        (
            # titles
            ("⌛ انقضای نمایندگی", "⌛ Reseller account expired"),
            ("⏳ یادآوری انقضای نمایندگی", "⏳ Reseller expiry reminder"),
            ("⏸ غیرفعال\u200cسازی نمایندگی توسط کاربر", "⏸ Reseller account paused by the user"),
            ("▶️ فعال\u200cسازی نمایندگی توسط ادمین", "▶️ Reseller account resumed by an admin"),
            ("▶️ فعال\u200cسازی نمایندگی توسط کاربر", "▶️ Reseller account resumed by the user"),
            ("⚠️ هشدار پایین بودن موجودی", "⚠️ Low balance warning"),
            ("⚠️ یوزر نمایندگی ربات از پنل حذف شده بود", "⚠️ Bot reseller's user was already deleted from the panel"),
            ("⛔️ تعلیق به\u200cخاطر سقف مصرف", "⛔️ Suspended: usage cap reached"),
            ("⛔️ تعلیق نمایندگی", "⛔️ Reseller account suspended"),
            ("⛔️ غیرفعال\u200cسازی نمایندگی توسط ادمین", "⛔️ Reseller account paused by an admin"),
            ("⛔️ قطع نمایندگی ربات (موجودی)", "⛔️ Bot reseller cut off (balance)"),
            ("✅ تأیید نمایندگی ربات", "✅ Bot reseller approved"),
            ("✅ فعال\u200cسازی مجدد نمایندگی (خودکار)", "✅ Reseller account reactivated (automatic)"),
            ("🎁 بخشیدن مصرف کسرنشده توسط ادمین", "🎁 Unbilled usage forgiven by an admin"),
            ("👥 تغییر سقف یوزر توسط ادمین", "👥 User limit changed by an admin"),
            ("💎 تمدید نمایندگی", "💎 Reseller account renewed"),
            ("📅 تمدید رایگان نمایندگی توسط ادمین", "📅 Free reseller extension by an admin"),
            ("📢 خرید نمایندگی جدید", "📢 New reseller account bought"),
            ("📥 افزودن ادمین موجود", "📥 Existing panel admin added"),
            ("📦 تغییر حجم نمایندگی توسط ادمین", "📦 Reseller data changed by an admin"),
            ("📨 درخواست نمایندگی ربات", "📨 Bot reseller request"),
            ("🔁 تغییر پلن نمایندگی توسط ادمین", "🔁 Reseller plan changed by an admin"),
            ("🔄 همگام\u200cسازی نمایندگی با پنل توسط ادمین", "🔄 Reseller re-synced to the panel by an admin"),
            ("🔑 تغییر رمز نمایندگی", "🔑 Reseller password changed"),
            ("🗑 حذف خودکار نمایندگی منقضی", "🗑 Expired reseller account deleted automatically"),
            ("🗑 حذف نمایندگی", "🗑 Reseller account deleted"),
            ("نرخ پلن نمایندگی", "reseller plan rate"),
            ("🧩 خرید روز اضافه", "🧩 Extra days bought"),
            ("🧩 خرید حجم اضافه", "🧩 Extra data bought"),
            ("🧩 خرید یوزر اضافه", "🧩 Extra users bought"),
            ("💲 افزایش", "💲 Increase:"),
            ("💲 کاهش", "💲 Decrease:"),
            (" توسط ادمین", " by admin"),
            # bold labels
            ("<b>از:</b>", "<b>From:</b>"),
            ("<b>انجام\u200cدهنده:</b>", "<b>Done by:</b>"),
            ("<b>انقضا:</b>", "<b>Expires:</b>"),
            ("<b>بعد:</b>", "<b>After:</b>"),
            ("<b>تأیید:</b>", "<b>Approved by:</b>"),
            ("<b>جدید:</b>", "<b>New:</b>"),
            ("<b>حجم اضافه:</b>", "<b>Extra data:</b>"),
            ("<b>حجم اضافه\u200cشده:</b>", "<b>Data added:</b>"),
            ("<b>حجم بخشیده\u200cشده:</b>", "<b>Data forgiven:</b>"),
            ("<b>حجم خرید:</b>", "<b>Data bought:</b>"),
            ("<b>دلیل:</b>", "<b>Reason:</b>"),
            ("<b>دوام تخمینی:</b>", "<b>Estimated runway:</b>"),
            ("<b>روز اضافه:</b>", "<b>Extra days:</b>"),
            ("<b>روز اضافه\u200cشده:</b>", "<b>Days added:</b>"),
            ("<b>زمان ساخت:</b>", "<b>Created:</b>"),
            ("<b>سرویس:</b>", "<b>Service:</b>"),
            ("<b>سقف ترافیک:</b>", "<b>Traffic limit:</b>"),
            ("<b>سقف جدید:</b>", "<b>New cap:</b>"),
            ("<b>سقف یوزر:</b>", "<b>User limit:</b>"),
            ("<b>شارژ کیف پول:</b>", "<b>Wallet charge:</b>"),
            ("<b>قبل:</b>", "<b>Before:</b>"),
            ("<b>قبلی:</b>", "<b>Old:</b>"),
            ("<b>قیمت هر گیگ:</b>", "<b>Price per GB:</b>"),
            ("<b>مبلغ مصرف جدید:</b>", "<b>New usage charge:</b>"),
            ("<b>مبلغ:</b>", "<b>Amount:</b>"),
            ("<b>مصرف فعلی:</b>", "<b>Current usage:</b>"),
            ("<b>منبع:</b>", "<b>Source:</b>"),
            ("<b>موجودی فعلی:</b>", "<b>Current balance:</b>"),
            ("<b>موجودی:</b>", "<b>Balance:</b>"),
            ("<b>نماینده:</b>", "<b>Reseller:</b>"),
            ("<b>نمایندگی\u200cها:</b>", "<b>Reseller accounts:</b>"),
            ("<b>نمایندگی\u200cهای متصل:</b>", "<b>Linked reseller accounts:</b>"),
            ("<b>نوع پلن:</b>", "<b>Plan type:</b>"),
            ("<b>وضعیت:</b>", "<b>Status:</b>"),
            ("<b>پلن:</b>", "<b>Plan:</b>"),
            ("<b>پنل:</b>", "<b>Panel:</b>"),
            ("<b>کاربر:</b>", "<b>User:</b>"),
            ("<b>کاربران مطلع\u200cشده:</b>", "<b>Users notified:</b>"),
            ("<b>کد تخفیف:</b>", "<b>Discount code:</b>"),
            ("<b>کد نمایندگی:</b>", "<b>Reseller code:</b>"),
            ("<b>کد:</b>", "<b>Code:</b>"),
            ("<b>یوزر ادمین:</b>", "<b>Admin username:</b>"),
            ("<b>یوزر اضافه:</b>", "<b>Extra users:</b>"),
            ("<b>یوزر حذف\u200cشده:</b>", "<b>Users deleted:</b>"),
            ("<b>یوزر قطع\u200cشده:</b>", "<b>Users cut off:</b>"),
            ("<b>یوزر:</b>", "<b>User:</b>"),
            # values
            ("ادمین موجود پنل (بدون ساخت ادمین جدید)", "existing panel admin (no new admin made)"),
            ("انجام نشد", "not done"),
            (
                "موجودی کیف پول برای ادامه پلن ساعتی کافی نیست.",
                "Wallet balance too low to keep the hourly plan running.",
            ),
            ("موجودی برای پرداخت مصرف جدید کافی نیست.", "Balance too low to pay for new usage."),
            ("مصرف به سقف دستی", "Usage reached the manual cap"),
            (") رسید.", ")."),
            ("نامحدود (زمانی)", "unlimited (time-based)"),
            ("به\u200cازای گیگ", "per GB"),
            ("به\u200cازای ترابایت", "per TB"),
            ("ساعتی (بر اساس زمان فعال بودن)", "hourly (by time active)"),
            ("مصرفی (بر اساس حجم مصرف)", "usage (by data used)"),
            ("ثابت", "fixed"),
            ("تومان در ساعت", "toman per hour"),
            ("تومان به ازای هر گیگابایت", "toman per GB"),
            ("بدون محدودیت", "no limit"),
            ("(ادمین)", "(admin)"),
            ("(کاربر)", "(user)"),
        ),
        key=lambda pair: -len(pair[0]),
    )
)


def reseller_log_text(persian: str) -> LogText:
    """The reseller log in Persian plus its English copy (see ``_RESELLER_LOG_EN``)."""
    english = persian
    for fa, en in _RESELLER_LOG_EN:
        english = english.replace(fa, en)
    return LogText(persian, en_value(english))


async def _account_context_lines(account: ResellerAccount) -> list[str]:
    panel = await PanelsManager().get_panel_by_code(code=account.panel_code)
    panel_name = panel.name if panel else "—"
    plan = await ResellerPlanManager().get_plan(account.plan_id) if account.plan_id else None

    lines = [
        f"👤 <b>کاربر:</b> <code>{account.telegram_id}</code>",
        f"🎫 <b>کد نمایندگی:</b> <code>{account.code}</code>",
        f"🏢 <b>یوزر ادمین:</b> <code>{account.username}</code>",
        f"📛 <b>پنل:</b> {panel_name} (<code>{account.panel_code}</code>)",
        f"📋 <b>نوع پلن:</b> {pricing_mode_label(account.pricing_mode)}",
        f"📊 <b>وضعیت:</b> <code>{account.status}</code>",
    ]
    if plan:
        lines.append(f"📦 <b>پلن:</b> #{plan.id}")
    if account.purchased_volume:
        lines.append(f"📦 <b>حجم خرید:</b> {account.purchased_volume:g}")
    if account.data_limit:
        lines.append(f"📥 <b>سقف ترافیک:</b> {format_size(account.data_limit)}")
    if account.max_users:
        lines.append(f"👥 <b>سقف یوزر:</b> {account.max_users}")
    if account.expiration_time:
        lines.append(f"⏰ <b>انقضا:</b> {timestamp_to_persian_expiry(account.expiration_time)}")
    return lines


async def send_reseller_log(
    title: str,
    *,
    account: ResellerAccount | None = None,
    actor_id: int | None = None,
    actor_role: str | None = None,
    extra_lines: list[str] | None = None,
    event: str | None = None,
    data: dict[str, Any] | None = None,
    telegram_id: int | None = None,
) -> None:
    """Post ``title`` to the reseller log channel and, when ``event`` is set, store it in history.

    ``data`` is the structured payload (amounts, reasons, ...) the web pages render;
    ``telegram_id`` scopes an account-less event (e.g. a low-balance warning) to its user.
    """
    if event:
        await ResellerEventCRUD().add_event(
            kind=event,
            title=title,
            account_code=account.code if account is not None else None,
            telegram_id=account.telegram_id if account is not None else telegram_id,
            actor_id=actor_id,
            actor_role=actor_role,
            data=data,
        )

    parts = [f"<b>{title}</b>", ""]
    if actor_id is not None:
        role = actor_role or "کاربر"
        parts.append(f"👮 <b>انجام‌دهنده:</b> <code>{actor_id}</code> ({role})")
        parts.append("")
    if account is not None:
        parts.extend(await _account_context_lines(account))
        parts.append("")
    if extra_lines:
        parts.extend(line for line in extra_lines if line)

    message = "\n".join(parts).strip()
    await send_log_message(LogType.RESELLER, message=reseller_log_text(message), parse_mode="html")
