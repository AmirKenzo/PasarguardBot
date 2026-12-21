"""The wallet ledger migration creates its table and indexes, runs twice safely, and drops cleanly."""

from __future__ import annotations

import importlib.util
from pathlib import Path

import pytest
import sqlalchemy as sa
from alembic.operations import Operations
from alembic.runtime.migration import MigrationContext

_MIGRATION = (
    Path(__file__).resolve().parents[3]
    / "app"
    / "db"
    / "migrations"
    / "versions"
    / "a5f2c8e1d4b7_add_wallet_ledger_table.py"
)


def _run(engine: sa.Engine, direction: str) -> None:
    spec = importlib.util.spec_from_file_location("wallet_ledger_migration", _MIGRATION)
    assert spec and spec.loader
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    with engine.begin() as conn, Operations.context(MigrationContext.configure(conn)):
        getattr(module, direction)()


@pytest.fixture
def engine(tmp_path):
    engine = sa.create_engine(f"sqlite:///{tmp_path / 'old.db'}")
    yield engine
    engine.dispose()


def test_upgrade_twice_then_downgrade_twice(engine: sa.Engine) -> None:
    _run(engine, "upgrade")
    _run(engine, "upgrade")
    inspector = sa.inspect(engine)
    assert "wallet_ledger" in inspector.get_table_names()
    assert {ix["name"] for ix in inspector.get_indexes("wallet_ledger")} == {
        "ix_wallet_ledger_user_created",
        "ix_wallet_ledger_reason",
    }

    _run(engine, "downgrade")
    _run(engine, "downgrade")
    assert "wallet_ledger" not in sa.inspect(engine).get_table_names()
