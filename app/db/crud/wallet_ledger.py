"""Wallet ledger: every change to ``user.amount`` with its reason (see ``WalletLedgerEntry``).

Writers call :func:`add_entry` with the session that changes the balance, before it commits,
so the entry and the new balance are saved together or not at all.
"""

from __future__ import annotations

import time
from typing import Any

from sqlalchemy import func, select
from sqlalchemy.ext.asyncio import AsyncSession

from app.db.base import AsyncSessionLocal as Session
from app.db.models.wallet_ledger import WalletLedgerEntry


class Reason:
    """Known ``reason`` values. Money in: top-ups, refunds, rewards, admin credit. Money out: spends."""

    TOPUP_CARD = "topup_card"
    TOPUP_CRYPTO = "topup_crypto"
    TOPUP_GATEWAY = "topup_gateway"
    TOPUP_TONPAYS = "topup_tonpays"
    TOPUP_STARS = "topup_stars"
    PURCHASE = "purchase"
    RENEW = "renew"
    EXTRA_VOLUME = "extra_volume"
    EXTRA_TIME = "extra_time"
    RESELLER_PURCHASE = "reseller_purchase"
    RESELLER_ADDON = "reseller_addon"
    RESELLER_BILLING = "reseller_billing"
    RESELLER_RENEW = "reseller_renew"
    REFUND = "refund"
    REFERRAL = "referral"
    GIFT_CODE = "gift_code"
    GAME_PRIZE = "game_prize"
    ADMIN_ADJUST = "admin_adjust"
    ADMIN_BULK = "admin_bulk"
    UNSPECIFIED = "unspecified"


def add_entry(
    session: AsyncSession,
    *,
    user_id: int,
    delta: int,
    balance_after: int | None,
    reason: str,
    ref_type: str | None = None,
    ref_id: Any = None,
    actor_id: int | None = None,
    note: str | None = None,
) -> None:
    """Stage one ledger entry on ``session``; it is saved when the caller commits. A zero delta is skipped."""
    delta = int(delta or 0)
    if delta == 0:
        return
    session.add(
        WalletLedgerEntry(
            user_id=int(user_id),
            delta=delta,
            balance_after=int(balance_after) if balance_after is not None else None,
            reason=(reason or Reason.UNSPECIFIED)[:32],
            ref_type=(ref_type or None) and str(ref_type)[:32],
            ref_id=str(ref_id)[:64] if ref_id is not None else None,
            actor_id=int(actor_id) if actor_id is not None else None,
            note=(note or None) and str(note)[:255],
            created_at=int(time.time()),
        )
    )


async def list_for_user(user_id: int, *, page: int = 1, limit: int = 20) -> tuple[list[WalletLedgerEntry], int]:
    """One page of a user's ledger, newest first, and the total count."""
    offset = (max(1, page) - 1) * limit
    async with Session() as session:
        where = WalletLedgerEntry.user_id == int(user_id)
        total = int(
            (await session.execute(select(func.count()).select_from(WalletLedgerEntry).where(where))).scalar() or 0
        )
        rows = (
            (
                await session.execute(
                    select(WalletLedgerEntry)
                    .where(where)
                    .order_by(WalletLedgerEntry.id.desc())
                    .limit(limit)
                    .offset(offset)
                )
            )
            .scalars()
            .all()
        )
    return list(rows), total
