"""Shared eligibility and provisioning for Telegram and Web App free trials."""

from __future__ import annotations

import time
from dataclasses import dataclass
from secrets import randbelow
from typing import Any

from httpx import HTTPStatusError
from pasarguard import UserCreate
from pasarguard.enums import UserDataLimitResetStrategy
from sqlalchemy import or_, select, update

from app.db.base import AsyncSessionLocal as Session
from app.db.crud.settings import SettingsManager
from app.db.crud.user import UserCRUD
from app.db.models.services import Service
from app.db.models.user import User
from app.logger import get_logger
from app.services.bot_reseller import panel as panel_api
from app.services.panels.admins import _with_auth_retry
from app.services.panels.auth import fetch_panel_groups_with_auth
from app.services.panels.settings import panel_default_group_ids, panel_test_duration_days, panel_test_volume_gb
from app.services.panels.trials import admin_unlimited_trial, trial_panels
from app.telegram.shared.guards.channel_gate import get_not_joined_channels
from app.utils.formatting.conversions import day_to_timestamp, gigabytes_to_bytes
from config import ADMIN_ID

logger = get_logger(__name__)

ALREADY = "شما قبلاً تست خود را گرفته‌اید."
UNAVAILABLE = "دریافت تست رایگان فعلاً در دسترس نیست."
MEMBERSHIP = "برای دریافت تست ابتدا عضویت کانال‌ها را در ربات تکمیل کنید."
PHONE = "برای دریافت تست ابتدا شماره تلفن خود را در ربات تأیید کنید."


class TrialRefused(Exception):
    pass


@dataclass
class TrialOptions:
    reason: str
    panels: list[Any]
    unlimited: bool


@dataclass
class TrialResult:
    code: int
    username: str
    panel: Any
    panel_user: Any
    subscription_url: str
    volume_gb: float
    duration_days: int
    creation_time: float


async def options(user_id: int) -> TrialOptions:
    settings = await SettingsManager().get_settings()
    unlimited = admin_unlimited_trial(user_id, settings)
    user = await UserCRUD().read_user(user_id=user_id)
    if not settings or not user or (not settings.bot_mode and user_id not in ADMIN_ID):
        return TrialOptions("unavailable", [], unlimited)
    if not unlimited and not settings.test_mode:
        return TrialOptions("unavailable", [], unlimited)
    if not unlimited and user.tested:
        return TrialOptions("claimed", [], unlimited)
    panels = await trial_panels(settings)
    if not panels:
        return TrialOptions("unavailable", [], unlimited)
    if not unlimited and await get_not_joined_channels(user_id):
        return TrialOptions("membership", [], unlimited)
    if not unlimited and settings.test_phone_verify and not (user.number or "").startswith(("+98", "98")):
        return TrialOptions("phone", [], unlimited)
    return TrialOptions("eligible", panels, unlimited)


def resolve_group_ids(panel, groups) -> list[int]:
    existing = {g.id for g in groups.groups}
    selected = sorted(set(panel_default_group_ids(panel)) & existing)
    return selected or [g.id for g in groups.groups]


async def _find_panel_user(panel, username: str):
    try:
        return await _with_auth_retry(
            panel, lambda api, token: api.get_user_by_username(username=username, token=token)
        )
    except HTTPStatusError as exc:
        if exc.response.status_code == 404:
            return None
        raise


def _is_conflict(exc: Exception) -> bool:
    return isinstance(exc, HTTPStatusError) and exc.response.status_code == 409


# How far the expiry of a found panel user may be from the one we sent and still count as ours.
_EXPIRE_SLACK = 300


def _is_this_claims_user(found, payload: UserCreate) -> bool:
    """True only for the panel user this very request created (its response was lost).

    The name is ``test_<code>`` with a code picked for this claim, so a match is normally ours.
    A leftover user with the same name (an old trial whose panel delete failed) is still
    refused: it must also carry our note, be unused, and have the limits we just sent.
    """
    if found is None or getattr(found, "note", None) != payload.note:
        return False
    if int(getattr(found, "used_traffic", 0) or 0) != 0:
        return False
    if int(getattr(found, "data_limit", 0) or 0) != int(payload.data_limit or 0):
        return False
    expire = panel_api.expire_timestamp(getattr(found, "expire", None))
    return expire is not None and payload.expire is not None and abs(expire - int(payload.expire)) <= _EXPIRE_SLACK


async def _unused_code(session) -> int:
    for _ in range(20):
        code = 10000 + randbelow(9990000)
        if not await session.scalar(select(Service.code).where(Service.code == code)):
            return code
    raise TrialRefused(UNAVAILABLE)


async def _reserve(user_id: int, unlimited: bool) -> int:
    """Short transaction 1: mark the trial as taken and pick a service code, then commit.

    The conditional UPDATE makes two claims at once (chat + app, or a double tap) give one
    trial. Nothing stays locked while the panel is called afterwards.
    """
    async with Session() as session:
        if not unlimited:
            reserved = await session.execute(
                update(User)
                .where(User.id == user_id, or_(User.tested.is_(False), User.tested.is_(None)))
                .values(tested=True)
            )
            if reserved.rowcount != 1:
                raise TrialRefused(ALREADY)
        code = await _unused_code(session)
        await session.commit()
    return code


async def _release(user_id: int) -> None:
    """Give the trial back after a failed claim, so the user can try again."""
    try:
        async with Session() as session:
            await session.execute(update(User).where(User.id == user_id, User.tested.is_(True)).values(tested=False))
            await session.commit()
    except Exception:
        logger.exception("could not release the trial reservation of %s", user_id)


async def _create_on_panel(panel, payload: UserCreate):
    """Create the panel user; if the response was lost, adopt it only when it is this request's."""
    try:
        return await panel_api.create_user(panel, payload)
    except Exception as exc:
        if _is_conflict(exc):
            raise
        logger.warning("trial create on panel %s failed (%s); checking whether it went through", panel.code, exc)
        try:
            found = await _find_panel_user(panel, payload.username)
        except Exception:
            logger.exception("trial lookup on panel %s failed", panel.code)
            raise exc from None
        if _is_this_claims_user(found, payload):
            return found
        raise


async def claim(user_id: int, panel_code: int) -> TrialResult:
    """Give one free trial on the chosen panel. The chat and the web app both call this.

    1. A short transaction reserves ``tested`` and a service code, and commits.
    2. The chosen panel (only that one) is called with no database session open.
    3. A second short transaction saves the service row.
    If 2 or 3 fails, the panel user is removed where possible and the reservation is released.
    If the process dies between 1 and 3, the user keeps ``tested`` without a trial; an admin
    trial reset clears it. The panel username is ``test_<code>`` as before.
    """
    eligibility = await options(user_id)
    if eligibility.reason != "eligible":
        raise TrialRefused(
            {"claimed": ALREADY, "membership": MEMBERSHIP, "phone": PHONE}.get(eligibility.reason, UNAVAILABLE)
        )
    panel = next((p for p in eligibility.panels if int(p.code) == int(panel_code)), None)
    if panel is None:
        raise TrialRefused(UNAVAILABLE)

    unlimited = eligibility.unlimited
    started = time.monotonic()
    code = await _reserve(user_id, unlimited)
    panel_user = None
    saving = False
    try:
        volume = float(panel_test_volume_gb(panel))
        duration = int(panel_test_duration_days(panel))
        limit = gigabytes_to_bytes(volume)
        groups = await fetch_panel_groups_with_auth(panel)
        group_ids = resolve_group_ids(panel, groups)
        for attempt in range(2):
            expire = day_to_timestamp(duration)
            payload = UserCreate(
                username=f"test_{code}",
                group_ids=group_ids,
                data_limit=limit,
                expire=expire,
                note=f"{user_id}\ntest",
                data_limit_reset_strategy=UserDataLimitResetStrategy.NO_RESET,
            )
            try:
                panel_user = await _create_on_panel(panel, payload)
                break
            except Exception as exc:
                if not _is_conflict(exc) or attempt:
                    raise
                # A leftover panel user already has this name: take another code once.
                async with Session() as session:
                    code = await _unused_code(session)
        url = panel_api.subscription_url(panel, panel_user)
        if not url:
            raise TrialRefused(UNAVAILABLE)
        async with Session() as session:
            session.add(
                Service(
                    code=code,
                    username=payload.username,
                    enable=True,
                    in_panel=panel.code,
                    panel_userid=int(panel_user.id),
                    id=user_id,
                    package_size=int(panel_user.data_limit or limit),
                    createtime=int(time.time()),
                    expiration_time=panel_api.expire_timestamp(panel_user.expire) or expire,
                    is_test=True,
                )
            )
            await session.flush()  # a clash on the service code fails here, before anything is saved
            saving = True
            await session.commit()
    except Exception:
        if saving:
            # The commit itself failed: it may still have been saved, so delete nothing.
            # Worst case the user keeps `tested` and a panel user without a row; an admin reset fixes it.
            logger.exception("saving trial service %s for %s may have failed", code, user_id)
            raise
        if panel_user is not None:
            try:
                await panel_api.remove_user(panel, int(panel_user.id))
            except Exception:
                logger.exception("could not remove trial panel user test_%s on panel %s", code, panel.code)
        if not unlimited:
            await _release(user_id)
        raise
    return TrialResult(code, payload.username, panel, panel_user, url, volume, duration, time.monotonic() - started)
