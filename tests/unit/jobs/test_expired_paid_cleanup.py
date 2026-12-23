"""The cleanup of expired paid services deletes only what the panel confirms as expired or missing."""

from __future__ import annotations

from types import SimpleNamespace

import httpx
import pytest

from app.jobs.services import expiration

NOW = 1_700_000_000
OLD = NOW - 30 * 86400
PAGE = 500


def _http_error(status: int) -> httpx.HTTPStatusError:
    request = httpx.Request("GET", "https://panel.example/api/user")
    return httpx.HTTPStatusError("error", request=request, response=httpx.Response(status, request=request))


def _service(code: int) -> SimpleNamespace:
    return SimpleNamespace(
        code=code,
        id=1000 + code,
        username=f"u{code}",
        in_panel=1,
        panel_userid=code,
        expiration_time=OLD,
        createtime=OLD,
        package_size=0,
    )


async def _run(monkeypatch, answers: dict[int, object], *, remove_error=None):
    rows = [_service(code) for code in sorted(answers)]
    seen = SimpleNamespace(removed=[], deleted=[], synced={}, reads=[])

    class FakeAPI:
        def __init__(self, base_url: str) -> None:
            pass

        async def get_user_by_id(self, *, user_id, token):
            seen.reads.append(user_id)
            answer = answers[user_id]
            if isinstance(answer, Exception):
                raise answer
            return SimpleNamespace(expire=answer, used_traffic=0, data_limit=0, status="active")

        async def remove_user_by_id(self, *, user_id, token):
            if remove_error:
                raise remove_error
            seen.removed.append(user_id)

    async def batch(self, panel_codes, current_time, limit, *, after_expiration_time, after_code, grace_seconds):
        after = (after_expiration_time, after_code)
        left = [r for r in rows if after_code is None or (r.expiration_time, r.code) > after]
        return left[:limit]

    async def update(self, code, **values):
        seen.synced[code] = values["expiration_time"]
        return True, ""

    async def delete(self, codes):
        seen.deleted.extend(codes)
        return len(codes)

    async def quiet(*args, **kwargs):
        return True

    monkeypatch.setattr(expiration, "PasarguardAPI", FakeAPI)
    monkeypatch.setattr(expiration.ServiceCRUD, "get_services_expired_grace_period_batch", batch)
    monkeypatch.setattr(expiration.ServiceCRUD, "update_service", update)
    monkeypatch.setattr(expiration.ServiceCRUD, "bulk_delete_services", delete)
    monkeypatch.setattr(expiration, "_notify_user", quiet)
    monkeypatch.setattr(expiration, "send_log_message", quiet)
    panel = SimpleNamespace(code=1, name="p1", base_url="https://panel.example", cookie="t")
    await expiration._cleanup_expired_paid_services_for_grace({1: panel}, NOW, 3)
    return seen


async def test_expired_and_missing_users_are_deleted(monkeypatch):
    seen = await _run(monkeypatch, {1: OLD, 2: _http_error(404)})
    assert seen.deleted == [1, 2]
    assert seen.removed == [1]


async def test_renewed_and_unlimited_users_are_synced_not_deleted(monkeypatch):
    seen = await _run(monkeypatch, {1: NOW + 86400, 2: None, 3: 0})
    assert seen.deleted == seen.removed == []
    assert seen.synced == {1: NOW + 86400, 2: None, 3: None}


@pytest.mark.parametrize("error", [httpx.ConnectTimeout("down"), _http_error(401), _http_error(500), ValueError("bad")])
async def test_nothing_is_deleted_without_an_answer(monkeypatch, error):
    seen = await _run(monkeypatch, {1: error})
    assert seen.deleted == seen.removed == []
    assert seen.synced == {}


async def test_an_unreachable_panel_is_asked_once(monkeypatch):
    seen = await _run(monkeypatch, {code: httpx.ConnectTimeout("down") for code in range(1, PAGE + 3)})
    assert seen.reads == [1]


async def test_a_failed_removal_keeps_the_row(monkeypatch):
    seen = await _run(monkeypatch, {1: OLD}, remove_error=_http_error(500))
    assert seen.deleted == []


async def test_kept_rows_do_not_block_the_next_page(monkeypatch):
    answers: dict[int, object] = {code: _http_error(500) for code in range(1, PAGE + 1)}
    seen = await _run(monkeypatch, answers | {PAGE + 1: OLD})
    assert seen.deleted == [PAGE + 1]
