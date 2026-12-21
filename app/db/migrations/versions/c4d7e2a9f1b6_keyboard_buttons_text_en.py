"""add the English label of keyboard buttons

Revision ID: c4d7e2a9f1b6
Revises: b8e4d1f6c2a9
Create Date: 2026-12-14 00:00:00.000000

"""

from __future__ import annotations

from collections.abc import Sequence

import sqlalchemy as sa
from alembic import op

# revision identifiers, used by Alembic.
revision: str = "c4d7e2a9f1b6"
down_revision: str | None = "b8e4d1f6c2a9"
branch_labels: str | Sequence[str] | None = None
depends_on: str | Sequence[str] | None = None

TABLE = "keyboard_buttons"
COLUMN = "button_text_en"


def _has_column() -> bool | None:
    """None when the table itself does not exist yet."""
    inspector = sa.inspect(op.get_bind())
    if TABLE not in inspector.get_table_names():
        return None
    return any(column["name"] == COLUMN for column in inspector.get_columns(TABLE))


def upgrade() -> None:
    if _has_column() is False:
        op.add_column(TABLE, sa.Column(COLUMN, sa.Text(), nullable=True))


def downgrade() -> None:
    if _has_column():
        op.drop_column(TABLE, COLUMN)
