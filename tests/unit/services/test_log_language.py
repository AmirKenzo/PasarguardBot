"""Log channel language: Persian (default), English, or both."""

from __future__ import annotations

import asyncio
from types import SimpleNamespace

import pytest

from app.services import log_language as ll
from app.services.log_language import BOTH_SEPARATOR, LogText, en_value, join_log, lt


def _use_language(monkeypatch: pytest.MonkeyPatch, language: str | None) -> None:
    async def fake() -> str:
        return ll.normalize_log_language(language)

    monkeypatch.setattr(ll, "get_log_language", fake)


def test_render_each_language() -> None:
    text = lt("سلام", "hello")
    assert text.render("fa") == "سلام"
    assert text.render("en") == "hello"
    assert text.render("both") == f"سلام{BOTH_SEPARATOR}hello"


@pytest.mark.parametrize("value", [None, "", "de", "FA "])
def test_unknown_language_means_persian(value: str | None) -> None:
    assert lt("سلام", "hello").render(value) == "سلام"


def test_both_falls_back_to_persian_past_the_limit() -> None:
    text = lt("ا" * 600, "a" * 600)
    assert text.render("both", limit=1024) == "ا" * 600
    assert text.render("both", limit=4096).endswith("a" * 600)


def test_both_does_not_repeat_identical_text() -> None:
    assert lt("#tag 123", "#tag 123").render("both") == "#tag 123"


def test_pieces_join_language_by_language() -> None:
    text = "🔔 " + lt("کاربر", "user") + ": `1`" + lt(" جدید", " new")
    assert text == LogText("🔔 کاربر: `1` جدید", "🔔 user: `1` new")
    joined = join_log([lt("الف", "a"), "x", lt("ب", "b")], sep="\n")
    assert joined == LogText("الف\nx\nب", "a\nx\nb")


def test_str_and_contains_stay_compatible() -> None:
    text = lt("💳 #کارت_به_کارت #WebApp", "💳 #card_to_card #WebApp")
    assert str(text) == "💳 #کارت_به_کارت #WebApp"
    assert f"{text}" == "💳 #کارت_به_کارت #WebApp"
    assert "#WebApp" in text
    assert "#card_to_card" in text
    assert "#missing" not in text


def test_en_value_translates_formatter_units() -> None:
    assert en_value("50 گیگ") == "50 GB"
    assert en_value("2 کاربر") == "2 users"
    assert en_value("بدون محدودیت کاربر") == "no device limit"
    assert en_value("ماهانه 30 گیگ (ریست می\u200cشود)") == "monthly 30 GB (resets)"


@pytest.mark.parametrize(
    ("language", "expected"),
    [("fa", "سلام"), ("en", "hello"), ("both", f"سلام{BOTH_SEPARATOR}hello")],
)
def test_render_log_kwargs_uses_the_setting(monkeypatch: pytest.MonkeyPatch, language: str, expected: str) -> None:
    _use_language(monkeypatch, language)
    kwargs = {"message": lt("سلام", "hello"), "parse_mode": "md"}
    asyncio.run(ll.render_log_kwargs(kwargs))
    assert kwargs == {"message": expected, "parse_mode": "md"}


def test_render_log_kwargs_uses_the_caption_limit(monkeypatch: pytest.MonkeyPatch) -> None:
    _use_language(monkeypatch, "both")
    kwargs = {"caption": lt("ا" * 600, "a" * 600)}
    asyncio.run(ll.render_log_kwargs(kwargs))
    assert kwargs["caption"] == "ا" * 600


def test_render_log_kwargs_leaves_plain_strings(monkeypatch: pytest.MonkeyPatch) -> None:
    _use_language(monkeypatch, "en")
    kwargs = {"message": "فقط فارسی"}
    asyncio.run(ll.render_log_kwargs(kwargs))
    assert kwargs == {"message": "فقط فارسی"}


def test_render_log_text_passes_strings_through(monkeypatch: pytest.MonkeyPatch) -> None:
    _use_language(monkeypatch, "en")
    assert asyncio.run(ll.render_log_text("متن", ll.CAPTION_LIMIT)) == "متن"
    assert asyncio.run(ll.render_log_text(lt("متن", "text"), ll.CAPTION_LIMIT)) == "text"


def test_get_log_language_reads_settings(monkeypatch: pytest.MonkeyPatch) -> None:
    from app.db.crud import settings as settings_crud

    async def get_settings(self):
        return SimpleNamespace(log_language="both")

    monkeypatch.setattr(settings_crud.SettingsManager, "get_settings", get_settings)
    assert asyncio.run(ll.get_log_language()) == "both"


def test_get_log_language_defaults_to_persian_on_error(monkeypatch: pytest.MonkeyPatch) -> None:
    from app.db.crud import settings as settings_crud

    async def get_settings(self):
        raise RuntimeError("db down")

    monkeypatch.setattr(settings_crud.SettingsManager, "get_settings", get_settings)
    assert asyncio.run(ll.get_log_language()) == "fa"


def test_setting_defaults_to_persian() -> None:
    from app.db.models.settings import DEFAULT_CORE_SETTINGS

    assert DEFAULT_CORE_SETTINGS[ll.LOG_LANGUAGE_SETTING] == "fa"


def test_toggle_cycles_through_all_languages() -> None:
    seen = ["fa"]
    for _ in range(3):
        seen.append(ll.LOG_LANGUAGE_FLOW[seen[-1]])
    assert seen == ["fa", "en", "both", "fa"]
    assert set(ll.LOG_LANGUAGE_LABELS) == set(ll.LOG_LANGUAGES)


def test_reseller_log_has_english_copy() -> None:
    from app.services.reseller.logging import reseller_log_text

    persian = (
        "<b>⛔️ غیرفعال\u200cسازی نمایندگی توسط ادمین</b>\n\n"
        "👮 <b>انجام\u200cدهنده:</b> <code>5</code> (ادمین)\n"
        "💸 <b>مبلغ:</b> <code>1,000</code> تومان"
    )
    text = reseller_log_text(persian)
    assert text.fa == persian
    assert text.en == (
        "<b>⛔️ Reseller account paused by an admin</b>\n\n"
        "👮 <b>Done by:</b> <code>5</code> (admin)\n"
        "💸 <b>Amount:</b> <code>1,000</code> toman"
    )
