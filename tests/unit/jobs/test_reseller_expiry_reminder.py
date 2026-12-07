"""Reseller pre-expiry reminder job: settings gate, one message per level, stored state."""

from __future__ import annotations

import json
from types import SimpleNamespace

from app.jobs.reseller import expiry_reminder as job
from app.services.reseller.reminders import DAY, STATE_KEY

NOW = 1_000_000_000


def _settings(**overrides):
    base = {
        "reseller_sale_mode": True,
        "reseller_expiry_reminder": True,
        "reseller_expiry_reminder_days": [3, 1],
        "reseller_grace_days": 7,
    }
    base.update(overrides)
    return SimpleNamespace(**base)


def _account(left: int, *, state=None, code=1):
    return SimpleNamespace(
        code=code,
        telegram_id=77,
        panel_code=1,
        plan_id=5,
        username="shop1",
        pricing_mode="fixed",
        status="active",
        expiration_time=NOW + left,
        billing_state=json.dumps({STATE_KEY: state}) if state else None,
    )


def _wire(monkeypatch, settings, accounts):
    sent: list[tuple[int, str, object]] = []
    patches: list[tuple[int, dict]] = []
    logs: list[dict] = []
    queried: list[tuple[int, int]] = []

    async def get_settings(self):
        return settings

    async def expiring(self, now, until):
        queried.append((now, until))
        return accounts

    async def patch(self, code, *, updates=None, remove=(), **columns):
        patches.append((code, updates))
        return updates

    async def get_plan(self, plan_id):
        return SimpleNamespace(duration=30)

    async def get_panel(self, code):
        return SimpleNamespace(code=code)

    async def send_message(chat_id, text, **kwargs):
        sent.append((chat_id, text, kwargs.get("buttons")))

    async def bot_text(key, **values):
        assert key == "reseller_expiry_reminder"
        return f"{values['username']} {values['days']} {values['grace']}"

    async def renew_button(code):
        return f"renew:{code}"

    async def log(title, **kwargs):
        logs.append(kwargs)

    monkeypatch.setattr(job.SettingsManager, "get_settings", get_settings)
    monkeypatch.setattr(job.ResellerAccountCRUD, "get_accounts_expiring_between", expiring)
    monkeypatch.setattr(job.ResellerAccountCRUD, "patch_billing_state", patch)
    monkeypatch.setattr(job.ResellerPlanManager, "get_plan", get_plan)
    monkeypatch.setattr(job.PanelsManager, "get_panel_by_code", get_panel)
    monkeypatch.setattr(job.Kenzo, "send_message", send_message, raising=False)
    monkeypatch.setattr(job, "bot_text", bot_text)
    monkeypatch.setattr(job, "rs_renew_button", renew_button)
    monkeypatch.setattr(job, "account_actions", lambda account, panel, plan: frozenset({job.ACTION_RENEW}))
    monkeypatch.setattr(job, "send_reseller_log", log)
    monkeypatch.setattr(job, "Time_Date", lambda: {"stamp": NOW})
    return sent, patches, logs, queried


async def test_due_reminder_is_sent_with_renew_button_and_recorded(monkeypatch):
    sent, patches, logs, queried = _wire(monkeypatch, _settings(), [_account(2 * DAY)])
    await job.run_reseller_expiry_reminder()
    assert queried == [(NOW, NOW + 3 * DAY)]
    assert sent == [(77, "shop1 2 7", [["renew:1"]])]
    assert patches == [(1, {STATE_KEY: {"exp": NOW + 2 * DAY, "day": 3}})]
    assert logs[0]["event"] == "expiry_reminder"
    assert logs[0]["data"]["days_before"] == 3


async def test_already_sent_level_is_not_repeated(monkeypatch):
    account = _account(2 * DAY, state={"exp": NOW + 2 * DAY, "day": 3})
    sent, patches, _, _ = _wire(monkeypatch, _settings(), [account])
    await job.run_reseller_expiry_reminder()
    assert sent == []
    assert patches == []


async def test_toggle_off_sends_nothing(monkeypatch):
    sent, _, _, queried = _wire(monkeypatch, _settings(reseller_expiry_reminder=False), [_account(DAY)])
    await job.run_reseller_expiry_reminder()
    assert sent == []
    assert queried == []


async def test_reseller_sales_off_sends_nothing(monkeypatch):
    sent, _, _, queried = _wire(monkeypatch, _settings(reseller_sale_mode=False), [_account(DAY)])
    await job.run_reseller_expiry_reminder()
    assert sent == []
    assert queried == []


async def test_no_renew_button_when_renewal_is_not_allowed(monkeypatch):
    sent, _, _, _ = _wire(monkeypatch, _settings(), [_account(DAY - 10)])
    monkeypatch.setattr(job, "account_actions", lambda account, panel, plan: frozenset())
    await job.run_reseller_expiry_reminder()
    assert sent[0][2] is None
