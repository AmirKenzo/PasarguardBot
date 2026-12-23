"""An auto-card invoice is marked as paid and credited in one transaction."""

from __future__ import annotations

import pytest
from sqlalchemy import event, func, select
from sqlalchemy.ext.asyncio import async_sessionmaker, create_async_engine

from app.db.base import Base
from app.db.crud import auto_card
from app.db.models.auto_card import AutoCard
from app.db.models.transaction import Transaction
from app.db.models.user import User
from app.db.models.wallet_ledger import WalletLedgerEntry

AMOUNT = 1_000_123


@pytest.fixture
async def maker(monkeypatch, tmp_path):
    engine = create_async_engine(f"sqlite+aiosqlite:///{tmp_path / 'cards.db'}")
    async with engine.begin() as conn:
        await conn.run_sync(Base.metadata.create_all)
    made = async_sessionmaker(engine, expire_on_commit=False)
    async with made() as session:
        session.add_all(
            [
                User(id=1, amount=500),
                AutoCard(code=77777, time=1, amount=AMOUNT, first_amount=100_000, id=1, status=False),
            ]
        )
        await session.commit()
    monkeypatch.setattr(auto_card, "GetDB", made)

    def set_id(mapper, connection, row):
        row.id = 1  # SQLite does not number a BIGINT primary key by itself

    event.listen(Transaction, "before_insert", set_id)
    yield made
    event.remove(Transaction, "before_insert", set_id)
    await engine.dispose()


async def _snapshot(maker) -> tuple:
    async with maker() as session:
        balance = await session.scalar(select(User.amount).where(User.id == 1))
        paid = await session.scalar(select(AutoCard.status))
        ledger = await session.scalar(select(func.count()).select_from(WalletLedgerEntry))
        transactions = await session.scalar(select(func.count()).select_from(Transaction))
    return balance, bool(paid), ledger, transactions


async def test_credit_is_given_once_with_bonus(maker):
    crud = auto_card.CRUDAutoCard()
    invoice, bonus, balance = await crud.credit_by_amount(AMOUNT, bonus_enabled=True, bonus_percent=10)
    assert (invoice.code, bonus, balance) == (77777, 10_000, 110_500)
    assert await crud.credit_by_amount(AMOUNT) is None
    assert await _snapshot(maker) == (110_500, True, 1, 1)


async def test_a_failed_credit_leaves_the_invoice_pending(maker, monkeypatch):
    crud = auto_card.CRUDAutoCard()

    async def broken(*args, **kwargs):
        raise RuntimeError("db down")

    with monkeypatch.context() as patch:
        patch.setattr(auto_card, "credit_and_record", broken)
        with pytest.raises(RuntimeError):
            await crud.credit_by_amount(AMOUNT)
    assert await _snapshot(maker) == (500, False, 0, 0)

    assert await crud.credit_by_amount(AMOUNT) is not None
    assert await _snapshot(maker) == (100_500, True, 1, 1)
