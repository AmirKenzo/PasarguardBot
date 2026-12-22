"""add the renewal alert columns of bot resellers

Revision ID: d6a3f9c1e7b5
Revises: a5f2c8e1d4b7
Create Date: 2026-12-22 00:00:00.000000

"""

from __future__ import annotations

from collections.abc import Sequence

import sqlalchemy as sa
from alembic import op

# revision identifiers, used by Alembic.
revision: str = "d6a3f9c1e7b5"
down_revision: str | None = "a5f2c8e1d4b7"
branch_labels: str | Sequence[str] | None = None
depends_on: str | Sequence[str] | None = None


def _columns() -> list[tuple[str, sa.Column]]:
    return [
        ("bot_resellers", sa.Column("renew_alerts", sa.Boolean(), nullable=False, server_default=sa.true())),
        ("bot_resellers", sa.Column("renew_checked_day", sa.String(10), nullable=True)),
        ("bot_reseller_users", sa.Column("renew_alerted", sa.String(64), nullable=True)),
    ]


def _has_column(table: str, column: str) -> bool | None:
    """None when the table itself does not exist yet."""
    inspector = sa.inspect(op.get_bind())
    if table not in inspector.get_table_names():
        return None
    return any(found["name"] == column for found in inspector.get_columns(table))


def upgrade() -> None:
    for table, column in _columns():
        if _has_column(table, column.name) is False:
            op.add_column(table, column)


def downgrade() -> None:
    for table, column in reversed(_columns()):
        if _has_column(table, column.name):
            op.drop_column(table, column.name)
