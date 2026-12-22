"""Authenticated trial discovery and claim, using the same rules as Telegram chat."""

from __future__ import annotations

import contextlib

from fastapi import APIRouter
from pydantic import BaseModel, Field

from app.logger import LogType
from app.models.webapp.common import WebAppAuthRequest
from app.routers.webapp.auth import authenticate_user
from app.routers.webapp.errors import internal_error
from app.services.bot_reseller.panel import expire_timestamp
from app.services.log_language import lt
from app.services.panels.free_trial import TrialRefused, claim, options
from app.services.panels.settings import panel_test_duration_days, panel_test_volume_gb
from app.telegram.shared.utils.logging import send_log_message

router = APIRouter()


class TrialOffer(BaseModel):
    panel_code: int
    name: str
    gb: float
    days: int


class TrialOptionsResponse(BaseModel):
    ok: bool = True
    error: str | None = None
    reason: str = "unavailable"
    offers: list[TrialOffer] = Field(default_factory=list)


class TrialClaimRequest(WebAppAuthRequest):
    panel_code: int


class TrialClaimResponse(BaseModel):
    ok: bool = True
    error: str | None = None
    service_code: int | None = None
    service: dict | None = None


@router.post("/webapp/trial/options", response_model=TrialOptionsResponse)
async def trial_options(request: WebAppAuthRequest):
    try:
        uid = await authenticate_user(init_data=request.init_data, session_token=request.session_token)
        if not uid:
            raise ValueError("ورود نامعتبر است.")
        result = await options(int(uid))
        return TrialOptionsResponse(
            reason=result.reason,
            offers=[
                TrialOffer(
                    panel_code=int(p.code), name=p.name, gb=panel_test_volume_gb(p), days=panel_test_duration_days(p)
                )
                for p in result.panels
            ],
        )
    except ValueError as exc:
        return TrialOptionsResponse(ok=False, error=str(exc))
    except Exception:
        return TrialOptionsResponse(ok=False, error=internal_error("trial options"))


@router.post("/webapp/trial/claim", response_model=TrialClaimResponse)
async def trial_claim(request: TrialClaimRequest):
    try:
        uid = await authenticate_user(init_data=request.init_data, session_token=request.session_token)
        if not uid:
            raise ValueError("ورود نامعتبر است.")
        result = await claim(int(uid), request.panel_code)
    except (ValueError, TrialRefused) as exc:
        return TrialClaimResponse(ok=False, error=str(exc))
    except Exception:
        return TrialClaimResponse(ok=False, error=internal_error("trial claim"))

    # Logging is best effort. The trial is already saved, so a log failure must not
    # make the customer believe the claim failed.
    with contextlib.suppress(Exception):
        await send_log_message(
            LogType.OTHER,
            message=lt(
                f"📢 دریافت تست رایگان · مینی‌اپ\nکاربر: `{uid}`\nکد سرویس: `{result.code}`\nحجم: {result.volume_gb:g} گیگ · {result.duration_days} روز",
                f"📢 Free trial taken · Mini App\nUser: `{uid}`\nService code: `{result.code}`\nData: {result.volume_gb:g} GB · {result.duration_days} days",
            ),
        )
    return TrialClaimResponse(
        service_code=result.code,
        service={
            "code": str(result.code),
            "username": result.username,
            "panel_name": result.panel.name,
            "status": str(result.panel_user.status),
            "used_traffic_bytes": int(result.panel_user.used_traffic or 0),
            "total_traffic_bytes": int(result.panel_user.data_limit or 0),
            "expiration_timestamp": expire_timestamp(result.panel_user.expire),
            "subscription_url": result.subscription_url,
            "single_config_links": [],
            "is_test": True,
        },
    )
