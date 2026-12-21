from telethon.tl.types import InputMediaWebPage

from app.db.crud.bot_texts import BotTextCRUD
from app.db.models.bot_text import BotText
from app.i18n import DEFAULT_LANGUAGE, current_language, translation
from app.logger import get_logger
from app.utils.text.default_texts import BOT_TEXTS_NAMESPACE

logger = get_logger(__name__)


async def _resolve(key: str, default: str, lang: str | None) -> tuple[str, BotText | None]:
    """The text for ``lang`` (the current user's when omitted) and the stored row it came from.

    Another language uses its own override, then its packaged translation. A key that has neither,
    such as a text the admin wrote only once, falls back to the default language.
    """
    code = lang or current_language()
    crud = BotTextCRUD()
    row = await crud.get_bot_text(key=key, lang=code)
    if row is not None:
        return row.value, row
    if code != DEFAULT_LANGUAGE:
        translated = translation(f"{BOT_TEXTS_NAMESPACE}.{key}", code)
        if translated is not None:
            return translated, None
        row = await crud.get_bot_text(key=key, lang=DEFAULT_LANGUAGE)
        if row is not None:
            return row.value, row
    return default, None


async def get_bot_text(key: str, default: str, lang: str | None = None) -> str:
    text, _ = await _resolve(key, default, lang)
    return text


async def get_bot_text_with_banner(
    key: str, default: str, lang: str | None = None
) -> tuple[str, InputMediaWebPage | None]:
    """
    Get bot text and banner file parameter if configured.
    Returns (text, file_param) where file_param is InputMediaWebPage or None.

    Usage example (like info_bot.py):
        text, banner_file = await get_bot_text_with_banner("start_message", "default text")
        await Kenzo.send_message(
            entity=user_id,
            message=text,
            file=banner_file,
            buttons=buttons,
        )
    """
    text, row = await _resolve(key, default, lang)
    banner_url = row.banner_url if row else None

    file_param = None
    if banner_url:
        file_param = InputMediaWebPage(url=banner_url)
    logger.info(file_param)
    return text, file_param
