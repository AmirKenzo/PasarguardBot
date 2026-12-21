"""Set the language of the update, and ask new users which one they want."""

from __future__ import annotations

from app.db.crud.settings import SettingsManager
from app.db.crud.user import UserCRUD
from app.i18n import DEFAULT_LANGUAGE, set_current_language
from app.services.users.language import can_choose_language, language_choice_enabled
from app.telegram.middlewares.antiflood import enforce_antiflood
from app.telegram.middlewares.base import BaseMiddleware, StopPipeline
from app.telegram.middlewares.context import MiddlewareContext
from app.telegram.shared.utils.maintenance import block_if_bot_offline


class LanguageMiddleware(BaseMiddleware):
    """Runs after the ban check and before the channel lock, so the lock already speaks the chosen language."""

    name = "language"
    priority = 32

    async def before(self, ctx: MiddlewareContext) -> None:
        set_current_language(DEFAULT_LANGUAGE)
        if not ctx.user_id:
            return
        setting = await SettingsManager().get_settings()
        if not can_choose_language(ctx.user_id, setting):
            return

        user = await UserCRUD().read_user(ctx.user_id)
        if user is not None:
            set_current_language(user.language)
            return

        # Only somebody the bot has never seen is asked: existing users keep the language they have.
        if not (ctx.is_newmessage and ctx.is_private and language_choice_enabled(setting)):
            return
        if not ctx.is_admin:
            await enforce_antiflood(ctx)
        if not await block_if_bot_offline(ctx.event):
            from app.telegram.shared.guards.language_gate import ask_language

            await ask_language(ctx.event)
        raise StopPipeline()
