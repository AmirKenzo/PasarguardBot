"""Phone OTP login accepts Persian/Arabic digits and 00-prefixed numbers, and links the bot when the user is unknown."""

from __future__ import annotations

import asyncio
from types import SimpleNamespace

import pytest

from app.db.crud import user as user_crud
from app.routers.webapp import auth as auth_module, state
from app.utils.text.digits import to_ascii_digits

PHONE = "09120000000"
USER_ID = 77


@pytest.fixture(autouse=True)
def clean_state(monkeypatch: pytest.MonkeyPatch) -> None:
    state.otp_sessions.clear()
    state.otp_start_history.clear()
    state.otp_failure_history.clear()
    monkeypatch.setattr(auth_module, "_bot_username", None)


@pytest.fixture
def bot(monkeypatch: pytest.MonkeyPatch) -> list[str]:
    sent: list[str] = []
    user = SimpleNamespace(id=USER_ID, number=PHONE)

    async def get_user_by_phone(self, phone: str):
        return user if phone == PHONE else None

    async def send_code(user_id: int, code: str) -> None:
        sent.append(code)

    async def not_banned(user_id: int) -> bool:
        return False

    async def get_me():
        return SimpleNamespace(username="ExampleShopBot")

    async def payload(*args, **kwargs):
        return {"ok": True}

    monkeypatch.setattr(auth_module.UserCRUD, "get_user_by_phone", get_user_by_phone)
    monkeypatch.setattr(auth_module, "_send_telegram_code", send_code)
    monkeypatch.setattr(auth_module, "is_user_banned", not_banned)
    monkeypatch.setattr(auth_module.Kenzo, "get_me", get_me, raising=False)
    monkeypatch.setattr(auth_module, "build_user_payload_no_services", payload)
    monkeypatch.setattr(auth_module, "create_session_token", lambda *a, **k: "token")

    async def version(self, uid: int) -> int:
        return 0

    async def notify(*args, **kwargs) -> None:
        return None

    monkeypatch.setattr(auth_module.UserCRUD, "get_session_version", version)
    monkeypatch.setattr(auth_module, "_send_login_notification", notify)
    return sent


def _request() -> SimpleNamespace:
    return SimpleNamespace(headers={}, client=SimpleNamespace(host="203.0.113.5"))


def _start(phone: str = PHONE):
    return asyncio.run(auth_module.start_phone_login(SimpleNamespace(phone=phone), _request()))


def _verify(code: str):
    return asyncio.run(auth_module.verify_phone_login(SimpleNamespace(phone=PHONE, code=code)))


def _to_persian(digits: str) -> str:
    return digits.translate(str.maketrans("0123456789", "۰۱۲۳۴۵۶۷۸۹"))


def _to_arabic(digits: str) -> str:
    return digits.translate(str.maketrans("0123456789", "٠١٢٣٤٥٦٧٨٩"))


def test_to_ascii_digits() -> None:
    assert to_ascii_digits("۰۹۱۲ ٣٤٥ 678") == "0912 345 678"
    assert to_ascii_digits(None) == ""


@pytest.mark.parametrize("convert", [_to_persian, _to_arabic])
def test_code_typed_in_persian_or_arabic_digits_is_accepted(bot: list[str], convert) -> None:
    assert _start().ok is True
    result = _verify(convert(bot[-1]))
    assert result.ok is True
    assert result.session_token == "token"


def test_wrong_code_in_persian_digits_is_still_rejected(bot: list[str]) -> None:
    assert _start().ok is True
    wrong = f"{(int(bot[-1]) + 1) % 1_000_000:06d}"
    assert _verify(_to_persian(wrong)).ok is False


def test_unknown_number_gets_bot_link_from_telegram(bot: list[str]) -> None:
    result = _start(phone="09350000000")
    assert result.ok is False
    assert result.bot_url == "https://t.me/ExampleShopBot"


def test_unknown_number_without_bot_username_has_no_link(bot: list[str], monkeypatch: pytest.MonkeyPatch) -> None:
    async def get_me():
        raise RuntimeError("telegram unavailable")

    monkeypatch.setattr(auth_module.Kenzo, "get_me", get_me, raising=False)
    result = _start(phone="09350000000")
    assert result.ok is False
    assert result.bot_url is None


class _FakeResult:
    def __init__(self, user):
        self._user = user

    def scalars(self):
        return self

    def first(self):
        return self._user


class _FakeSession:
    """Stands in for the DB: one stored user, records which numbers were looked up."""

    def __init__(self, stored: str, looked_up: list[str]):
        self.stored = stored
        self.looked_up = looked_up

    async def __aenter__(self):
        return self

    async def __aexit__(self, *exc):
        return False

    async def execute(self, stmt):
        number = stmt.whereclause.right.value
        self.looked_up.append(number)
        return _FakeResult(SimpleNamespace(number=number) if number == self.stored else None)


@pytest.mark.parametrize(
    ("stored", "typed"),
    [
        ("+989120000000", "۰۹۱۲۰۰۰۰۰۰۰"),
        ("+989120000000", "00989120000000"),
        ("+989120000000", "۰۰۹۸۹۱۲۰۰۰۰۰۰۰"),
        ("09120000000", "+98 912 000 0000"),
        ("+971500000000", "00971500000000"),
        ("971500000000", "+٩٧١٥٠٠٠٠٠٠٠٠"),
    ],
)
def test_get_user_by_phone_normalizes_input(monkeypatch: pytest.MonkeyPatch, stored: str, typed: str) -> None:
    looked_up: list[str] = []
    monkeypatch.setattr(user_crud, "Session", lambda: _FakeSession(stored, looked_up))
    user = asyncio.run(user_crud.UserCRUD().get_user_by_phone(typed))
    assert user is not None and user.number == stored
