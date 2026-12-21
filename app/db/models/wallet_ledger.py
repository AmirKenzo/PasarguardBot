from sqlalchemy import BigInteger, Index, Integer, String
from sqlalchemy.orm import Mapped, mapped_column

from app.db.base import Base


class WalletLedgerEntry(Base):
    """One change to a user's wallet balance (``user.amount``), with why it happened.

    Written in the same transaction as the balance change, so the ledger and the balance
    cannot disagree. ``delta`` is signed toman: positive adds to the balance, negative spends it.
    ``ref_type``/``ref_id`` point at what caused it (a service code, a payment id, ...).
    """

    __tablename__ = "wallet_ledger"
    __table_args__ = (
        Index("ix_wallet_ledger_user_created", "user_id", "created_at"),
        Index("ix_wallet_ledger_reason", "reason"),
    )

    id: Mapped[int] = mapped_column(Integer, primary_key=True, autoincrement=True)
    user_id: Mapped[int] = mapped_column(BigInteger, nullable=False)
    delta: Mapped[int] = mapped_column(BigInteger, nullable=False)
    balance_after: Mapped[int | None] = mapped_column(BigInteger, nullable=True)
    reason: Mapped[str] = mapped_column(String(32), nullable=False)
    ref_type: Mapped[str | None] = mapped_column(String(32), nullable=True)
    ref_id: Mapped[str | None] = mapped_column(String(64), nullable=True)
    actor_id: Mapped[int | None] = mapped_column(BigInteger, nullable=True)
    note: Mapped[str | None] = mapped_column(String(255), nullable=True)
    created_at: Mapped[int] = mapped_column(BigInteger, nullable=False)

    def __repr__(self):
        return f"<WalletLedgerEntry(id={self.id}, user_id={self.user_id}, delta={self.delta}, reason='{self.reason}')>"
