"""Reseller renewal: one more period of the plan that was bought (fixed and unlimited plans).

Adds the plan's days from the current expiry (remaining days carry over) and the plan's volume on
top of the current limit (unused volume carries over). User slots, bought or not, stay as they are.
"""

from __future__ import annotations

from pasarguard import AdminModify

from app.db.crud.discount_codes import DiscountCodeManager
from app.db.crud.panels import PanelsManager
from app.db.crud.reseller_accounts import ResellerAccountCRUD
from app.db.crud.reseller_plans import ResellerPlanManager
from app.db.crud.user import UserCRUD, debit_Money_if_sufficient, update_Money
from app.db.crud.wallet_ledger import Reason
from app.logger import get_logger
from app.services.billing.reseller_pricing import calculate_purchase_price
from app.services.panels.admins import (
    activate_reseller_admin,
    compute_reseller_data_limit,
    get_reseller_admin,
    modify_reseller_admin,
)
from app.services.reseller.logging import EVENT_RENEW, send_reseller_log
from app.services.reseller.plan_rules import is_renewable
from app.utils.formatting.dates import Time_Date
from app.utils.formatting.traffic import format_size

log = get_logger(__name__)


async def renew_reseller_account(
    account_code: int,
    plan_id: int,
    telegram_id: int,
    *,
    amount: int | None = None,
    discount_code: str | None = None,
    actor_id: int | None = None,
    actor_role: str | None = None,
) -> tuple[bool, str]:
    ok, account_or_msg = await ResellerAccountCRUD().get_account(account_code)
    if not ok:
        return False, str(account_or_msg)
    account = account_or_msg
    if account.telegram_id != telegram_id:
        return False, "این نمایندگی متعلق به شما نیست."

    if not is_renewable(account.pricing_mode):
        return False, "تمدید فقط برای پلن‌های ثابت و نامحدود امکان‌پذیر است."
    if account.status == "admin_paused" and actor_role is None:
        return False, "این نمایندگی توسط ادمین غیرفعال شده است."
    if not account.plan_id or int(plan_id) != int(account.plan_id):
        return False, "تمدید فقط با همان پلن خریداری‌شده امکان‌پذیر است."

    # A disabled plan is off sale for new buyers only; existing resellers still renew it.
    plan = await ResellerPlanManager().get_plan(plan_id)
    if not plan:
        return False, "پلن این نمایندگی پیدا نشد."
    if plan.pricing_mode != account.pricing_mode or int(plan.panel_code) != int(account.panel_code):
        return False, "پلن این نمایندگی با نوع یا پنل آن هم‌خوانی ندارد؛ با پشتیبانی تماس بگیرید."

    base_price = calculate_purchase_price(plan)
    if base_price <= 0:
        return False, "قیمت پلن نامعتبر است."
    charge = base_price
    if discount_code:
        status, validation = await DiscountCodeManager().validate_discount_code(code=discount_code, user_id=telegram_id)
        if not status:
            return False, str(validation)
        percent = float(getattr(validation, "discount_percentage", 0) or 0)
        charge = max(0, int(base_price - base_price * percent / 100))

    user = await UserCRUD().read_user(user_id=telegram_id)
    if user is None:
        return False, "کاربر یافت نشد."
    if user.amount < charge:
        return False, f"موجودی کافی نیست. نیاز: {charge:,} تومان"

    panel = await PanelsManager().get_panel_by_code(code=account.panel_code)
    if not panel:
        return False, "پنل یافت نشد."

    current = await get_reseller_admin(panel, account.panel_admin_id)
    if not current:
        return False, "ادمین در پنل یافت نشد."

    added_bytes = compute_reseller_data_limit(plan, account.purchased_volume)
    current_limit = int(getattr(current, "data_limit", 0) or 0)
    used_traffic = int(getattr(current, "used_traffic", 0) or 0)
    modify_kwargs: dict = {}
    if added_bytes > 0:
        modify_kwargs["data_limit"] = (current_limit if current_limit > 0 else used_traffic) + added_bytes

    if plan.duration and plan.duration > 0:
        base = int(account.expiration_time or Time_Date()["stamp"])
        account_expire = max(base, Time_Date()["stamp"]) + (int(plan.duration) * 86400)
    else:
        account_expire = account.expiration_time

    if discount_code and not await DiscountCodeManager().claim_discount_use(discount_code, telegram_id):
        return False, "ظرفیت استفاده از این کد تخفیف تمام شده است."

    # Debit first (atomic), then mutate panel/DB; refund on failure.
    new_balance = await debit_Money_if_sufficient(
        user_id=telegram_id,
        amount=charge,
        reason=Reason.RESELLER_RENEW,
        ref_type="reseller_account",
        ref_id=getattr(account, "id", None),
    )
    if new_balance is None:
        if discount_code:
            await DiscountCodeManager().release_discount_use(discount_code)
        return False, f"موجودی کافی نیست. نیاز: {charge:,} تومان"

    try:
        if modify_kwargs:
            await modify_reseller_admin(panel, account.panel_admin_id, AdminModify(**modify_kwargs))

        keep_locked = account.status == "admin_paused"
        if not keep_locked:
            try:
                await activate_reseller_admin(panel, account.panel_admin_id)
            except Exception as exc:
                log.warning("renew activate admin failed code=%s: %s", account.code, exc)

        new_account_limit = modify_kwargs.get("data_limit", account.data_limit)
        await ResellerAccountCRUD().update_account(
            account.code,
            plan_id=plan.id,
            expiration_time=account_expire,
            data_limit=new_account_limit,
            status="admin_paused" if keep_locked else "active",
        )
    except Exception as exc:
        refund_balance = await update_Money(
            user_id=telegram_id,
            Money=charge,
            reason=Reason.REFUND,
            ref_type="reseller_account",
            ref_id=getattr(account, "id", None),
        )
        if discount_code:
            await DiscountCodeManager().release_discount_use(discount_code)
        log.warning(
            "Reseller renewal rolled back balance account=%s user=%s refund_balance=%s error=%s",
            account.code,
            telegram_id,
            refund_balance,
            exc,
        )
        return False, "تمدید ناموفق بود و مبلغ به کیف پول برگشت."

    ok, refreshed = await ResellerAccountCRUD().get_account(account.code)
    renewed_account = refreshed if ok else account
    extra = [f"💸 <b>مبلغ:</b> <code>{charge:,}</code> تومان"]
    if added_bytes > 0:
        extra.append(f"📦 <b>حجم اضافه‌شده:</b> {format_size(added_bytes)}")
    if plan.duration:
        extra.append(f"⏰ <b>روز اضافه‌شده:</b> <code>{plan.duration}</code>")
    if discount_code:
        extra.append(f"🎟 <b>کد تخفیف:</b> <code>{discount_code}</code>")
    await send_reseller_log(
        "💎 تمدید نمایندگی",
        account=renewed_account,
        actor_id=actor_id or telegram_id,
        actor_role=actor_role,
        extra_lines=extra,
        event=EVENT_RENEW,
        data={
            "amount": charge,
            "added_bytes": added_bytes,
            "added_days": int(plan.duration or 0),
            "discount_code": discount_code,
        },
    )
    success = f"نمایندگی با موفقیت تمدید شد. مبلغ {charge:,} تومان کسر شد."
    if added_bytes > 0:
        success += f"\n📊 حجم اضافه‌شده: {format_size(added_bytes)}"
    if plan.duration:
        success += f"\n⏰ {plan.duration} روز به مدت اعتبار اضافه شد."
    return True, success
