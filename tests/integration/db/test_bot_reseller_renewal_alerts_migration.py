"""The renewal alert migration adds its columns to existing bot resellers, and is safe to run twice."""

from __future__ import annotations

import importlib.util
from pathlib import Path

import sqlalchemy as sa
from alembic.operations import Operations
from alembic.runtime.migration import MigrationContext

_VERSIONS = Path(__file__).resolve().parents[3] / "app" / "db" / "migrations" / "versions"
_NEW = {"bot_resellers": {"renew_alerts", "renew_checked_day"}, "bot_reseller_users": {"renew_alerted"}}


def _run(engine: sa.Engine, filename: str, direction: str) -> None:
    spec = importlib.util.spec_from_file_location("migration", _VERSIONS / filename)
    assert spec and spec.loader
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    with engine.begin() as conn, Operations.context(MigrationContext.configure(conn)):
        getattr(module, direction)()


def _added(engine: sa.Engine) -> dict[str, set[str]]:
    inspector = sa.inspect(engine)
    return {table: names & {c["name"] for c in inspector.get_columns(table)} for table, names in _NEW.items()}


def test_upgrade_downgrade(tmp_path) -> None:
    engine = sa.create_engine(f"sqlite:///{tmp_path / 'm.db'}")
    filename = "d6a3f9c1e7b5_add_bot_reseller_renewal_alerts.py"
    _run(engine, filename, "upgrade")  # no tables yet: nothing to do
    _run(engine, "b8e4d1f6c2a9_add_bot_resellers.py", "upgrade")
    with engine.begin() as conn:
        conn.execute(
            sa.text(
                "INSERT INTO bot_resellers (telegram_id, status, username_prefix, carry, created_at)"
                " VALUES (1, 'active', 'x', 0, 1)"
            )
        )
    _run(engine, filename, "upgrade")
    _run(engine, filename, "upgrade")
    assert _added(engine) == _NEW
    with engine.connect() as conn:
        assert conn.execute(sa.text("SELECT renew_alerts FROM bot_resellers")).scalar() == 1
    _run(engine, filename, "downgrade")
    assert not any(_added(engine).values())
