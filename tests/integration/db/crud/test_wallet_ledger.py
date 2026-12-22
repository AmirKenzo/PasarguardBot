"""Every balance change writes one wallet ledger entry in the same commit, against in-memory SQLite."""

from __future__ import annotations

import asyncio

import pytest
from sqlalchemy import select
from sqlalchemy.ext.asyncio import async_sessionmaker, create_async_engine

from app.db.base import Base
from app.db.crud import user as user_crud, wallet_ledger
from app.db.crud.wallet_ledger import Reason
from app.db.models.user import User
from app.db.models.wallet_ledger import WalletLedgerEntry


@pytest.fixture
def maker(monkeypatch):
    engine = create_async_engine("sqlite+aiosqlite:///:memory:")

    async def setup():
        async with engine.begin() as conn:
            await conn.run_sync(Base.metadata.create_all)
        made = async_sessionmaker(engine, expire_on_commit=False)
        async with made() as session:
            session.add_all([User(id=1, amount=0), User(id=2, amount=500), User(id=3, amount=0)])
            await session.commit()
        return made

    made = asyncio.run(setup())
    monkeypatch.setattr(user_crud, "Session", made)
    monkeypatch.setattr(wallet_ledger, "Session", made)
    yield made
    asyncio.run(engine.dispose())


def _entries(maker, user_id: int) -> list[WalletLedgerEntry]:
    async def read():
        async with maker() as session:
            rows = await session.execute(
                select(WalletLedgerEntry).where(WalletLedgerEntry.user_id == user_id).order_by(WalletLedgerEntry.id)
            )
            return list(rows.scalars())

    return asyncio.run(read())


def test_top_up_and_spend_are_recorded_with_reason_and_balance(maker) -> None:
    asyncio.run(user_crud.update_Money(1, 300, reason=Reason.TOPUP_CARD, ref_type="transaction", ref_id=7))
    asyncio.run(user_crud.debit_Money_if_sufficient(1, 120, reason=Reason.PURCHASE, ref_type="service", ref_id="ab12"))

    rows = _entries(maker, 1)
    assert [(r.delta, r.balance_after, r.reason, r.ref_type, r.ref_id) for r in rows] == [
        (300, 300, "topup_card", "transaction", "7"),
        (-120, 180, "purchase", "service", "ab12"),
    ]


def test_refused_debit_writes_nothing(maker) -> None:
    assert asyncio.run(user_crud.debit_Money_if_sufficient(1, 50, reason=Reason.PURCHASE)) is None
    assert _entries(maker, 1) == []


def test_missing_reason_is_marked_unspecified(maker) -> None:
    asyncio.run(user_crud.update_Money(2, -100))
    (row,) = _entries(maker, 2)
    assert (row.delta, row.balance_after, row.reason) == (-100, 400, "unspecified")


def test_bulk_credit_writes_one_entry_per_wallet(maker) -> None:
    updated = asyncio.run(user_crud.UserCRUD().add_balance_bulk(50, [1, 2, 2, 99], actor_id=9))
    assert updated == 2
    assert [(r.delta, r.balance_after, r.reason, r.actor_id) for r in _entries(maker, 1)] == [(50, 50, "admin_bulk", 9)]
    assert [(r.delta, r.balance_after) for r in _entries(maker, 2)] == [(50, 550)]
    assert _entries(maker, 3) == []


def test_bulk_credit_to_everyone(maker) -> None:
    assert asyncio.run(user_crud.UserCRUD().add_balance_bulk(10)) == 3
    assert [(r.delta, r.balance_after) for r in _entries(maker, 3)] == [(10, 10)]


def test_history_pages_newest_first(maker) -> None:
    for amount in (10, 20, 30):
        asyncio.run(user_crud.update_Money(1, amount, reason=Reason.GIFT_CODE))
    rows, total = asyncio.run(wallet_ledger.list_for_user(1, page=1, limit=2))
    assert total == 3
    assert [r.delta for r in rows] == [30, 20]
    rows, _ = asyncio.run(wallet_ledger.list_for_user(1, page=2, limit=2))
    assert [r.delta for r in rows] == [10]


@pytest.mark.parametrize(
    ("kind", "deltas"),
    [("all", [-30, 50, -20, 100]), ("in", [50, 100]), ("out", [-30, -20]), ("admin", [-30, 50])],
)
def test_history_filters_by_kind(maker, kind, deltas) -> None:
    async def run():
        await user_crud.update_Money(1, 100, reason=Reason.TOPUP_CARD)
        await user_crud.update_Money(1, -20, reason=Reason.PURCHASE)
        await user_crud.UserCRUD().add_balance_bulk(50, [1])
        await user_crud.update_Money(1, -30, reason=Reason.ADMIN_ADJUST, actor_id=9)
        await user_crud.update_Money(2, 70, reason=Reason.TOPUP_CARD)
        return await wallet_ledger.list_for_user(1, kind=kind)

    rows, total = asyncio.run(run())
    assert total == len(deltas)
    assert [r.delta for r in rows] == deltas


def test_admin_typed_id_is_stored_as_the_loaded_user_id(maker) -> None:
    # The admin add/remove flow passes the text the admin typed, not an int.
    asyncio.run(user_crud.update_Money("2", 100, reason=Reason.ADMIN_ADJUST, actor_id=9))
    (row,) = _entries(maker, 2)
    assert (row.user_id, row.delta, row.balance_after) == (2, 100, 600)


def test_credit_and_record_fills_the_balance_after(maker) -> None:
    async def run():
        async with maker() as session:
            balance = await wallet_ledger.credit_and_record(session, user_id=2, delta=250, reason=Reason.REFERRAL)
            await session.commit()
            return balance

    assert asyncio.run(run()) == 750
    assert [(r.delta, r.balance_after, r.reason) for r in _entries(maker, 2)] == [(250, 750, "referral")]


def test_credit_and_record_skips_a_missing_user(maker) -> None:
    async def run():
        async with maker() as session:
            balance = await wallet_ledger.credit_and_record(session, user_id=99, delta=250, reason=Reason.REFERRAL)
            await session.commit()
            return balance

    assert asyncio.run(run()) is None
    assert _entries(maker, 99) == []
