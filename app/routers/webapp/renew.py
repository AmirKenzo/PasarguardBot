"""Manual renewal: options discovery and paid confirmation (locked per service)."""

from fastapi import APIRouter

from app.db.crud.discount_codes import DiscountCodeManager
from app.db.crud.panels import PanelsManager
from app.db.crud.plans import PlanManager
from app.db.crud.services import ServiceCRUD
from app.db.crud.user import UserCRUD
from app.logger import LogType, get_logger
from app.models.webapp import (
    RenewPlanItem,
    WebAppRenewConfirmRequest,
    WebAppRenewConfirmResponse,
    WebAppRenewOptionsRequest,
    WebAppRenewOptionsResponse,
)
from app.routers.webapp.auth import authenticate_user
from app.routers.webapp.errors import internal_error
from app.routers.webapp.services import ensure_service_action
from app.routers.webapp.state import renew_confirm_lock
from app.services.billing.renewal import PaidRenewalError, execute_paid_service_renewal, require_panel_userid
from app.services.log_language import lt
from app.services.panels.api_client import PasarguardAPI
from app.services.panels.settings import panel_renew_time_add_mode
from app.services.send_queue import enqueue
from app.utils.formatting.dates import Time_Date
from app.utils.formatting.traffic import format_size

logger = get_logger(__name__)
router = APIRouter()


@router.post("/webapp/renew/options", response_model=WebAppRenewOptionsResponse)
async def get_renew_options(request: WebAppRenewOptionsRequest) -> WebAppRenewOptionsResponse:
    """Get renewal options (durations and plans) for a service."""

    try:
        user_id = await authenticate_user(
            init_data=request.init_data,
            session_token=request.session_token,
        )
        service_crud = ServiceCRUD()
        found, service = await service_crud.get_service(request.code)
        if not found or not service or int(service.id) != user_id:
            return WebAppRenewOptionsResponse(ok=False, error="سرویس یافت نشد")
        if getattr(service, "is_test", False) is True:
            return WebAppRenewOptionsResponse(ok=False, error="سرویس‌های تست قابل تمدید نیستند")

        panel = await PanelsManager().get_panel_by_code(service.in_panel)
        if not panel:
            return WebAppRenewOptionsResponse(ok=False, error="پنل یافت نشد")
        await ensure_service_action(service, panel, user_id, "tamdid")

        panel_name = getattr(panel, "name", None) or "پنل"
        durations = await PlanManager().get_unique_durations(service.in_panel)

        plans = await PlanManager().get_all_plans(panel_code=service.in_panel)
        is_fair_usage = False
        if service.package_size:
            current_plan = await PlanManager().get_plan_by_volume_for_display(
                gb=float(service.package_size) / (1024**3), panel_code=service.in_panel
            )
            if current_plan and getattr(current_plan, "plan_type", None) in ("fair_usage", "fair"):
                is_fair_usage = True

        if is_fair_usage:
            filtered_plans = [p for p in plans if getattr(p, "plan_type", None) in ("fair_usage", "fair")]
        else:
            filtered_plans = [
                p for p in plans if getattr(p, "plan_type", None) != "fair_usage" or not hasattr(p, "plan_type")
            ]

        if not filtered_plans:
            return WebAppRenewOptionsResponse(ok=False, error="هیچ پلنی برای تمدید یافت نشد")

        sorted_plans = sorted(filtered_plans, key=lambda p: p.storage)
        plan_items = [
            RenewPlanItem(
                id=p.id,
                storage=float(p.storage),
                duration=int(p.duration),
                price=int(p.price),
                plan_type=getattr(p, "plan_type", None) or "volume",
                data_limit_reset_strategy=getattr(p, "data_limit_reset_strategy", None) or "no_reset",
                ip_limit=int(getattr(p, "ip_limit", 0) or 0),
            )
            for p in sorted_plans
        ]

        return WebAppRenewOptionsResponse(
            ok=True,
            service_code=str(request.code),
            panel_name=panel_name,
            is_fair_usage=is_fair_usage,
            renew_time_add_mode=panel_renew_time_add_mode(panel),
            durations=durations,
            plans=plan_items,
        )
    except ValueError as e:
        return WebAppRenewOptionsResponse(ok=False, error=str(e))
    except Exception:
        return WebAppRenewOptionsResponse(ok=False, error=internal_error("get_renew_options"))


@router.post("/webapp/renew/confirm", response_model=WebAppRenewConfirmResponse)
async def confirm_renew(request: WebAppRenewConfirmRequest) -> WebAppRenewConfirmResponse:
    """Confirm renewal: deduct balance, apply discount if provided, update service."""

    try:
        user_id = await authenticate_user(init_data=request.init_data, session_token=request.session_token)
        found, service = await ServiceCRUD().get_service(request.code)
    except ValueError as e:
        return WebAppRenewConfirmResponse(ok=False, error=str(e))
    except Exception:
        return WebAppRenewConfirmResponse(ok=False, error=internal_error("confirm_renew"))
    if not found or not service or int(service.id) != user_id:
        return WebAppRenewConfirmResponse(ok=False, error="سرویس یافت نشد")

    async with renew_confirm_lock(int(request.code)):
        return await _confirm_renew_locked(request)


async def _confirm_renew_locked(request: WebAppRenewConfirmRequest) -> WebAppRenewConfirmResponse:
    try:
        user_id = await authenticate_user(
            init_data=request.init_data,
            session_token=request.session_token,
        )
        service_crud = ServiceCRUD()
        found, serv_msg = await service_crud.get_service(request.code)
        if not found or not serv_msg or int(serv_msg.id) != user_id:
            return WebAppRenewConfirmResponse(ok=False, error="سرویس یافت نشد")
        if getattr(serv_msg, "is_test", False) is True:
            return WebAppRenewConfirmResponse(ok=False, error="سرویس‌های تست قابل تمدید نیستند")

        plan = await PlanManager().get_plan(request.plan_id)
        if not plan or int(plan.panel_code) != int(serv_msg.in_panel):
            return WebAppRenewConfirmResponse(ok=False, error="پلن یافت نشد")

        price = int(plan.price)
        discount_code = ""
        if request.discount_code and request.discount_code.strip():
            status, res = await DiscountCodeManager().validate_discount_code(
                code=request.discount_code.strip(), user_id=user_id
            )
            if not status:
                return WebAppRenewConfirmResponse(ok=False, error=str(res) if res else "کد تخفیف نامعتبر است")
            if status and res and hasattr(res, "discount_percentage"):
                pct = int(res.discount_percentage or 0)
                price = max(0, int(plan.price) - (int(plan.price) * pct // 100))
                discount_code = request.discount_code.strip()

        user = await UserCRUD().read_user(user_id)
        balance = int(user.amount or 0)
        if balance < price:
            return WebAppRenewConfirmResponse(
                ok=False,
                error="موجودی کیف پول کافی نیست. لطفاً ابتدا موجودی خود را افزایش دهید.",
            )

        panel = await PanelsManager().get_panel_by_code(serv_msg.in_panel)
        if not panel:
            return WebAppRenewConfirmResponse(ok=False, error="پنل یافت نشد")
        await ensure_service_action(serv_msg, panel, user_id, "tamdid")

        try:
            get_User = await PasarguardAPI(panel.base_url).get_user_by_id(
                user_id=require_panel_userid(serv_msg), token=panel.cookie
            )
        except Exception:
            return WebAppRenewConfirmResponse(ok=False, error="خطا در ارتباط با پنل")

        if discount_code and not await DiscountCodeManager().claim_discount_use(discount_code, user_id):
            return WebAppRenewConfirmResponse(ok=False, error="ظرفیت استفاده از این کد تخفیف تمام شده است.")

        try:
            new_hajm, new_balance, _new_expire = await execute_paid_service_renewal(
                serv_msg,
                panel,
                plan,
                price=price,
                panel_user=get_User,
            )
        except PaidRenewalError as exc:
            if discount_code:
                await DiscountCodeManager().release_discount_use(discount_code)
            return WebAppRenewConfirmResponse(ok=False, error=str(exc))
        except Exception:
            if discount_code:
                await DiscountCodeManager().release_discount_use(discount_code)
            logger.exception("renew panel/db failed for service=%s", request.code)
            return WebAppRenewConfirmResponse(
                ok=False,
                error="خطا در اعمال تمدید روی پنل. موجودی به کیف پول بازگردانده شد.",
            )

        await enqueue(
            message=lt(
                (
                    f"📢 **تمدید سرویس (وب‌اپ)**\n\n"
                    f"👤 شناسه کاربر: `{user_id}`\n"
                    f"📅 تاریخ تمدید (میلادی): `{Time_Date()['mf']}`\n"
                    f"📅 تاریخ تمدید (شمسی): `{Time_Date()['jf']}`\n"
                    f"🎫 کد سرویس: `{request.code}`\n"
                    f"**🔷 اسم کانفیگ:** `{serv_msg.username}`\n"
                    f"**📥 حجم جدید کانفیگ:** `{format_size(new_hajm, decimal_places=2)}`\n"
                    f"💸 مبلغ پرداخت شده: `{price:,}` تومان\n"
                    f"💵 موجودی جدید کاربر: `{new_balance:,}` تومان"
                ),
                (
                    f"📢 **Service renewed (web app)**\n\n"
                    f"👤 User ID: `{user_id}`\n"
                    f"📅 Renewal date: `{Time_Date()['mf']}`\n"
                    f"📅 Renewal date (Persian calendar): `{Time_Date()['jf']}`\n"
                    f"🎫 Service code: `{request.code}`\n"
                    f"**🔷 Config name:** `{serv_msg.username}`\n"
                    f"**📥 New config data total:** `{format_size(new_hajm, decimal_places=2)}`\n"
                    f"💸 Amount paid: `{price:,}` toman\n"
                    f"💵 User's new balance: `{new_balance:,}` toman"
                ),
            ),
            log_type=LogType.OTHER,
        )

        return WebAppRenewConfirmResponse(
            ok=True,
            new_balance=new_balance,
            new_volume_bytes=int(new_hajm),
            amount_paid=price,
            config_name=serv_msg.username,
        )
    except ValueError as e:
        return WebAppRenewConfirmResponse(ok=False, error=str(e))
    except Exception as e:
        logger.exception("renew confirm failed for service=%s: %s", request.code, e)
        return WebAppRenewConfirmResponse(ok=False, error="خطا در تمدید سرویس")
