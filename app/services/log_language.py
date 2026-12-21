"""Language of the admin log messages (the log channels and topics).

Admins pick Persian, English or both (``core_settings.log_language``). A log is built as a
:class:`LogText`, which carries the Persian and the English wording side by side, and
``send_log_message`` / ``enqueue`` turn it into one string when it is sent. Plain strings
pass through untouched, so a log nobody has translated yet still goes out as before.

The default is Persian, and the Persian half of every LogText is the exact text the bot sent
before this setting existed, so bots that never touch the setting see no change.
"""

from __future__ import annotations

from dataclasses import dataclass
from typing import Any

from app.logger import get_logger

logger = get_logger(__name__)

LOG_LANGUAGE_SETTING = "log_language"
LOG_LANGUAGES: tuple[str, ...] = ("fa", "en", "both")
DEFAULT_LOG_LANGUAGE = "fa"
LOG_LANGUAGE_FLOW = {"fa": "en", "en": "both", "both": "fa"}
LOG_LANGUAGE_LABELS = {"fa": "فارسی", "en": "English", "both": "فارسی + English"}

BOTH_SEPARATOR = "\n\n➖➖➖➖➖\n\n"

# Telegram limits; raw length is an upper bound of the parsed length, so this errs safe.
MESSAGE_LIMIT = 4096
CAPTION_LIMIT = 1024


@dataclass(frozen=True, slots=True)
class LogText:
    """One log message in Persian and English. ``+`` joins pieces language by language."""

    fa: str
    en: str

    def __add__(self, other: Any) -> LogText:
        if isinstance(other, LogText):
            return LogText(self.fa + other.fa, self.en + other.en)
        if isinstance(other, str):
            return LogText(self.fa + other, self.en + other)
        return NotImplemented

    def __radd__(self, other: Any) -> LogText:
        if isinstance(other, str):
            return LogText(other + self.fa, other + self.en)
        return NotImplemented

    def __contains__(self, item: object) -> bool:
        # ``"#tag" in log`` checks both languages, so code that searched the old str keeps working.
        return isinstance(item, str) and (item in self.fa or item in self.en)

    def __str__(self) -> str:
        # Safety net: a LogText that ends up inside an f-string or str() reads as before (Persian).
        return self.fa

    def render(self, language: str | None, limit: int | None = None) -> str:
        """The text to send for ``language``. "both" falls back to Persian past ``limit``."""
        code = normalize_log_language(language)
        if code == "en":
            return self.en
        if code == "both" and self.fa != self.en:
            combined = f"{self.fa}{BOTH_SEPARATOR}{self.en}"
            if limit is None or len(combined) <= limit:
                return combined
            logger.warning("Bilingual log is %s chars (limit %s); sending Persian only", len(combined), limit)
        return self.fa


def lt(fa: str, en: str) -> LogText:
    """Short constructor for call sites: ``lt(f"...فارسی", f"...English")``."""
    return LogText(fa, en)


def join_log(parts: list[LogText | str], sep: str = "") -> LogText:
    """``sep.join`` for a mix of LogText and plain strings."""
    out = LogText("", "")
    for index, part in enumerate(parts):
        if index:
            out = out + sep
        out = out + part
    return out


# Words the bot's own formatters put into values (sizes, limits, statuses), for the English half
# of a log. Applied only to formatter output, never to user input.
_VALUE_WORDS_EN: tuple[tuple[str, str], ...] = tuple(
    sorted(
        (
            ("بدون محدودیت کاربر", "no device limit"),
            ("حجم اکانت شما تمام شده", "data used up"),
            ("ترابایت", "TB"),
            ("گیگابایت", "GB"),
            ("مگابایت", "MB"),
            ("کیلوبایت", "KB"),
            ("بایت", "B"),
            ("نامشخص", "unknown"),
            ("تغییر نمی\u200cکند", "no change"),
            ("بدون تغییر", "no change"),
            ("افزودن", "add"),
            ("کسر", "subtract"),
            ("پنل معمولی", "panels one by one"),
            ("پنل bulk", "panels in bulk"),
            ("bulk پاسارگارد", "PasarGuard bulk"),
            ("معمولی تک\u200cبه\u200cتک", "one by one"),
            ("،", ","),
            ("مصرف منصفانه", "fair use"),
            ("ریست می\u200cشود", "resets"),
            ("روزانه", "daily"),
            ("هفتگی", "weekly"),
            ("ماهانه", "monthly"),
            ("سالانه", "yearly"),
            ("نامحدود", "unlimited"),
            ("کاربر", "users"),
            ("گیگ", "GB"),
            ("مگ", "MB"),
            ("ترا", "TB"),
            ("روز", "days"),
            ("ساعت", "h"),
            ("دقیقه", "min"),
            ("ثانیه", "s"),
            ("تومان", "toman"),
        ),
        key=lambda pair: -len(pair[0]),
    )
)


def en_value(text: Any) -> str:
    """A formatter's Persian value (``"50 گیگ"``, ``"2 کاربر"``) with its unit words in English."""
    out = str(text)
    for persian, english in _VALUE_WORDS_EN:
        out = out.replace(persian, english)
    return out


def normalize_log_language(value: Any) -> str:
    code = str(value or "").strip().lower()
    return code if code in LOG_LANGUAGES else DEFAULT_LOG_LANGUAGE


async def get_log_language() -> str:
    """The configured log language (settings are cached in-process, so this is cheap)."""
    try:
        from app.db.crud.settings import SettingsManager

        settings = await SettingsManager().get_settings()
        return normalize_log_language(getattr(settings, LOG_LANGUAGE_SETTING, None) if settings else None)
    except Exception as exc:
        logger.warning("Could not read the log language, using Persian: %s", exc)
        return DEFAULT_LOG_LANGUAGE


async def render_log_kwargs(kwargs: dict[str, Any]) -> dict[str, Any]:
    """Turn any LogText ``message``/``text``/``caption`` in ``kwargs`` into a string, in place."""
    if not any(isinstance(kwargs.get(key), LogText) for key in ("message", "text", "caption")):
        return kwargs
    language = await get_log_language()
    for key, limit in (("message", MESSAGE_LIMIT), ("text", MESSAGE_LIMIT), ("caption", CAPTION_LIMIT)):
        value = kwargs.get(key)
        if isinstance(value, LogText):
            kwargs[key] = value.render(language, limit)
    return kwargs


async def render_log_text(value: LogText | str, limit: int = MESSAGE_LIMIT) -> str:
    """A single LogText (or string) as the text to send now, e.g. for an ``edit`` of a log."""
    if isinstance(value, LogText):
        return value.render(await get_log_language(), limit)
    return value
