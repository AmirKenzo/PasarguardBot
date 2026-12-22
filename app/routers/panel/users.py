"""Bot users: list, detail, balance, block, direct message and panel-admin transfer."""

from __future__ import annotations

import asyncio

from fastapi import APIRouter, Request

from app.db.crud import wallet_ledger
from app.models.panel.common import ActionResponse, PanelRequest, page_meta
from app.models.panel.users import (
    PanelTransferAdminRow,
    PanelTransferAdminsRequest,
    PanelTransferAdminsResponse,
    PanelTransferConflictRow,
    PanelTransferPreviewRequest,
    PanelTransferPreviewResponse,
    PanelTransferResultRow,
    PanelTransferStartRequest,
    PanelTransferStartResponse,
    PanelTransferStatusRequest,
    PanelTransferStatusResponse,
    PanelTransferUnlimitedRow,
    PanelUserBalanceRequest,
    PanelUserBalanceResponse,
    PanelUserBlockRequest,
    PanelUserDetailRequest,
    PanelUserDetailResponse,
    PanelUserMessageRequest,
    PanelUserPhoneRequest,
    PanelUserPhoneResponse,
    PanelUserRow,
    PanelUserServiceRow,
    PanelUsersRequest,
    PanelUsersResponse,
    PanelUsersStatsResponse,
    PanelUserTransactionRow,
    PanelUserWalletEntryRow,
    PanelUserWalletHistoryRequest,
    PanelUserWalletHistoryResponse,
    UserState,
)
from app.panel import audit, mutations, queries
from app.routers.panel import guard
from app.routers.panel.auth import PanelActor
from app.services.panels import admin_transfer
from app.services.panels.admin_transfer import TransferError
from app.utils.formatting import normalise_phone_number

router = APIRouter()

_STATUS_TO_STATE: dict[str, UserState] = {
    "ban": "banned",
    "BlockedBot": "blocked_bot",
    "DeleteAccount": "deleted",
}


def _user_state(user) -> UserState:
    return _STATUS_TO_STATE.get(user.status or "", "active")


def _user_row(user, services: int = 0) -> PanelUserRow:
    joined_at = int(user.time_s) if user.time_s else None
    return PanelUserRow(
        id=int(user.id),
        status=user.status,
        state=_user_state(user),
        number=user.number,
        balance=int(user.amount or 0),
        joined_at=joined_at,
        services=services,
        is_new=joined_at is not None and joined_at >= queries.new_user_cutoff(),
    )


@router.post("/panel/users", response_model=PanelUsersResponse)
async def list_users(payload: PanelUsersRequest, request: Request) -> PanelUsersResponse:
    async def handle(_: PanelActor) -> PanelUsersResponse:
        (rows, total), new_count = await asyncio.gather(
            queries.list_users(
                q=payload.q.strip(),
                state=payload.state,
                page=payload.page,
                per_page=payload.limit,
                sort=payload.sort,
            ),
            queries.count_new_users(),
        )
        return PanelUsersResponse(
            users=[_user_row(user) for user in rows],
            meta=page_meta(total, payload.page, payload.limit),
            new_count=new_count,
        )

    return await guard.run(payload, request, PanelUsersResponse, handle)


@router.post("/panel/users/stats", response_model=PanelUsersStatsResponse)
async def users_stats(payload: PanelRequest, request: Request) -> PanelUsersStatsResponse:
    async def handle(_: PanelActor) -> PanelUsersStatsResponse:
        return PanelUsersStatsResponse(**await queries.users_stats())

    return await guard.run(payload, request, PanelUsersStatsResponse, handle)


@router.post("/panel/users/detail", response_model=PanelUserDetailResponse)
async def user_detail(payload: PanelUserDetailRequest, request: Request) -> PanelUserDetailResponse:
    async def handle(_: PanelActor) -> PanelUserDetailResponse:
        user = await queries.get_user(payload.user_id)
        if user is None:
            return PanelUserDetailResponse(ok=False, error="کاربری با این آیدی پیدا نشد.")

        services, transactions, referrals, panels = await asyncio.gather(
            queries.user_services(payload.user_id),
            queries.user_transactions(payload.user_id),
            queries.user_referrals(payload.user_id),
            queries.panel_names(),
        )
        return PanelUserDetailResponse(
            user=_user_row(user, services=len(services)),
            services=[
                PanelUserServiceRow(
                    code=int(service.code),
                    username=service.username,
                    panel=panels.get(int(service.in_panel or 0)),
                    package_size=service.package_size,
                    expiration_time=service.expiration_time,
                    enable=bool(service.enable),
                    is_test=bool(service.is_test),
                )
                for service in services
            ],
            transactions=[
                PanelUserTransactionRow(
                    id=int(tx.id),
                    amount=int(tx.amount or 0),
                    status=tx.status,
                    created_at=tx.created_at,
                )
                for tx in transactions
            ],
            referrals=referrals,
        )

    return await guard.run(payload, request, PanelUserDetailResponse, handle)


@router.post("/panel/users/wallet-history", response_model=PanelUserWalletHistoryResponse)
async def wallet_history(payload: PanelUserWalletHistoryRequest, request: Request) -> PanelUserWalletHistoryResponse:
    async def handle(_: PanelActor) -> PanelUserWalletHistoryResponse:
        rows, total = await wallet_ledger.list_for_user(
            payload.user_id, page=payload.page, limit=payload.limit, kind=payload.kind
        )
        return PanelUserWalletHistoryResponse(
            entries=[
                PanelUserWalletEntryRow(
                    id=row.id,
                    delta=row.delta,
                    balance_before=None if row.balance_after is None else row.balance_after - row.delta,
                    balance_after=row.balance_after,
                    reason=row.reason,
                    ref_type=row.ref_type,
                    ref_id=row.ref_id,
                    actor_id=row.actor_id,
                    created_at=row.created_at,
                )
                for row in rows
            ],
            meta=page_meta(total, payload.page, payload.limit),
        )

    return await guard.run(payload, request, PanelUserWalletHistoryResponse, handle)


@router.post("/panel/users/balance", response_model=PanelUserBalanceResponse)
async def adjust_balance(payload: PanelUserBalanceRequest, request: Request) -> PanelUserBalanceResponse:
    async def handle(actor: PanelActor) -> PanelUserBalanceResponse:
        if payload.delta == 0:
            return PanelUserBalanceResponse(ok=False, error="مقدار نمی‌تواند صفر باشد.")
        balance = await mutations.adjust_balance(actor, payload.user_id, payload.delta, notify=payload.notify)
        if balance is None:
            return PanelUserBalanceResponse(ok=False, error="کاربری با این آیدی پیدا نشد.")
        return PanelUserBalanceResponse(balance=balance, message="موجودی به‌روزرسانی شد.")

    return await guard.run(payload, request, PanelUserBalanceResponse, handle)


@router.post("/panel/users/block", response_model=ActionResponse)
async def set_block(payload: PanelUserBlockRequest, request: Request) -> ActionResponse:
    async def handle(actor: PanelActor) -> ActionResponse:
        ok = await mutations.set_user_block(actor, payload.user_id, payload.blocked, notify=payload.notify)
        if not ok:
            return ActionResponse(ok=False, error="کاربری با این آیدی پیدا نشد.")
        return ActionResponse(message="کاربر مسدود شد." if payload.blocked else "مسدودی کاربر برداشته شد.")

    return await guard.run(payload, request, ActionResponse, handle)


@router.post("/panel/users/phone", response_model=PanelUserPhoneResponse)
async def set_phone(payload: PanelUserPhoneRequest, request: Request) -> PanelUserPhoneResponse:
    async def handle(actor: PanelActor) -> PanelUserPhoneResponse:
        raw = payload.phone.strip()
        # An empty field clears the number rather than failing validation.
        phone = normalise_phone_number(raw) if raw else None
        if raw and not phone:
            return PanelUserPhoneResponse(ok=False, error="فرمت شمارهٔ تلفن معتبر نیست.")
        if not await mutations.set_user_phone(actor, payload.user_id, phone):
            return PanelUserPhoneResponse(ok=False, error="کاربری با این آیدی پیدا نشد.")
        return PanelUserPhoneResponse(
            number=phone,
            message="شماره ثبت شد." if phone else "شماره حذف شد.",
        )

    return await guard.run(payload, request, PanelUserPhoneResponse, handle)


@router.post("/panel/users/message", response_model=ActionResponse)
async def send_message(payload: PanelUserMessageRequest, request: Request) -> ActionResponse:
    async def handle(actor: PanelActor) -> ActionResponse:
        await mutations.send_user_message(actor, payload.user_id, payload.text.strip())
        return ActionResponse(message="پیام ارسال شد.")

    return await guard.run(payload, request, ActionResponse, handle)


_USER_NOT_FOUND = "کاربری با این آیدی پیدا نشد."
_PANEL_NOT_FOUND = "پنلی با این کد پیدا نشد."


async def _transfer_target(user_id: int, panel_code: int):
    """Resolve the bot user and panel for a transfer call, or raise a user-facing error."""
    if await queries.get_user(user_id) is None:
        raise TransferError(_USER_NOT_FOUND)
    panel = await queries.get_panel(panel_code)
    if panel is None:
        raise TransferError(_PANEL_NOT_FOUND)
    return panel


@router.post("/panel/users/transfer/admins", response_model=PanelTransferAdminsResponse)
async def transfer_admins(payload: PanelTransferAdminsRequest, request: Request) -> PanelTransferAdminsResponse:
    async def handle(_: PanelActor) -> PanelTransferAdminsResponse:
        try:
            panel = await _transfer_target(payload.user_id, payload.panel_code)
            current, admins = await admin_transfer.list_transfer_admins(panel, payload.user_id)
        except TransferError as exc:
            return PanelTransferAdminsResponse(ok=False, error=str(exc))
        return PanelTransferAdminsResponse(
            current_admin=current,
            admins=[
                PanelTransferAdminRow(
                    username=item.username,
                    total_users=item.total_users,
                    status=item.status or None,
                    note=item.note,
                    suggested=item.suggested,
                )
                for item in admins
            ],
        )

    return await guard.run(payload, request, PanelTransferAdminsResponse, handle)


@router.post("/panel/users/transfer/preview", response_model=PanelTransferPreviewResponse)
async def transfer_preview(payload: PanelTransferPreviewRequest, request: Request) -> PanelTransferPreviewResponse:
    async def handle(_: PanelActor) -> PanelTransferPreviewResponse:
        try:
            panel = await _transfer_target(payload.user_id, payload.panel_code)
            preview = await admin_transfer.build_preview(
                panel,
                telegram_id=payload.user_id,
                source_admin=payload.source_admin,
                target_admin=payload.target_admin,
            )
        except TransferError as exc:
            return PanelTransferPreviewResponse(ok=False, error=str(exc))
        return PanelTransferPreviewResponse(
            target_admin=preview.target_admin,
            total_users=preview.total_users,
            status_counts=preview.status_counts,
            active_users=preview.active_users,
            will_create=preview.will_create,
            already_linked=preview.already_linked,
            conflicts=[PanelTransferConflictRow(**item) for item in preview.conflicts],
            conflicts_total=preview.conflicts_total,
            unlimited_total=preview.unlimited_total,
            unlimited=[PanelTransferUnlimitedRow(**item) for item in preview.unlimited],
            active_used_traffic=preview.active_used_traffic,
            active_data_limit=preview.active_data_limit,
        )

    return await guard.run(payload, request, PanelTransferPreviewResponse, handle)


@router.post("/panel/users/transfer/start", response_model=PanelTransferStartResponse)
async def transfer_start(payload: PanelTransferStartRequest, request: Request) -> PanelTransferStartResponse:
    async def handle(actor: PanelActor) -> PanelTransferStartResponse:
        try:
            panel = await _transfer_target(payload.user_id, payload.panel_code)
            job = await admin_transfer.start_transfer(
                panel,
                telegram_id=payload.user_id,
                source_admin=payload.source_admin,
                target_admin=payload.target_admin,
                actor_id=actor.user_id,
                notify=payload.notify,
            )
        except TransferError as exc:
            return PanelTransferStartResponse(ok=False, error=str(exc))
        await audit.record(
            actor_id=actor.user_id,
            actor_username=actor.username,
            action="user.transfer_panel_admin",
            target_type="user",
            target_id=payload.user_id,
            detail={
                "job_id": job.id,
                "panel_code": payload.panel_code,
                "source_admin": job.source_admin,
                "target_admin": job.target_admin,
            },
            ip=actor.ip,
        )
        return PanelTransferStartResponse(job_id=job.id, message="انتقال شروع شد.")

    return await guard.run(payload, request, PanelTransferStartResponse, handle)


@router.post("/panel/users/transfer/status", response_model=PanelTransferStatusResponse)
async def transfer_status(payload: PanelTransferStatusRequest, request: Request) -> PanelTransferStatusResponse:
    async def handle(_: PanelActor) -> PanelTransferStatusResponse:
        job = admin_transfer.get_job(payload.job_id)
        if job is None:
            return PanelTransferStatusResponse(ok=False, error="این عملیات انتقال پیدا نشد یا منقضی شده است.")
        finished = job.state != "running"
        return PanelTransferStatusResponse(
            state=job.state,
            phase=job.phase,
            total=job.total,
            processed=job.processed,
            skipped_inactive=job.skipped_inactive,
            remaining_active_on_source=job.remaining_active_on_source,
            counts=job.counts(),
            source_admin=job.source_admin,
            target_admin=job.target_admin,
            panel_name=job.panel_name,
            job_error=job.error,
            rows=[
                PanelTransferResultRow(
                    username=row.username,
                    panel_user_id=row.panel_user_id,
                    result=row.result,
                    reason=row.reason,
                    service_code=row.service_code,
                )
                for row in job.rows
            ]
            if finished
            else [],
        )

    return await guard.run(payload, request, PanelTransferStatusResponse, handle)
