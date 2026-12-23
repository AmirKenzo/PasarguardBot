"""Balance top-up methods and deposit flows: manual card, crypto and Telegram Stars."""

import asyncio
import random
import time as time_module
from io import BytesIO

from fastapi import APIRouter, File, Form, UploadFile

from app import Kenzo
from app.db.crud.auto_card import CRUDAutoCard
from app.db.crud.cards import ManualCardManager
from app.db.crud.cryptopayments import (
    add_order_with_unique_amount,
    allocate_order_id,
    count_pending_orders,
)
from app.db.crud.log_channels import LogChannelManager
from app.db.crud.manual_auto_approve_rules import WEBAPP_RECEIPT_TAG, ManualAutoApproveRuleCRUD
from app.db.crud.receipt_hash import ReceiptHashCRUD, compute_receipt_phash
from app.db.crud.settings import SettingsManager
from app.db.crud.transactions import TransactionCRUD
from app.db.crud.user import UserCRUD
from app.db.crud.wallets import WalletCRUD
from app.logger import LogType, get_logger
from app.models.webapp import (
    BalanceAutoCardStatusRequest,
    BalanceAutoCardStatusResponse,
    BalanceDepositAutoRequest,
    BalanceDepositAutoResponse,
    BalanceDepositCryptoRequest,
    BalanceDepositCryptoResponse,
    BalanceDepositManualReceiptResponse,
    BalanceDepositManualRequest,
    BalanceDepositManualResponse,
    BalanceDepositStarsRequest,
    BalanceDepositStarsResponse,
    BalanceMethodsRequest,
    BalanceMethodsResponse,
    BalancePhoneRequestRequest,
    BalancePhoneRequestResponse,
    IrGatewayMethod,
)
from app.routers.webapp.auth import authenticate_user
from app.routers.webapp.errors import internal_error
from app.services.log_language import CAPTION_LIMIT, LogText, join_log, lt, render_log_text
from app.services.payments.ir_gateways import config as ir_gateway_config
from app.services.payments.tonpays_config import (
    deposit_limits as tonpays_limits,
    gateway_mode as tonpays_mode,
    is_ready as tonpays_ready,
)
from app.services.pricing.crypto_amounts import crypto_amount_picker, crypto_wallet_type
from app.services.send_queue import enqueue
from app.telegram.admin.settings_payment.texts import is_auto_card_visible, is_manual_card_visible
from app.telegram.state import set_step
from app.telegram.user.balance import states
from app.telegram.user.balance.keyboards import transaction_review_buttons
from app.telegram.user.balance.texts import DUPLICATE_CHECK_UNAVAILABLE_LOG_LINE, DUPLICATE_RECEIPT_LOG_HEADER
from app.telegram.user.payment import STAR_USD_PRICE, create_star_invoice_link
from app.utils.formatting.dates import Time_Date

logger = get_logger(__name__)
router = APIRouter()

# Matches AutoCardExpiryProcessor's TTL (app/jobs/payments/auto_card.py). Not imported from
# there directly — that pulls in the whole app.jobs.payments package at router-import time,
# which triggers an unrelated circular import in the telegram callback-guards chain.
AUTO_CARD_TTL_SECONDS = 1800


def _to_auto_card_rial(amount: int) -> int:
    """Convert toman to exact rial invoice amount with randomized last three digits."""
    rial_amount = amount * 10
    rial_str = str(rial_amount)
    if len(rial_str) <= 3:
        modified_digits = [str(random.randint(0, 9)) for _ in range(len(rial_str))]
    else:
        modified_digits = list(rial_str[:-3]) + [str(random.randint(0, 9)) for _ in range(3)]
    return int("".join(modified_digits))


def _phone_verify_required(settings, user) -> bool:
    """Same gate as the bot: card-to-card needs a verified phone first."""
    return bool(getattr(settings, "pay_phone_verify", True)) and not (getattr(user, "number", None) if user else None)


# Same coins and order as the bot's crypto menu (create_inline_crypto_payment_buttons).
CRYPTO_CURRENCIES = ("trx", "usdt", "usdt-ton", "usdt-bep20", "ton", "pol")


async def _enabled_crypto_currencies(settings) -> list[str]:
    """Coins the user can pay with: like the bot's menu, only those with a registered wallet."""
    if not settings.arz_mode:
        return []
    wallets = WalletCRUD()
    return [
        currency for currency in CRYPTO_CURRENCIES if await wallets.get_wallet_by_type(crypto_wallet_type(currency))
    ]


@router.post("/webapp/balance/methods", response_model=BalanceMethodsResponse)
async def get_balance_methods(request: BalanceMethodsRequest) -> BalanceMethodsResponse:
    """Get balance top-up methods (same as bot: manual card, crypto)."""
    try:
        user_id = await authenticate_user(
            init_data=request.init_data,
            session_token=request.session_token,
        )
        settings = await SettingsManager().get_settings()
        if not settings:
            return BalanceMethodsResponse(ok=False, error="تنظیمات یافت نشد")
        user = await UserCRUD().read_user(user_id)
        phone_verify_required = _phone_verify_required(settings, user)
        manual_card_visible = is_manual_card_visible(settings, user)
        auto_card_visible = is_auto_card_visible(settings, user)
        card_number = None
        card_name = None
        if manual_card_visible and not phone_verify_required:
            cards = await ManualCardManager().get_all_cards()
            if settings.manual_card_random_mode and cards:
                card = random.choice(cards)
                card_number = getattr(card, "number", None)
                card_name = getattr(card, "name", None)
            else:
                active = next((c for c in cards if getattr(c, "active", False)), None)
                if active:
                    card_number = getattr(active, "number", None)
                    card_name = getattr(active, "name", None)
        return BalanceMethodsResponse(
            ok=True,
            pay_mode=manual_card_visible,
            arz_mode=bool(settings.arz_mode),
            cart_sta=bool(getattr(settings, "cart_sta", False)),
            auto_cart=auto_card_visible,
            manual_deposit_min=int(settings.manual_deposit_min or 0),
            manual_deposit_max=int(settings.manual_deposit_max or 0),
            auto_deposit_min=int(getattr(settings, "auto_deposit_min", 0) or 0),
            auto_deposit_max=int(getattr(settings, "auto_deposit_max", 0) or 0),
            crypto_deposit_min=int(settings.crypto_deposit_min or 0),
            crypto_deposit_max=int(settings.crypto_deposit_max or 0),
            crypto_currencies=await _enabled_crypto_currencies(settings),
            card_number=card_number,
            card_name=card_name,
            auto_card_number=getattr(settings, "cart_num", None) if auto_card_visible else None,
            auto_card_name=getattr(settings, "cart_name", None) if auto_card_visible else None,
            manual_bonus_percent=int(getattr(settings, "manual_bonus_percent", 0) or 0),
            crypto_bonus_percent=int(getattr(settings, "crypto_bonus_percent", 0) or 0),
            auto_bonus_percent=int(getattr(settings, "auto_bonus_percent", 0) or 0)
            if getattr(settings, "auto_bonus_enabled", False)
            else 0,
            stars_bonus_percent=int(getattr(settings, "stars_bonus_percent", 0) or 0),
            arz_usd=int(getattr(settings, "arz_usd", 0) or 0),
            arz_trx=int(getattr(settings, "arz_trx", 0) or 0),
            arz_ton=int(getattr(settings, "arz_ton", 0) or 0),
            arz_pol=int(getattr(settings, "arz_pol", 0) or 0),
            phone_verify_required=phone_verify_required,
            tonpays_enabled=tonpays_ready(settings),
            tonpays_mode=tonpays_mode(settings),
            tonpays_deposit_min=tonpays_limits(settings)[0],
            tonpays_deposit_max=tonpays_limits(settings)[1],
            tonpays_bonus_percent=int(getattr(settings, "tonpays_bonus_percent", 0) or 0)
            if getattr(settings, "tonpays_bonus_enabled", False)
            else 0,
            ir_gateways=[
                IrGatewayMethod(
                    key=provider.key,
                    title=provider.title,
                    sandbox=ir_gateway_config.is_sandbox(settings, provider.key),
                    deposit_min=ir_gateway_config.deposit_limits(settings, provider.key)[0],
                    deposit_max=ir_gateway_config.deposit_limits(settings, provider.key)[1],
                    bonus_percent=ir_gateway_config.bonus_percent(settings, provider.key),
                )
                for provider in ir_gateway_config.available_gateways(settings, user_id)
            ],
        )
    except ValueError as e:
        return BalanceMethodsResponse(ok=False, error=str(e))
    except Exception:
        return BalanceMethodsResponse(ok=False, error=internal_error("get_balance_methods"))


@router.post("/webapp/balance/phone/request", response_model=BalancePhoneRequestResponse)
async def request_phone_verification(request: BalancePhoneRequestRequest) -> BalancePhoneRequestResponse:
    """Arm the bot's existing contact-share step.

    The next contact this user shares with the bot (via Telegram's native
    `requestContact` WebApp prompt) gets verified and saved, same as the
    in-bot "share phone number" button.
    """
    try:
        user_id = await authenticate_user(
            init_data=request.init_data,
            session_token=request.session_token,
        )
        await set_step(user_id=user_id, step=states.STEP_CONF_NUMBER)
        return BalancePhoneRequestResponse(ok=True)
    except ValueError as e:
        return BalancePhoneRequestResponse(ok=False, error=str(e))
    except Exception:
        return BalancePhoneRequestResponse(ok=False, error=internal_error("request_phone_verification"))


@router.post("/webapp/balance/deposit/manual", response_model=BalanceDepositManualResponse)
async def deposit_manual(request: BalanceDepositManualRequest) -> BalanceDepositManualResponse:
    """Create pending manual card deposit (user pays then admin confirms or auto-confirm)."""
    try:
        user_id = await authenticate_user(
            init_data=request.init_data,
            session_token=request.session_token,
        )
        settings = await SettingsManager().get_settings()
        user = await UserCRUD().read_user(user_id)
        if not is_manual_card_visible(settings, user):
            return BalanceDepositManualResponse(ok=False, error="پرداخت کارت به کارت غیرفعال است")
        if _phone_verify_required(settings, user):
            return BalanceDepositManualResponse(ok=False, error="ابتدا باید شماره تلفن خود را تایید کنید.")
        amount = request.amount
        min_a = int(settings.manual_deposit_min or 0)
        max_a = int(settings.manual_deposit_max or 0)
        if amount < min_a or amount > max_a:
            return BalanceDepositManualResponse(
                ok=False,
                error=f"مبلغ باید بین {min_a:,} تا {max_a:,} تومان باشد",
            )
        cards = await ManualCardManager().get_all_cards()
        if settings.manual_card_random_mode and cards:
            active = random.choice(cards)
        else:
            active = next((c for c in cards if getattr(c, "active", False)), None)
            if not active and cards:
                active = cards[0]
        card_number = getattr(active, "number", None) if active else None
        card_name = getattr(active, "name", None) if active else None
        return BalanceDepositManualResponse(
            ok=True,
            card_number=card_number,
            card_name=card_name,
        )
    except ValueError as e:
        return BalanceDepositManualResponse(ok=False, error=str(e))
    except Exception:
        return BalanceDepositManualResponse(ok=False, error=internal_error("deposit_manual"))


@router.post("/webapp/balance/deposit/auto-card", response_model=BalanceDepositAutoResponse)
async def deposit_auto_card(request: BalanceDepositAutoRequest) -> BalanceDepositAutoResponse:
    """Create an SMS-matched auto card-to-card invoice."""
    try:
        user_id = await authenticate_user(
            init_data=request.init_data,
            session_token=request.session_token,
        )
        settings = await SettingsManager().get_settings()
        user = await UserCRUD().read_user(user_id)
        if not is_auto_card_visible(settings, user):
            return BalanceDepositAutoResponse(ok=False, error="کارت به کارت خودکار برای شما فعال نیست")

        amount = request.amount
        min_a = int(getattr(settings, "auto_deposit_min", 0) or 0)
        max_a = int(getattr(settings, "auto_deposit_max", 0) or 0)
        if amount < min_a or amount > max_a:
            return BalanceDepositAutoResponse(
                ok=False,
                error=f"مبلغ باید بین {min_a:,} تا {max_a:,} تومان باشد",
            )

        crud = CRUDAutoCard()
        order_id = random.randint(55555, 999999)
        for _ in range(10):
            if not await crud.read(order_id):
                break
            order_id = random.randint(55555, 999999)
        amount_rial = _to_auto_card_rial(amount)
        for _ in range(10):
            if not await crud.exists_by_amount(amount_rial):
                break
            amount_rial = _to_auto_card_rial(amount)

        created_at = int(time_module.time())
        invoice = await crud.create(
            code=order_id,
            time=created_at,
            amount=amount_rial,
            first_amount=amount,
            status=False,
            msg_id=None,
            id=user_id,
        )
        if not invoice:
            return BalanceDepositAutoResponse(ok=False, error="خطا در ایجاد فاکتور")

        return BalanceDepositAutoResponse(
            ok=True,
            message="فاکتور کارت به کارت خودکار صادر شد. مبلغ ریالی را دقیقاً واریز کنید تا SMS به صورت خودکار تایید شود.",
            order_id=order_id,
            amount_irt=amount,
            amount_rial=amount_rial,
            card_number=getattr(settings, "cart_num", None),
            card_name=getattr(settings, "cart_name", None),
            expires_at=created_at + AUTO_CARD_TTL_SECONDS,
            created_at=created_at,
        )
    except ValueError as e:
        return BalanceDepositAutoResponse(ok=False, error=str(e))
    except Exception as e:
        return BalanceDepositAutoResponse(ok=False, error=str(e))


@router.post("/webapp/balance/deposit/auto-card/status", response_model=BalanceAutoCardStatusResponse)
async def auto_card_deposit_status(request: BalanceAutoCardStatusRequest) -> BalanceAutoCardStatusResponse:
    """Poll one auto-card invoice: pending while it still exists, otherwise paid or expired.

    The invoice row is deleted the moment the matching bank SMS lands, so
    "gone" is resolved by looking for the approved transaction the SMS
    handler creates for the same user/amount at/after this invoice's creation.
    """
    try:
        user_id = await authenticate_user(
            init_data=request.init_data,
            session_token=request.session_token,
        )
        invoice = await CRUDAutoCard().read(request.order_id)
        if invoice and int(invoice.id) == user_id:
            return BalanceAutoCardStatusResponse(ok=True, status="pending")

        paid = await TransactionCRUD().exists_recent_approved(
            user_id=user_id,
            method="auto",
            amount=request.amount_irt,
            since_ts=request.created_at,
        )
        return BalanceAutoCardStatusResponse(ok=True, status="paid" if paid else "expired")
    except ValueError as e:
        return BalanceAutoCardStatusResponse(ok=False, error=str(e))
    except Exception as e:
        return BalanceAutoCardStatusResponse(ok=False, error=str(e))


async def _log_duplicate_receipt(user_id: int, amount: int, content: bytes, filename: str | None) -> None:
    """Report a reused receipt image to the manual-card log channel (no transaction is created)."""
    target = await LogChannelManager().get_log_channel_destination(LogType.MANUAL_CARD.value)
    if not target:
        return
    user_record = await UserCRUD().read_user(user_id)
    lines: list[LogText | str] = [
        DUPLICATE_RECEIPT_LOG_HEADER
        + lt(
            f"👤 **شناسه کاربر:** `{user_id}` {WEBAPP_RECEIPT_TAG}",
            f"👤 **User ID:** `{user_id}` {WEBAPP_RECEIPT_TAG}",
        )
    ]
    if user_record and getattr(user_record, "number", None):
        lines.append(lt(f"🔢 **شماره تلفن:** {user_record.number}", f"🔢 **Phone:** {user_record.number}"))
    lines.append(lt(f"🛡️ **مبلغ وارد شده** `{int(amount):,}` تومان", f"🛡️ **Amount entered** `{int(amount):,}` toman"))
    lines.append(
        lt("❌ **وضعیت:** رسید تکراری (hash قبلاً ثبت شده)", "❌ **Status:** duplicate receipt (hash already on file)")
    )
    photo_buf = BytesIO(content)
    photo_buf.name = filename or "receipt.jpg"
    try:
        await Kenzo.send_file(
            target["chat_id"],
            photo_buf,
            caption=await render_log_text(join_log(lines, "\n"), CAPTION_LIMIT),
            force_document=False,
            reply_to=target.get("topic_id"),
        )
    except Exception as e:
        logger.warning("Failed to log duplicate webapp receipt user=%s: %s", user_id, e)


@router.post("/webapp/balance/deposit/manual/receipt", response_model=BalanceDepositManualReceiptResponse)
async def deposit_manual_receipt(
    amount: int = Form(...),
    session_token: str | None = Form(None),
    init_data: str | None = Form(None),
    file: UploadFile = File(...),
) -> BalanceDepositManualReceiptResponse:
    """Upload receipt image for a pending manual deposit; sends to log channel for approve/reject."""
    try:
        user_id = await authenticate_user(
            init_data=init_data,
            session_token=session_token,
        )
        settings = await SettingsManager().get_settings()
        if not settings or not settings.pay_mode:
            return BalanceDepositManualReceiptResponse(ok=False, error="پرداخت کارت به کارت غیرفعال است")
        user = await UserCRUD().read_user(user_id)
        if _phone_verify_required(settings, user):
            return BalanceDepositManualReceiptResponse(ok=False, error="ابتدا باید شماره تلفن خود را تایید کنید.")
        min_a = int(settings.manual_deposit_min or 0)
        max_a = int(settings.manual_deposit_max or 0)
        if amount < min_a or amount > max_a:
            return BalanceDepositManualReceiptResponse(
                ok=False,
                error=f"مبلغ باید بین {min_a:,} تا {max_a:,} تومان باشد",
            )

        filename = (file.filename or "").lower()
        content_type = (file.content_type or "").lower()
        looks_like_image = content_type.startswith("image/") or filename.endswith(
            (".jpg", ".jpeg", ".png", ".webp", ".gif", ".heic", ".heif")
        )
        if not looks_like_image:
            return BalanceDepositManualReceiptResponse(ok=False, error="فایل باید تصویر باشد (JPG, PNG, ...)")

        content = await file.read()
        if not content or len(content) > 10 * 1024 * 1024:
            return BalanceDepositManualReceiptResponse(ok=False, error="حجم تصویر حداکثر ۱۰ مگابایت باشد")

        phash = await asyncio.to_thread(compute_receipt_phash, content)
        duplicate_check_failed = phash is None
        if duplicate_check_failed:
            logger.warning("webapp receipt from user=%s accepted without duplicate check", user_id)
        if phash and await ReceiptHashCRUD().try_insert(phash, int(user_id)) is None:
            await _log_duplicate_receipt(user_id, amount, content, file.filename)
            return BalanceDepositManualReceiptResponse(
                ok=True,
                message="رسید ارسال شد و در انتظار تایید پشتیبانی است.",
            )

        tx = await TransactionCRUD().create(user_id=user_id, amount=amount, method="manual")
        if phash:
            await ReceiptHashCRUD().update_transaction_id(phash, tx.id)
        rule_crud = ManualAutoApproveRuleCRUD()
        matched_rule = await rule_crud.schedule_for_transaction(tx, manual_only=duplicate_check_failed)
        tx = await TransactionCRUD().get(tx.id) or tx

        user_record = await UserCRUD().read_user(user_id)
        crud = TransactionCRUD()
        manual_approved = await crud.count_user_transactions(user_id, status="approved", method="manual")
        manual_rejected = await crud.count_user_transactions(user_id, status="rejected", method="manual")
        amount = int(getattr(tx, "amount", 0))
        successful_count = manual_approved
        auto_status = rule_crud.format_status_line(
            matched_rule,
            auto_approve_at=getattr(tx, "auto_approve_at", None),
            successful_count=successful_count,
        )
        user_info = lt(f"👤 **شناسه کاربر:** `{user_id}`", f"👤 **User ID:** `{user_id}`")
        if user_record:
            if getattr(user_record, "number", None):
                user_info += lt(f"\n🔢 **شماره تلفن:** {user_record.number}", f"\n🔢 **Phone:** {user_record.number}")
            wallet_balance = int(getattr(user_record, "amount", 0) or 0)
            user_info += lt(
                f"\n💰 **موجودی:** `{wallet_balance:,}` تومان", f"\n💰 **Balance:** `{wallet_balance:,}` toman"
            )
        user_info += lt(f"\n🛡️ **مبلغ واریزی:** `{amount:,}` تومان", f"\n🛡️ **Amount paid:** `{amount:,}` toman")
        user_info += "\n" + auto_status
        if duplicate_check_failed:
            user_info += "\n" + DUPLICATE_CHECK_UNAVAILABLE_LOG_LINE
        user_info += lt(
            f"\n📊 **دستی:** تایید `{manual_approved}` | رد `{manual_rejected}`",
            f"\n📊 **Manual:** approved `{manual_approved}` | rejected `{manual_rejected}`",
        )
        log_message = (
            lt(f"💳 #کارت_به_کارت {WEBAPP_RECEIPT_TAG}\n", f"💳 #card_to_card {WEBAPP_RECEIPT_TAG}\n") + user_info
        )
        buttons = transaction_review_buttons(tx.id)
        target = await LogChannelManager().get_log_channel_destination(LogType.MANUAL_CARD.value)
        if target:
            chat_id, topic_id = target["chat_id"], target.get("topic_id")
            photo_buf = BytesIO(content)
            photo_buf.name = file.filename or "receipt.jpg"
            message = await Kenzo.send_file(
                chat_id,
                photo_buf,
                caption=await render_log_text(log_message, CAPTION_LIMIT),
                buttons=buttons,
                force_document=False,
                reply_to=topic_id,
            )
            if message and getattr(message, "id", None):
                await TransactionCRUD().update(
                    tx.id,
                    message_id=message.id,
                    message_chat_id=getattr(message, "chat_id", None) or getattr(message, "peer_id", None),
                )
        return BalanceDepositManualReceiptResponse(
            ok=True,
            message="رسید ارسال شد و در انتظار تایید پشتیبانی است.",
        )
    except ValueError as e:
        return BalanceDepositManualReceiptResponse(ok=False, error=str(e))
    except Exception:
        return BalanceDepositManualReceiptResponse(ok=False, error=internal_error("deposit_manual_receipt"))


@router.post("/webapp/balance/deposit/crypto", response_model=BalanceDepositCryptoResponse)
async def deposit_crypto(request: BalanceDepositCryptoRequest) -> BalanceDepositCryptoResponse:
    """Create crypto invoice (TRX, USDT, TON) and return wallet + amount."""
    try:
        user_id = await authenticate_user(
            init_data=request.init_data,
            session_token=request.session_token,
        )
        settings = await SettingsManager().get_settings()
        if not settings or not settings.arz_mode:
            return BalanceDepositCryptoResponse(ok=False, error="پرداخت ارزی غیرفعال است")
        currency = (request.currency or "").strip().lower()
        if currency not in CRYPTO_CURRENCIES:
            return BalanceDepositCryptoResponse(
                ok=False, error="ارز نامعتبر. trx, usdt, usdt-ton, usdt-bep20, ton یا pol انتخاب کنید."
            )
        amount = request.amount
        min_a = int(settings.crypto_deposit_min or 0)
        max_a = int(settings.crypto_deposit_max or 0)
        if amount < min_a or amount > max_a:
            return BalanceDepositCryptoResponse(
                ok=False,
                error=f"مبلغ باید بین {min_a:,} تا {max_a:,} تومان باشد",
            )
        if await count_pending_orders(user_id) >= 3:
            return BalanceDepositCryptoResponse(
                ok=False,
                error="بیش از سه فاکتور در انتظار دارید. ابتدا فاکتورهای قبلی را پرداخت کنید.",
            )
        order_id = await allocate_order_id()
        if order_id is None:
            return BalanceDepositCryptoResponse(ok=False, error="ساخت فاکتور انجام نشد. لطفاً دوباره تلاش کنید.")
        wallet = await WalletCRUD().get_wallet_by_type(crypto_wallet_type(currency))
        if not wallet:
            return BalanceDepositCryptoResponse(
                ok=False,
                error=f"کیف پول {currency.upper()} در سیستم ثبت نشده است.",
            )
        saved = await add_order_with_unique_amount(
            order_id=order_id,
            user_id=user_id,
            arz=crypto_wallet_type(currency),
            amount_irt=amount,
            createtime=Time_Date()["stamp"],
            pick_amount=crypto_amount_picker(currency, settings, amount),
            msg_id=None,
        )
        if not saved.get("success"):
            return BalanceDepositCryptoResponse(ok=False, error="ساخت فاکتور انجام نشد. لطفاً دوباره تلاش کنید.")
        amount_crypto = saved["record"]["amount"]

        await enqueue(
            message=lt(
                f"#فاکتور_جدید_{currency.upper()} (وب‌اپ)\n"
                f"👤 شناسه کاربر: `{user_id}`\n"
                f"💡 شماره فاکتور: `{order_id}`\n"
                f"💵 مبلغ فاکتور: `{amount:,}` تومان\n"
                f"💰 مقدار {currency.upper()}: `{amount_crypto}`",
                f"#new_invoice_{currency.upper()} (web app)\n"
                f"👤 User ID: `{user_id}`\n"
                f"💡 Invoice no.: `{order_id}`\n"
                f"💵 Invoice amount: `{amount:,}` toman\n"
                f"💰 Amount of {currency.upper()}: `{amount_crypto}`",
            ),
            log_type=LogType.CRYPTO,
        )

        return BalanceDepositCryptoResponse(
            ok=True,
            order_id=order_id,
            wallet_address=getattr(wallet, "address", None),
            amount_crypto=str(amount_crypto),
            amount_irt=amount,
            currency=currency.upper(),
        )
    except ValueError as e:
        return BalanceDepositCryptoResponse(ok=False, error=str(e))
    except Exception:
        return BalanceDepositCryptoResponse(ok=False, error=internal_error("deposit_crypto"))


@router.post("/webapp/balance/deposit/stars", response_model=BalanceDepositStarsResponse)
async def deposit_stars(request: BalanceDepositStarsRequest) -> BalanceDepositStarsResponse:
    """Create a Telegram Stars invoice link for Mini App openInvoice payment."""
    try:
        user_id = await authenticate_user(
            init_data=request.init_data,
            session_token=request.session_token,
        )
        settings = await SettingsManager().get_settings()
        if not settings or not getattr(settings, "cart_sta", False):
            return BalanceDepositStarsResponse(ok=False, error="پرداخت با استارز غیرفعال است")

        amount = request.amount
        min_a = int(settings.crypto_deposit_min or 0)
        max_a = int(settings.crypto_deposit_max or 0)
        if amount < min_a or amount > max_a:
            return BalanceDepositStarsResponse(
                ok=False,
                error=f"مبلغ باید بین {min_a:,} تا {max_a:,} تومان باشد",
            )
        if not int(getattr(settings, "arz_usd", 0) or 0):
            return BalanceDepositStarsResponse(ok=False, error="نرخ دلار برای محاسبه استارز تنظیم نشده است")

        tx, invoice_url, stars = await create_star_invoice_link(user_id, amount)
        usd_rate_irt = int(settings.arz_usd)
        return BalanceDepositStarsResponse(
            ok=True,
            message="فاکتور استارز آماده است. پرداخت را در تلگرام تکمیل کنید.",
            tx_id=int(tx.id),
            invoice_no=tx.invoice_no,
            amount_irt=amount,
            stars=stars,
            usd_rate_irt=usd_rate_irt,
            star_price_irt=round(usd_rate_irt * STAR_USD_PRICE, 2),
            invoice_url=invoice_url,
        )
    except ValueError as e:
        return BalanceDepositStarsResponse(ok=False, error=str(e))
    except Exception:
        return BalanceDepositStarsResponse(ok=False, error=internal_error("deposit_stars"))
