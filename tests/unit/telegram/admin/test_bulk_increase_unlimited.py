"""A bulk increase leaves unlimited services unlimited, in the panel and in the DB."""

from __future__ import annotations

from types import SimpleNamespace

import pytest

from app.telegram.admin.bulk_increase import callbacks

DAY = 86400
GB = 1024**3
PANEL = SimpleNamespace(code=1, name="p1", base_url="https://panel.example", cookie="t")


def _service(code: int, expire: int | None, size: int) -> SimpleNamespace:
    return SimpleNamespace(
        code=code, id=code, username=f"u{code}", panel_userid=code, expiration_time=expire, package_size=size
    )


SERVICES = [_service(1, None, 0), _service(2, 5000 * DAY, 10 * GB), _service(3, 5000 * DAY, 0)]


@pytest.fixture
def seen(monkeypatch):
    calls = SimpleNamespace(panel={}, db={})

    class FakeAPI:
        def __init__(self, base_url: str) -> None:
            pass

        async def bulk_modify_users_datalimit(self, *args, **kwargs):
            pass

        async def bulk_modify_users_expire(self, *args, **kwargs):
            pass

        async def get_user_by_id(self, *, user_id, token):
            service = SERVICES[user_id - 1]
            return SimpleNamespace(expire=service.expiration_time, data_limit=service.package_size)

        async def modify_user_by_id(self, *, user_id, user, token):
            calls.panel[user_id] = user.model_dump(exclude_none=True)

        async def close(self):
            pass

    async def bulk_update(self, updates):
        calls.db.update(updates)
        return len(updates), len(updates)

    async def update(self, code, **fields):
        calls.db[code] = fields
        return True, ""

    monkeypatch.setattr(callbacks, "PasarguardAPI", FakeAPI)
    monkeypatch.setattr(callbacks.ServiceCRUD, "bulk_update_services", bulk_update)
    monkeypatch.setattr(callbacks.ServiceCRUD, "update_service", update)
    return calls


def _state() -> dict:
    return {
        "current_panel": "",
        "success": 0,
        "failed": 0,
        "skipped": 0,
        "processed": 0,
        "total_volume_added": 0,
        "total_time_added": 0,
        "affected_users": set(),
        "last_edit_at": float("inf"),
    }


EXPECTED = {
    2: {"package_size": 11 * GB, "expiration_time": 5002 * DAY},
    3: {"expiration_time": 5002 * DAY},
}


async def test_bulk_mode(seen, monkeypatch):
    async def quiet(*args, **kwargs):
        pass

    monkeypatch.setattr(callbacks, "_maybe_update_progress", quiet)
    issues: list[str] = []
    await callbacks._process_panel_with_bulk(None, PANEL, SERVICES, {"admin_id": 1}, GB, 2, _state(), issues)
    assert issues == []
    assert seen.db == EXPECTED


async def test_manual_mode(seen, monkeypatch):
    async def quiet(*args, **kwargs):
        pass

    monkeypatch.setattr(callbacks, "_maybe_update_progress", quiet)
    issues: list[str] = []
    state = _state()
    await callbacks._process_panel_manually(None, PANEL, SERVICES, GB, 2, state, issues)
    assert issues == []
    assert seen.db == EXPECTED
    assert set(seen.panel) == {2, 3}
    assert "data_limit" not in seen.panel[3]
    assert (state["success"], state["skipped"]) == (2, 1)
