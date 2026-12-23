"""store the Tron USDT wallet and invoices as USDT-TRC20

Revision ID: c7e1a4b90d52
Revises: d6a3f9c1e7b5
Create Date: 2026-12-23 00:00:00.000000

"""

from __future__ import annotations

from collections.abc import Sequence

import sqlalchemy as sa
from alembic import op

# revision identifiers, used by Alembic.
revision: str = "c7e1a4b90d52"
down_revision: str | None = "d6a3f9c1e7b5"
branch_labels: str | Sequence[str] | None = None
depends_on: str | Sequence[str] | None = None


def _rename(old: str, new: str) -> None:
    for table, column in (("wallets", "type"), ("cryptopayments", "arz")):
        op.execute(
            sa.text(f"UPDATE {table} SET {column} = :new WHERE UPPER(TRIM({column})) = :old").bindparams(
                old=old, new=new
            )
        )


def upgrade() -> None:
    _rename("USDT", "USDT-TRC20")


def downgrade() -> None:
    _rename("USDT-TRC20", "USDT")
