"""Renewal alert: one daily message per reseller, each user named once per stage, reset by a renewal."""

from datetime import datetime
from types import SimpleNamespace

import pytest
from sqlalchemy import update
from sqlalchemy.ext.asyncio import async_sessionmaker, create_async_engine

from app.db.base import Base
from app.db.crud import bot_reseller as crud_module
from app.db.models.bot_reseller import BotReseller, BotResellerUser
from app.i18n import use_language
from app.jobs.reseller import bot_renewal_alert as job
from app.services.bot_reseller import renewals

GB = 1024**3
DAY = 86400
TEN = int(datetime(2026, 12, 22, 10, 5, tzinfo=job.IRAN).timestamp())
NAMES = ["fine", "low_days", "low_data", "ended", "paused"]


def panel_user(username, *, status="active", days=20, used=1, limit=20):
    return SimpleNamespace(
        username=username,
        status=status,
        expire=TEN + days * DAY + 3600 if days is not None else None,
        used_traffic=int(used * GB),
        data_limit=int(limit * GB),
    )


@pytest.fixture
async def world(monkeypatch):
    engine = create_async_engine("sqlite+aiosqlite:///:memory:")
    async with engine.begin() as conn:
        await conn.run_sync(
            lambda c: Base.metadata.create_all(c, tables=[BotReseller.__table__, BotResellerUser.__table__])
        )
    session = async_sessionmaker(engine, expire_on_commit=False)
    monkeypatch.setattr(crud_module, "Session", session)
    async with session() as s:
        s.add(BotReseller(id=1, telegram_id=77, username_prefix="x", created_at=1))
        for i, name in enumerate(NAMES, 1):
            s.add(
                BotResellerUser(
                    id=i,
                    reseller_id=1,
                    service_id=1,
                    panel_code=1,
                    panel_user_id=i,
                    username=name,
                    display_name=name,
                    disabled_by="reseller" if name == "paused" else None,
                    created_at=1,
                )
            )
        await s.commit()

    w = SimpleNamespace(
        now=TEN,
        lang="en",
        sent=[],
        failed=set(),
        takes=True,
        live={
            1: panel_user("fine"),
            2: panel_user("low_days", days=2),
            3: panel_user("low_data", used=18.5),
            4: panel_user("ended", status="limited", used=20),
            5: panel_user("paused", status="disabled", days=1),
        },
    )

    async def set_reseller(**values):
        async with session() as s:
            await s.execute(update(BotReseller).values(**values))
            await s.commit()

    w.set_reseller = set_reseller

    class Panels:
        async def get_panel_by_code(self, code):
            return SimpleNamespace(code=code)

    async def fetch(panel, ids):
        return {i: u for i, u in w.live.items() if i in ids and i not in w.failed}, set(w.failed)

    async def send(telegram_id, key, *, with_panel_button=False, **values):
        if w.takes:
            w.sent.append((telegram_id, values))
        return w.takes

    async def language(user_id):
        return w.lang

    monkeypatch.setattr(job, "PanelsManager", Panels)
    monkeypatch.setattr(job.panel_api, "fetch_users", fetch)
    monkeypatch.setattr(job.notify, "notify_reseller", send)
    monkeypatch.setattr(job, "get_user_language", language)
    monkeypatch.setattr(job.time, "time", lambda: w.now)
    yield w
    await engine.dispose()


async def run(w, *, day=0, hour=10):
    w.now = TEN + day * DAY + (hour - 10) * 3600
    before = len(w.sent)
    await job.run_bot_reseller_renewal_alert()
    return w.sent[before:]


async def test_names_who_is_due_once(world):
    [(to, values)] = await run(world)
    assert to == 77 and values["count"] == 3
    # Newest user first within a stage, users who still connect before the ended ones.
    assert values["list"].splitlines() == [
        "⏳ `low_data`: 1.5 GB left",
        "⏳ `low_days`: 2 days left",
        "⛔️ `ended`: volume used up",
    ]
    assert await run(world, hour=11) == []


async def test_nothing_new_means_no_message(world):
    await run(world)
    assert await run(world, day=1) == []


async def test_written_in_the_resellers_language(world):
    world.lang = "fa"
    [(_, values)] = await run(world)
    assert "2 روز مانده" in values["list"] and "حجم تمام شده" in values["list"]


async def test_ending_is_a_new_message_and_a_renewal_starts_over(world):
    await run(world)
    world.live[2].status = "expired"
    [(_, values)] = await run(world, day=3)
    assert values["list"] == "⛔️ `low_days`: time is up"
    # Usage reset: the same terms, but no longer due, so the next time counts as new.
    world.live[3] = panel_user("low_data", used=0)
    assert await run(world, day=4) == []
    world.live[3] = panel_user("low_data", used=19)
    [(_, values)] = await run(world, day=5)
    assert values["count"] == 1 and "low_data" in values["list"]


@pytest.mark.parametrize("hour", [2, 9, 21, 23])
async def test_quiet_outside_the_day(world, hour):
    assert await run(world, hour=hour) == []


@pytest.mark.parametrize("off", [{"renew_alerts": False}, {"status": "frozen"}, {"status": "suspended"}])
async def test_switched_off_or_inactive_reseller_gets_nothing_until_back_on(world, off):
    await world.set_reseller(**off)
    assert await run(world) == []
    await world.set_reseller(renew_alerts=True, status="active")
    assert len(await run(world, day=1)) == 1


async def test_waits_for_a_silent_panel_then_goes_with_what_it_has(world):
    world.failed = {4}
    assert await run(world) == []
    [(_, values)] = await run(world, hour=13)
    assert values["count"] == 2


async def test_message_telegram_refused_is_tried_the_next_day(world):
    world.takes = False
    assert await run(world) == []
    world.takes = True
    assert await run(world, hour=11) == []
    assert (await run(world, day=1))[0][1]["count"] == 3


async def test_someone_elses_reused_panel_id_is_ignored(world):
    world.live[2] = panel_user("stranger", days=1)
    assert (await run(world))[0][1]["count"] == 2


async def test_users_cut_from_a_long_list_are_named_the_next_day(world, monkeypatch):
    monkeypatch.setattr(renewals, "MAX_NAMES", 2)
    [(_, values)] = await run(world)
    assert values["count"] == 3
    assert values["list"].splitlines() == [
        "⏳ `low_data`: 1.5 GB left",
        "⏳ `low_days`: 2 days left",
        "and 1 more",
    ]
    [(_, values)] = await run(world, day=1)
    assert values["count"] == 1 and values["list"] == "⛔️ `ended`: volume used up"
    assert await run(world, day=2) == []


def test_long_lists_are_cut():
    item = renewals.Due("low", "1:1", seconds_left=DAY)
    with use_language("en"):
        lines = renewals.alert_lines([(f"u{i}", item) for i in range(20)]).splitlines()
    assert len(lines) == 16 and lines[0] == "⏳ `u0`: 1 day left" and lines[-1] == "and 5 more"
