"""The TRC20 rename touches only plain USDT, in every state of an invoice, and can be reversed."""

from __future__ import annotations

import importlib.util
from pathlib import Path

import sqlalchemy as sa
from alembic.operations import Operations
from alembic.runtime.migration import MigrationContext

_FILE = Path(__file__).resolve().parents[3] / "app/db/migrations/versions/c7e1a4b90d52_rename_usdt_to_usdt_trc20.py"
_BEFORE = ["TRX", "USDT", "USDT-BEP20", "USDT-TON"]
_AFTER = ["TRX", "USDT-BEP20", "USDT-TON", "USDT-TRC20"]


def _run(engine: sa.Engine, direction: str) -> None:
    spec = importlib.util.spec_from_file_location("migration", _FILE)
    assert spec and spec.loader
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    with engine.begin() as conn, Operations.context(MigrationContext.configure(conn)):
        getattr(module, direction)()


def _names(engine: sa.Engine) -> tuple[list[str], list[str], int]:
    with engine.connect() as conn:
        return (
            sorted(conn.scalars(sa.text("SELECT type FROM wallets"))),
            sorted(set(conn.scalars(sa.text("SELECT arz FROM cryptopayments WHERE arz IS NOT NULL")))),
            conn.scalar(sa.text("SELECT COUNT(*) FROM cryptopayments")),
        )


def test_upgrade_downgrade(tmp_path) -> None:
    engine = sa.create_engine(f"sqlite:///{tmp_path / 'm.db'}")
    with engine.begin() as conn:
        conn.execute(sa.text("CREATE TABLE wallets (id INTEGER PRIMARY KEY, type TEXT)"))
        conn.execute(sa.text("CREATE TABLE cryptopayments (order_id INTEGER PRIMARY KEY, status TEXT, arz TEXT)"))
        conn.execute(sa.text("INSERT INTO wallets (type) VALUES (:n)"), [{"n": n} for n in _BEFORE])
        rows = [{"s": s, "n": n} for s in ("Pending", "Paid", "Expired") for n in (*_BEFORE, None)]
        conn.execute(sa.text("INSERT INTO cryptopayments (status, arz) VALUES (:s, :n)"), rows)

    _run(engine, "upgrade")
    _run(engine, "upgrade")
    assert _names(engine) == (_AFTER, _AFTER, 15)
    _run(engine, "downgrade")
    assert _names(engine) == (_BEFORE, _BEFORE, 15)
