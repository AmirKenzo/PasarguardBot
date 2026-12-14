"""The English button label migration adds one nullable column and removes it again on SQLite."""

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
    / "c4d7e2a9f1b6_keyboard_buttons_text_en.py"
)


def _run(engine: sa.Engine, direction: str) -> None:
    spec = importlib.util.spec_from_file_location("keyboard_text_en_migration", _MIGRATION)
    assert spec and spec.loader
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    with engine.begin() as conn, Operations.context(MigrationContext.configure(conn)):
        getattr(module, direction)()


@pytest.fixture
def engine(tmp_path):
    engine = sa.create_engine(f"sqlite:///{tmp_path / 'old.db'}")
    with engine.begin() as conn:
        conn.execute(sa.text("CREATE TABLE keyboard_buttons (id INTEGER PRIMARY KEY, button_text TEXT NOT NULL)"))
        conn.execute(sa.text("INSERT INTO keyboard_buttons (id, button_text) VALUES (1, 'خرید')"))
    yield engine
    engine.dispose()


def _columns(engine: sa.Engine) -> set[str]:
    return {column["name"] for column in sa.inspect(engine).get_columns("keyboard_buttons")}


def test_upgrade_and_downgrade_keep_the_existing_label(engine: sa.Engine) -> None:
    _run(engine, "upgrade")
    _run(engine, "upgrade")
    with engine.connect() as conn:
        assert conn.execute(sa.text("SELECT button_text, button_text_en FROM keyboard_buttons")).one() == ("خرید", None)

    _run(engine, "downgrade")
    _run(engine, "downgrade")
    assert _columns(engine) == {"id", "button_text"}


def test_missing_table_is_left_alone(tmp_path) -> None:
    engine = sa.create_engine(f"sqlite:///{tmp_path / 'empty.db'}")
    _run(engine, "upgrade")
    assert sa.inspect(engine).get_table_names() == []
    engine.dispose()
