"""Free trial claim: one trial per account, nothing locked during panel calls, no reuse of old panel users."""

import asyncio
import re
import time
from types import SimpleNamespace
from unittest.mock import AsyncMock

import httpx
import pytest
from sqlalchemy import func, select, update
from sqlalchemy.ext.asyncio import async_sessionmaker, create_async_engine

from app.db.models.services import Service
from app.db.models.user import User
from app.services.panels import free_trial as trial

USER = 700
OTHER = 701
PANEL = SimpleNamespace(code=1, name="Demo", base_url="https://invalid.example")
DOWN = SimpleNamespace(code=2, name="Down", base_url="https://down.example")


def _conflict() -> httpx.HTTPStatusError:
    request = httpx.Request("POST", "https://invalid.example/api/user")
    return httpx.HTTPStatusError("409", request=request, response=httpx.Response(409, request=request))


class FakePanels:
    """Panel users by (panel code, username). Panel 2 is down: every call to it fails."""

    def __init__(self) -> None:
        self.users: dict[tuple[int, str], SimpleNamespace] = {}
        self.calls: list[tuple[str, int]] = []
        self.removed: list[int] = []
        self.next_id = 1
        self.during_create = None  # optional hook run inside create

    def _check(self, op: str, panel) -> None:
        self.calls.append((op, int(panel.code)))
        if int(panel.code) == DOWN.code:
            raise httpx.ConnectError("panel down")

    def put(self, panel, username: str, **fields) -> SimpleNamespace:
        user = SimpleNamespace(
            id=self.next_id,
            username=username,
            status="active",
            used_traffic=0,
            subscription_url=f"/sub/{username}",
            **fields,
        )
        self.next_id += 1
        self.users[(int(panel.code), username)] = user
        return user

    async def create(self, panel, payload):
        self._check("create", panel)
        if self.during_create:
            await self.during_create()
        await asyncio.sleep(0.02)
        if (int(panel.code), payload.username) in self.users:
            raise _conflict()
        return self.put(
            panel, payload.username, note=payload.note, data_limit=payload.data_limit, expire=payload.expire
        )

    async def find(self, panel, username):
        self._check("find", panel)
        return self.users.get((int(panel.code), username))

    async def remove(self, panel, user_id):
        self._check("remove", panel)
        self.removed.append(user_id)
        self.users = {k: v for k, v in self.users.items() if v.id != user_id}


@pytest.fixture
async def env(tmp_path, monkeypatch):
    # A file database gives each session its own connection, like MySQL.
    engine = create_async_engine(f"sqlite+aiosqlite:///{tmp_path / 'trial.db'}")
    async with engine.begin() as connection:
        await connection.run_sync(User.__table__.create)
        await connection.run_sync(Service.__table__.create)
    sessions = async_sessionmaker(engine, expire_on_commit=False)
    async with sessions() as session:
        session.add_all([User(id=USER, tested=False), User(id=OTHER, tested=False, amount=0)])
        await session.commit()
    panels = FakePanels()
    monkeypatch.setattr(trial, "Session", sessions)
    monkeypatch.setattr(trial, "options", AsyncMock(return_value=trial.TrialOptions("eligible", [DOWN, PANEL], False)))
    monkeypatch.setattr(trial, "panel_test_volume_gb", lambda p: 1)
    monkeypatch.setattr(trial, "panel_test_duration_days", lambda p: 1)
    monkeypatch.setattr(
        trial, "fetch_panel_groups_with_auth", AsyncMock(return_value=SimpleNamespace(groups=[SimpleNamespace(id=1)]))
    )
    monkeypatch.setattr(trial, "panel_default_group_ids", lambda p: [1])
    monkeypatch.setattr(trial.panel_api, "create_user", AsyncMock(side_effect=panels.create))
    monkeypatch.setattr(trial.panel_api, "remove_user", AsyncMock(side_effect=panels.remove))
    monkeypatch.setattr(trial, "_find_panel_user", panels.find)
    yield sessions, panels
    await engine.dispose()


async def state(sessions) -> tuple[bool, int]:
    async with sessions() as session:
        user = await session.get(User, USER)
        count = await session.scalar(select(func.count()).select_from(Service))
        return bool(user.tested), int(count)


async def test_claim_uses_the_old_test_code_name_and_saves_the_service(env):
    sessions, _panels = env
    result = await trial.claim(USER, PANEL.code)
    assert re.fullmatch(r"test_\d+", result.username)
    assert result.username == f"test_{result.code}"
    assert result.subscription_url == f"https://invalid.example/sub/{result.username}"
    assert await state(sessions) == (True, 1)


async def test_concurrent_claims_create_one_trial(env):
    sessions, panels = env
    results = await asyncio.gather(trial.claim(USER, PANEL.code), trial.claim(USER, PANEL.code), return_exceptions=True)
    assert sum(isinstance(r, trial.TrialResult) for r in results) == 1
    assert sum(isinstance(r, trial.TrialRefused) for r in results) == 1
    assert [c for c in panels.calls if c[0] == "create"] == [("create", PANEL.code)]
    assert await state(sessions) == (True, 1)


async def test_an_offline_panel_does_not_block_trials_on_another(env):
    sessions, panels = env
    await trial.claim(USER, PANEL.code)
    assert all(code == PANEL.code for _op, code in panels.calls)
    assert await state(sessions) == (True, 1)


async def test_no_database_lock_is_held_while_the_panel_is_called(env):
    sessions, panels = env

    async def write_elsewhere():
        # Fails with "database is locked" if claim() kept a write transaction open.
        async with sessions() as session:
            await session.execute(update(User).where(User.id == OTHER).values(amount=5))
            await session.commit()

    panels.during_create = write_elsewhere
    await asyncio.wait_for(trial.claim(USER, PANEL.code), timeout=3)
    async with sessions() as session:
        assert (await session.get(User, OTHER)).amount == 5


async def test_failed_creation_releases_the_trial(env, monkeypatch):
    sessions, panels = env
    monkeypatch.setattr(trial.panel_api, "create_user", AsyncMock(side_effect=RuntimeError("panel failed")))
    with pytest.raises(RuntimeError):
        await trial.claim(USER, PANEL.code)
    assert await state(sessions) == (False, 0)
    monkeypatch.setattr(trial.panel_api, "create_user", AsyncMock(side_effect=panels.create))
    await trial.claim(USER, PANEL.code)
    assert await state(sessions) == (True, 1)


async def test_lost_response_adopts_the_user_this_claim_just_made(env, monkeypatch):
    sessions, panels = env

    async def lost(panel, payload):
        await panels.create(panel, payload)
        raise httpx.ReadTimeout("response lost")

    monkeypatch.setattr(trial.panel_api, "create_user", AsyncMock(side_effect=lost))
    result = await trial.claim(USER, PANEL.code)
    assert (PANEL.code, result.username) in panels.users
    assert panels.removed == []
    assert await state(sessions) == (True, 1)


@pytest.mark.parametrize(
    "stale",
    [
        {"used_traffic": 123},  # an old trial that was used
        {"expire_shift": -2 * 86400},  # an old trial that has ended
        {"note": "999\ntest"},  # someone else's
    ],
)
async def test_lost_response_never_hands_out_an_old_leftover_user(env, monkeypatch, stale):
    sessions, panels = env

    async def lost_with_leftover(panel, payload):
        panels.calls.append(("create", int(panel.code)))
        leftover = panels.put(
            panel,
            payload.username,
            note=stale.get("note", payload.note),
            data_limit=payload.data_limit,
            expire=int(payload.expire) + stale.get("expire_shift", 0),
        )
        leftover.used_traffic = stale.get("used_traffic", 0)
        raise httpx.ReadTimeout("response lost")

    monkeypatch.setattr(trial.panel_api, "create_user", AsyncMock(side_effect=lost_with_leftover))
    with pytest.raises(httpx.ReadTimeout):
        await trial.claim(USER, PANEL.code)
    assert await state(sessions) == (False, 0)


async def test_lookup_failure_after_a_failed_create_releases_the_trial(env, monkeypatch):
    sessions, _panels = env
    monkeypatch.setattr(trial.panel_api, "create_user", AsyncMock(side_effect=httpx.ReadTimeout("lost")))

    async def lookup_down(panel, username):
        raise httpx.ConnectError("down")

    monkeypatch.setattr(trial, "_find_panel_user", lookup_down)
    with pytest.raises(httpx.ReadTimeout):
        await trial.claim(USER, PANEL.code)
    assert await state(sessions) == (False, 0)


async def test_name_taken_on_the_panel_picks_another_code(env, monkeypatch):
    sessions, panels = env
    codes = iter([11111, 22222])
    monkeypatch.setattr(trial, "randbelow", lambda _n: next(codes) - 10000)
    panels.put(PANEL, "test_11111", note="1\ntest", data_limit=1, expire=int(time.time()))
    result = await trial.claim(USER, PANEL.code)
    assert result.username == "test_22222"
    assert await state(sessions) == (True, 1)


async def test_missing_link_removes_the_panel_user_and_releases(env, monkeypatch):
    sessions, panels = env
    monkeypatch.setattr(trial.panel_api, "subscription_url", lambda panel, user: "")
    with pytest.raises(trial.TrialRefused):
        await trial.claim(USER, PANEL.code)
    assert len(panels.removed) == 1
    assert await state(sessions) == (False, 0)


async def test_reset_trial_gets_a_new_panel_user(env):
    sessions, _panels = env
    first = await trial.claim(USER, PANEL.code)
    async with sessions() as session:
        await session.execute(update(User).where(User.id == USER).values(tested=False))  # an admin reset
        await session.commit()
    second = await trial.claim(USER, PANEL.code)
    assert second.username != first.username
    assert await state(sessions) == (True, 2)
