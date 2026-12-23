import time
from datetime import datetime

import httpx
from telethon import errors

from app import Kenzo
from app.db.crud.panels import PanelsManager
from app.db.crud.services import ServiceCRUD
from app.db.crud.user import set_user_status
from app.logger import LogTag, LogType, get_logger
from app.services.billing.renewal import require_panel_userid
from app.services.log_language import LogText, join_log, lt
from app.services.panels.api_client import PasarguardAPI
from app.services.panels.settings import (
    panel_expired_auto_delete_enabled,
    panel_expired_grace_days,
    panel_webhook_notifications_enabled,
)
from app.telegram.shared.utils.logging import send_log_message
from app.utils.formatting.conversions import to_unix_timestamp
from app.utils.formatting.dates import timestamp_to_persian_expiry
from app.utils.formatting.traffic import format_size

logger = get_logger(__name__)

EXPIRATION_BATCH_SIZE = 500


async def _notify_user(user_id: int, message: str, *, parse_mode: str = "html") -> bool:
    """Deliver a user notification without blocking the job on FloodWait.

    No send_queue in this build: try a direct send. Returns True only when the
    message was accepted so callers can safely set notify flags.
    """
    try:
        await Kenzo.send_message(user_id, message, parse_mode=parse_mode)
        return True
    except errors.FloodWaitError as e:
        # Do not sleep the job; leave notify flag unset so the next run retries.
        logger.warning("expiration notify FloodWait user=%s seconds=%s", user_id, e.seconds)
        return False
    except errors.InputUserDeactivatedError:
        await set_user_status(user_id, "DeleteAccount")
        return False
    except errors.UserIsBlockedError:
        await set_user_status(user_id, "BlockedBot")
        return False
    except Exception as e:
        logger.error("expiration notify failed for %s: %s", user_id, e)
        return False


async def cleanup_expired_test_services():
    """Immediately delete expired test services (no 3-day grace). Runs for all panels."""
    all_panels = await PanelsManager().get_all_panels()
    if not all_panels:
        return 0
    panels_by_code = {p.code: p for p in all_panels}
    panel_codes = list(panels_by_code)
    service_crud = ServiceCRUD()
    current_time = int(datetime.now().timestamp())
    batch_size = 500
    total_deleted = 0
    while True:
        # Always first page: deleting shrinks the result set; advancing a cursor can skip failed deletes.
        batch = await service_crud.get_expired_test_services_batch(
            panel_codes,
            current_time,
            limit=batch_size,
        )
        if not batch:
            break
        codes_to_delete: list[int] = []
        deleted_services = []
        for service in batch:
            panel = panels_by_code.get(service.in_panel) if service.in_panel else None
            if service.in_panel and service.panel_userid and panel:
                try:
                    api = PasarguardAPI(panel.base_url)
                    await api.remove_user_by_id(user_id=require_panel_userid(service), token=panel.cookie)
                except Exception as e:
                    logger.error("Failed to remove test service %s from panel: %s", service.username, e)
            codes_to_delete.append(service.code)
            deleted_services.append((service, panel))

        deleted_count = await service_crud.bulk_delete_services(codes_to_delete)
        total_deleted += deleted_count
        for service, panel in deleted_services:
            await _notify_user(
                service.id,
                f"کانفیگ تست شما با نام **{service.username}** به دلیل اتمام زمان پاک شد.",
                parse_mode="markdown",
            )
            panel_name = panel.name if panel else "—"
            log_msg = lt(
                (
                    f"🧪 <b>کانفیگ تست پاک شد</b> (به دلیل اتمام زمان)\n\n"
                    f"◾️ کد سرویس: <code>{service.code}</code>\n"
                    f"◾️ اسم کانفیگ: <code>{service.username}</code>\n"
                    f"◾️ شناسه کاربر: <code>{service.id}</code>\n"
                    f"◾️ پنل: {panel_name}"
                ),
                (
                    f"🧪 <b>Trial config deleted</b> (time ran out)\n\n"
                    f"◾️ Service code: <code>{service.code}</code>\n"
                    f"◾️ Config name: <code>{service.username}</code>\n"
                    f"◾️ User ID: <code>{service.id}</code>\n"
                    f"◾️ Panel: {panel_name}"
                ),
            )
            await send_log_message(LogType.OTHER, message=log_msg, parse_mode="html")
        if len(batch) < batch_size:
            break
    if total_deleted:
        logger.info(f"{LogTag.JOB} cleanup_expired_test_services | deleted={total_deleted}")
    return total_deleted


async def cleanup_expired_paid_services(panel_codes: list[int], current_time: int) -> int:
    """
    Delete paid services whose per-panel grace period after expiry has ended, from panel and DB.
    Panels with auto-delete disabled are skipped. Runs regardless of webhook.
    """
    if not panel_codes:
        return 0
    all_panels = await PanelsManager().get_all_panels()
    wanted = set(panel_codes)
    panels_by_grace: dict[int, dict] = {}
    for panel in all_panels:
        if panel.code in wanted and panel_expired_auto_delete_enabled(panel):
            panels_by_grace.setdefault(panel_expired_grace_days(panel), {})[panel.code] = panel
    deletions = 0
    for grace_days, panels_by_code in panels_by_grace.items():
        deletions += await _cleanup_expired_paid_services_for_grace(panels_by_code, current_time, grace_days)
    if deletions:
        logger.info(f"{LogTag.JOB} cleanup_expired_paid_services | deleted={deletions}")
    return deletions


def _is_missing_on_panel(error: Exception) -> bool:
    return isinstance(error, httpx.HTTPStatusError) and error.response.status_code == 404


def _is_panel_unavailable(error: Exception) -> bool:
    if isinstance(error, httpx.HTTPStatusError):
        return error.response.status_code in (401, 403)
    return isinstance(error, httpx.TransportError)


async def _cleanup_expired_paid_services_for_grace(panels_by_code: dict, current_time: int, grace_days: int) -> int:
    """Delete paid services of panels sharing the same grace period."""
    panel_codes = list(panels_by_code)
    service_crud = ServiceCRUD()
    batch_size = 500
    deletions = 0
    last_expiration: int | None = None
    last_code: int | None = None
    unavailable_panels: set[int] = set()
    while True:
        # Kept services stay in the result, so page past them; the next run tries them again.
        batch = await service_crud.get_services_expired_grace_period_batch(
            panel_codes,
            current_time,
            limit=batch_size,
            after_expiration_time=last_expiration,
            after_code=last_code,
            grace_seconds=grace_days * 86400,
        )
        if not batch:
            break
        last_expiration, last_code = batch[-1].expiration_time, batch[-1].code
        codes_to_delete: list[int] = []
        notify_items: list[tuple] = []
        for service in batch:
            user_info = None
            panel_info = panels_by_code.get(service.in_panel) if service.in_panel else None
            if service.in_panel and service.panel_userid and panel_info:
                if panel_info.code in unavailable_panels:
                    continue
                api = PasarguardAPI(panel_info.base_url)
                panel_userid = require_panel_userid(service)
                try:
                    user_info = await api.get_user_by_id(user_id=panel_userid, token=panel_info.cookie)
                    expire = to_unix_timestamp(user_info.expire) or None
                    if expire is None or expire > current_time:
                        # Renewed on the panel or without a time limit there: sync the DB instead of deleting.
                        await service_crud.update_service(
                            code=service.code,
                            expiration_time=expire,
                            warning=0,
                            warning_time=0,
                            expire_notified=False,
                        )
                        continue
                    await api.remove_user_by_id(user_id=panel_userid, token=panel_info.cookie)
                except Exception as e:
                    if not _is_missing_on_panel(e):
                        # Without an answer from the panel the service may be a renewed one: keep it.
                        logger.warning("Expired service %s kept, its panel did not answer: %s", service.code, e)
                        if _is_panel_unavailable(e):
                            unavailable_panels.add(panel_info.code)
                        continue
            codes_to_delete.append(service.code)
            notify_items.append((service, panel_info, user_info))

        deleted_count = await service_crud.bulk_delete_services(codes_to_delete)
        deletions += deleted_count
        for service, panel_info, user_info in notify_items:
            await _notify_user(
                service.id,
                (
                    f"<b>#حذف_سرویس</b>\n\n"
                    f"<b>🚫 سرویس شما حذف شد</b>\n\n"
                    f"📋 <b>کد سرویس:</b> <code>{service.code}</code>\n"
                    f"👤 <b>نام کانفیگ:</b> <code>{service.username}</code>\n\n"
                    f"⚠️ <b>توضیحات:</b>\n"
                    f"سرویس شما به دلیل انقضای زمان و عدم تمدید پس از {grace_days} روز از ربات حذف شد.\n\n"
                    f"💡 برای خرید سرویس جدید، از منوی اصلی ربات استفاده کنید.\n\n"
                    f"<b>#service_deleted_{service.code}</b>"
                ),
                parse_mode="html",
            )
            log_parts: list[LogText | str] = [
                lt(
                    f"✅ یک کانفیگ به دلیل انقضا پس از {grace_days} روز حذف شد.\n\n",
                    f"✅ A config was deleted {grace_days} days after it expired.\n\n",
                ),
                lt(f"◾️ کد سرویس: <code>{service.code}</code>\n", f"◾️ Service code: <code>{service.code}</code>\n"),
                lt(f"◾️ شناسه کاربر: <code>{service.id}</code>\n", f"◾️ User ID: <code>{service.id}</code>\n"),
                lt(
                    f"◾️ اسم کانفیگ: <code>{service.username}</code>\n",
                    f"◾️ Config name: <code>{service.username}</code>\n",
                ),
            ]
            if panel_info:
                log_parts.append(lt(f"◾️ پنل: {panel_info.name}\n", f"◾️ Panel: {panel_info.name}\n"))
            if service.expiration_time:
                expired_at = timestamp_to_persian_expiry(service.expiration_time)
                log_parts.append(lt(f"◾️ زمان انقضا: {expired_at}\n", f"◾️ Expired: {expired_at}\n"))
            if service.createtime:
                created_at = timestamp_to_persian_expiry(service.createtime)
                log_parts.append(lt(f"◾️ زمان ایجاد: {created_at}\n", f"◾️ Created: {created_at}\n"))
            deleted_at = timestamp_to_persian_expiry(current_time)
            log_parts.append(lt(f"◾️ زمان حذف: {deleted_at}\n", f"◾️ Deleted: {deleted_at}\n"))
            if user_info:
                used_traffic = getattr(user_info, "used_traffic", 0) or 0
                used_text = format_size(used_traffic, decimal_places=2)
                log_parts.append(lt(f"◾️ حجم مصرفی: {used_text}\n", f"◾️ Data used: {used_text}\n"))
                if hasattr(user_info, "data_limit") and user_info.data_limit:
                    data_limit = user_info.data_limit
                    limit_text = format_size(data_limit, decimal_places=2)
                    log_parts.append(lt(f"◾️ حجم کل: {limit_text}\n", f"◾️ Data limit: {limit_text}\n"))
                    remaining = data_limit - used_traffic
                    if remaining > 0:
                        remaining_text = format_size(remaining, decimal_places=2)
                        log_parts.append(
                            lt(f"◾️ حجم باقی‌مانده: {remaining_text}\n", f"◾️ Data left: {remaining_text}\n")
                        )
                    else:
                        log_parts.append(lt("◾️ حجم باقی‌مانده: 0 (تمام شده)\n", "◾️ Data left: 0 (used up)\n"))
                if hasattr(user_info, "expire") and user_info.expire:
                    panel_expiry = timestamp_to_persian_expiry(user_info.expire)
                    log_parts.append(
                        lt(f"◾️ تاریخ انقضای مرزبان: {panel_expiry}\n", f"◾️ Expiry in the panel: {panel_expiry}\n")
                    )
                if hasattr(user_info, "status") and user_info.status:
                    active = user_info.status == "active"
                    log_parts.append(
                        lt(
                            f"◾️ وضعیت مرزبان: {'فعال' if active else 'غیرفعال'}\n",
                            f"◾️ Status in the panel: {'active' if active else 'inactive'}\n",
                        )
                    )
            elif service.package_size:
                package_text = format_size(service.package_size, decimal_places=2)
                log_parts.append(lt(f"◾️ حجم پکیج: {package_text}\n", f"◾️ Package size: {package_text}\n"))
                log_parts.append(lt("⚠️ اطلاعات مرزبان در دسترس نبود\n", "⚠️ Panel details were not available\n"))
            await send_log_message(LogType.OTHER, message=join_log(log_parts), parse_mode="html")
        if len(batch) < batch_size:
            break
    return deletions


_FLAG_FLUSH_EVERY = 25


async def _flush_expiration_flags(
    service_crud: ServiceCRUD,
    expire_notified_codes: list[int],
    warned_codes: list[int],
    current_time: int,
) -> None:
    """Persist the pending notify flags (one transaction per field set) and clear them."""
    if expire_notified_codes:
        await service_crud.update_services_bulk(expire_notified_codes, expire_notified=True)
        expire_notified_codes.clear()
    if warned_codes:
        await service_crud.update_services_bulk(warned_codes, warning=1, warning_time=current_time)
        warned_codes.clear()


async def _process_expiration_batch(
    batch: list,
    *,
    current_time: int,
    expiring_time: int,
    panels_without_webhook_by_code: dict,
    service_crud: ServiceCRUD,
    expire_notified_codes: list[int],
    warned_codes: list[int],
) -> tuple[int, int]:
    """Send expiry/grace notices for one batch and record codes whose notice was delivered.

    Returns how many expiry and grace notices were delivered.
    """
    sent_expiry = sent_warning = 0
    for service in batch:
        if len(expire_notified_codes) + len(warned_codes) >= _FLAG_FLUSH_EVERY:
            await _flush_expiration_flags(service_crud, expire_notified_codes, warned_codes, current_time)
        is_test = getattr(service, "is_test", False) is True
        if service.warning_time is None:
            service.warning_time = 0
        if service.warning is None:
            service.warning = 0
        if (
            service.expiration_time
            and current_time < service.expiration_time <= expiring_time
            and not service.expire_notified
        ):
            time_diff_seconds = service.expiration_time - current_time
            days = time_diff_seconds // 86400
            hours = (time_diff_seconds % 86400) // 3600
            minutes = (time_diff_seconds % 3600) // 60

            time_parts = []
            if days > 0:
                time_parts.append(f"{days} روز")
            if hours > 0:
                time_parts.append(f"{hours} ساعت")
            if minutes > 0 or len(time_parts) == 0:
                time_parts.append(f"{minutes} دقیقه")
            time_text = " و ".join(time_parts)

            message = (
                f"<b>#اطلاع_رسانی</b>\n\n"
                f"<b>#⃣ کد سرویس(در ربات): {service.code}</b>\n"
                f"<b>🔷 اسم کانفیگ: {service.username}</b>\n"
                f"<b>⌛️ سرویس شما تا {time_text} دیگر منقضی می‌شود.</b>\n"
                f"<b>👈🏻 شما می‌توانید سرویس خود را در بخش (سرویس های من) تمدید کنید.</b>\n\n"
                f"<b>#notification_{service.code}</b>"
            )
            if await _notify_user(service.id, message, parse_mode="html"):
                expire_notified_codes.append(service.code)
                sent_expiry += 1
                await send_log_message(
                    LogType.OTHER,
                    message=lt(
                        message,
                        f"<b>#notification</b>\n\n"
                        f"⌛️ Expiry notice sent to user <code>{service.id}</code>: service "
                        f"<code>{service.code}</code> (<code>{service.username}</code>) expires in "
                        f"{days} d {hours} h {minutes} min.\n\n"
                        f"<b>#notification_{service.code}</b>",
                    ),
                    parse_mode="html",
                )

        # Paid-only: grace-period warning after expiry (tests are deleted immediately).
        if not is_test and service.expiration_time and service.expiration_time <= current_time and service.warning == 0:
            service_panel = panels_without_webhook_by_code.get(service.in_panel)
            delete_note = ""
            if service_panel is None or panel_expired_auto_delete_enabled(service_panel):
                days_remaining = panel_expired_grace_days(service_panel)
                delete_note = f"<b>⚠️ نکته: اگر در {days_remaining} روز آینده تمدید نکنید، سرویس شما حذف خواهد شد.</b>\n"
            warn_text = (
                f"<b>#اطلاع_رسانی</b>\n\n"
                f"<b>#⃣ کد سرویس(در ربات): {service.code}</b>\n"
                f"<b>🔷 اسم کانفیگ: {service.username}</b>\n"
                f"<b>📅 سرویس شما به دلیل انقضا غیرفعال شده است.</b>\n"
                f"<b>👈🏻 شما می‌توانید سرویس خود را در بخش (سرویس های من) تمدید کنید.</b>\n"
                f"{delete_note}\n"
                f"<b>#notification_{service.code}</b>"
            )
            if await _notify_user(service.id, warn_text, parse_mode="html"):
                warned_codes.append(service.code)
                sent_warning += 1
                await send_log_message(
                    LogType.OTHER,
                    message=lt(
                        warn_text,
                        f"<b>#notification</b>\n\n"
                        f"📅 Expired notice sent to user <code>{service.id}</code>: service "
                        f"<code>{service.code}</code> (<code>{service.username}</code>) is disabled because it expired."
                        + (f" It will be deleted if not renewed within {days_remaining} days." if delete_note else "")
                        + f"\n\n<b>#notification_{service.code}</b>",
                    ),
                    parse_mode="html",
                )
    return sent_expiry, sent_warning


async def handle_service_expiration():
    start_time = time.time()
    logger.debug("%s handle_service_expiration started", LogTag.JOB)

    service_crud = ServiceCRUD()
    current_time = int(datetime.now().timestamp())
    expiring_time = current_time + 24 * 60 * 60

    all_panels = await PanelsManager().get_all_panels()
    panels_without_webhook = [p for p in all_panels if not panel_webhook_notifications_enabled(p)]
    all_panel_codes = [p.code for p in all_panels]

    # Always run cleanup: test services + paid services past their panel grace period (regardless of webhook)
    await cleanup_expired_test_services()
    cleanup_deletions = await cleanup_expired_paid_services(all_panel_codes, current_time)

    if not panels_without_webhook:
        elapsed = time.time() - start_time
        logger.debug(
            f"{LogTag.JOB} handle_service_expiration: All panels have webhooks enabled, skipping notifications. "
            f"Cleanup deleted {cleanup_deletions} paid services. Elapsed: {elapsed:.2f}s"
        )
        return

    panel_codes_without_webhook = [p.code for p in panels_without_webhook]
    panels_without_webhook_by_code = {p.code: p for p in panels_without_webhook}
    logger.debug(f"{LogTag.JOB} handle_service_expiration: {len(panels_without_webhook)} panels without webhooks")

    expiry_notifications = 0
    warning_notifications = 0
    services_checked = 0

    batch_size = EXPIRATION_BATCH_SIZE
    after_expiration_time = None
    after_code = None
    total_processed = 0

    while True:
        batch = await service_crud.get_services_for_expiration_check_batch(
            panel_codes_without_webhook,
            current_time,
            expiring_time,
            limit=batch_size,
            after_expiration_time=after_expiration_time,
            after_code=after_code,
        )

        if not batch:
            break

        logger.debug(
            f"{LogTag.JOB} handle_service_expiration: Processing batch size={len(batch)} "
            f"after=({after_expiration_time},{after_code})"
        )
        total_processed += len(batch)

        expire_notified_codes: list[int] = []
        warned_codes: list[int] = []
        sent_expiry = sent_warning = 0
        try:
            sent_expiry, sent_warning = await _process_expiration_batch(
                batch,
                current_time=current_time,
                expiring_time=expiring_time,
                panels_without_webhook_by_code=panels_without_webhook_by_code,
                service_crud=service_crud,
                expire_notified_codes=expire_notified_codes,
                warned_codes=warned_codes,
            )
        finally:
            await _flush_expiration_flags(service_crud, expire_notified_codes, warned_codes, current_time)
        services_checked += len(batch)
        expiry_notifications += sent_expiry
        warning_notifications += sent_warning

        last = batch[-1]
        after_expiration_time = last.expiration_time
        after_code = last.code
        if len(batch) < batch_size:
            break

    elapsed = time.time() - start_time
    total_deletions = cleanup_deletions
    logger.info(
        f"{LogTag.JOB} handle_service_expiration | duration={elapsed:.2f}s, "
        f"total={total_processed}, checked={services_checked}, "
        f"expiry_notify={expiry_notifications}, warn_notify={warning_notifications}, deleted={total_deletions}"
    )
